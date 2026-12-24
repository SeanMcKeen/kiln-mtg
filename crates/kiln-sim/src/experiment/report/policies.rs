//! Fold policy provenance while reading originals so compact calculation
//! records need not retain repeated counter keys and error strings.
use super::*;
use kiln_protocol::report::DeckPolicy;
use std::sync::atomic::AtomicBool;

#[derive(Debug, Default)]
struct DeckState {
    name: String,
    present: bool,
    counters: BTreeMap<String, u64>,
    errors: Vec<String>,
}
#[derive(Debug)]
pub struct PolicyAccumulator<'a> {
    spec: &'a Spec,
    config: &'a str,
    decks: Vec<DeckState>,
    by_name: BTreeMap<String, Vec<usize>>,
}
impl<'a> PolicyAccumulator<'a> {
    pub fn new(spec: &'a Spec, config: &'a str) -> Self {
        let decks: Vec<_> = spec
            .decks
            .iter()
            .map(|d| d.id.clone())
            .chain(spec.variants.keys().cloned())
            .map(|name| DeckState {
                name,
                ..DeckState::default()
            })
            .collect();
        let mut by_name: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (index, deck) in decks.iter().enumerate() {
            by_name.entry(deck.name.clone()).or_default().push(index);
        }
        Self {
            spec,
            config,
            decks,
            by_name,
        }
    }
    pub fn observe(
        &mut self,
        record: &GameRecord,
        cancel: &AtomicBool,
    ) -> Result<(), ExperimentError> {
        crate::experiment::control::check(cancel)?;
        if record.config != self.config {
            return Err(failure("policy observations crossed configurations"));
        }
        for (seat, name) in record.seats.iter().enumerate() {
            if record.seats[..seat].contains(name) {
                continue;
            } // legacy first matching seat
            let Some(indices) = self.by_name.get(name) else {
                continue;
            };
            for index in indices {
                let deck = &mut self.decks[*index];
                deck.present = true;
                if let Some(stats) = record
                    .policy_stats
                    .as_ref()
                    .and_then(|stats| stats.get(seat))
                {
                    for (offset, (key, count)) in stats.iter().enumerate() {
                        if offset.is_multiple_of(128) {
                            crate::experiment::control::check(cancel)?;
                        }
                        let total = deck.counters.entry(key.clone()).or_default();
                        *total = total
                            .checked_add(*count)
                            .ok_or_else(|| failure("policy counter overflow"))?;
                    }
                }
                if deck.errors.len() < 5 {
                    let prefix = format!("seat {}: ", seat + 1);
                    for (offset, error) in record.policy_errors.iter().flatten().enumerate() {
                        if offset.is_multiple_of(128) {
                            crate::experiment::control::check(cancel)?;
                        }
                        if let Some(message) = error.strip_prefix(&prefix)
                            && !deck.errors.iter().any(|old| old == message)
                        {
                            deck.errors.push(message.to_owned());
                            if deck.errors.len() == 5 {
                                break;
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
    pub fn finish(self, cancel: &AtomicBool) -> Result<Vec<DeckPolicy>, ExperimentError> {
        let mut rows = Vec::new();
        for deck in self.decks {
            crate::experiment::control::check(cancel)?;
            if !deck.present {
                continue;
            }
            let base = self
                .spec
                .variants
                .get(&deck.name)
                .map(|variant| &variant.base);
            let policy = self
                .spec
                .policies
                .get(&deck.name)
                .or_else(|| base.and_then(|base| self.spec.policies.get(base)))
                .or_else(|| self.spec.policies.get("default"))
                .cloned()
                .unwrap_or_default();
            let answered = deck.counters.get("playbook:answered").copied().unwrap_or(0);
            let fallback = deck.counters.get("fallback:answered").copied().unwrap_or(0);
            let total = answered
                .checked_add(fallback)
                .ok_or_else(|| failure("policy answered counter overflow"))?;
            rows.push(DeckPolicy {
                deck: deck.name,
                recipe: recipe(&policy),
                counters: deck.counters,
                errors: deck.errors,
                playbook_share: (total > 0).then(|| r4(answered as f64 / total as f64)),
            });
        }
        Ok(rows)
    }
}
fn failure(message: &str) -> ExperimentError {
    ExperimentError::Run(message.into())
}
