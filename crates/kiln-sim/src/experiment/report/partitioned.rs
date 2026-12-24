//! Configuration-at-a-time assembly for already ordered, audited saved records.
//! The caller owns record storage; this builder never retains a record slice.
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::AtomicBool,
};

#[derive(Debug)]
pub struct PartitionedReport<'a> {
    spec: &'a Spec,
    manifest: &'a RunManifest,
    configs: Vec<ConfigReport>,
    opening: BTreeMap<String, OpeningHandStats>,
    paired: BTreeMap<String, AbComparison>,
    seen: BTreeSet<String>,
    fastest: Option<(bool, u32, u64)>,
}
impl<'a> PartitionedReport<'a> {
    pub fn new(spec: &'a Spec, manifest: &'a RunManifest) -> Self {
        Self {
            spec,
            manifest,
            configs: Vec::new(),
            opening: BTreeMap::new(),
            paired: BTreeMap::new(),
            seen: BTreeSet::new(),
            fastest: None,
        }
    }
    pub fn push_configuration(
        &mut self,
        name: &str,
        records: &[GameRecord],
        cancel: &AtomicBool,
    ) -> Result<(), ExperimentError> {
        self.push_inner(name, records, cancel, ConfigurationSummaries::default())
    }
    pub fn push_configuration_with_cards(
        &mut self,
        name: &str,
        records: &[GameRecord],
        cards: PerCardReport,
        cancel: &AtomicBool,
    ) -> Result<(), ExperimentError> {
        if !self.spec.metrics.per_card.enabled || self.spec.mode == Mode::OpeningHands {
            return Err(failure("card summary supplied for an untracked report"));
        }
        self.push_configuration_with_folds(
            name,
            records,
            ConfigurationSummaries {
                cards: Some(cards),
                ..Default::default()
            },
            cancel,
        )
    }
    pub fn push_configuration_with_summaries(
        &mut self,
        name: &str,
        records: &[GameRecord],
        cards: Option<PerCardReport>,
        policies: Vec<kiln_protocol::report::DeckPolicy>,
        cancel: &AtomicBool,
    ) -> Result<(), ExperimentError> {
        self.push_configuration_with_folds(
            name,
            records,
            ConfigurationSummaries {
                cards,
                policies: Some(policies),
                decision_kinds: None,
            },
            cancel,
        )
    }
    pub fn push_configuration_with_folds(
        &mut self,
        name: &str,
        records: &[GameRecord],
        summaries: ConfigurationSummaries,
        cancel: &AtomicBool,
    ) -> Result<(), ExperimentError> {
        if summaries.cards.is_some()
            && (!self.spec.metrics.per_card.enabled || self.spec.mode == Mode::OpeningHands)
        {
            return Err(failure("card summary supplied for an untracked report"));
        }
        if self.spec.mode == Mode::OpeningHands
            && (summaries.policies.is_some() || summaries.decision_kinds.is_some())
        {
            return Err(failure("game summary supplied for opening-hands report"));
        }
        if summaries.decision_kinds.is_some() && !self.spec.metrics.decision_stats {
            return Err(failure("decision summary supplied for an untracked report"));
        }
        self.push_inner(name, records, cancel, summaries)
    }
    fn push_inner(
        &mut self,
        name: &str,
        records: &[GameRecord],
        cancel: &AtomicBool,
        summaries: ConfigurationSummaries,
    ) -> Result<(), ExperimentError> {
        super::super::control::check(cancel)?;
        let allowed = if self.spec.mode == Mode::OpeningHands {
            self.spec.decks.iter().any(|d| d.id == name)
        } else {
            name == kiln_protocol::record::BASE_CONFIG || self.spec.variants.contains_key(name)
        };
        if !allowed || !self.seen.insert(name.into()) {
            return Err(failure("unknown or repeated report configuration"));
        }
        let mut previous = None;
        for (offset, record) in records.iter().enumerate() {
            if offset % 128 == 0 {
                super::super::control::check(cancel)?;
            }
            if record.config != name || previous.is_some_and(|index| record.index <= index) {
                return Err(failure(
                    "partition records differ from their ordered configuration",
                ));
            }
            previous = Some(record.index);
            if record.outcome == Outcome::Win {
                let own = record.winner.map_or(record.turns, |seat| {
                    own_turn(record.turns, seat, record.seats.len())
                });
                let rank = (
                    record.win_type.as_deref() == Some("decking"),
                    own,
                    record.index,
                );
                if self.fastest.is_none_or(|old| rank < old) {
                    self.fastest = Some(rank);
                }
            }
        }
        if self.spec.mode == Mode::OpeningHands {
            let row = opening_report(self.spec, records, cancel)?
                .into_iter()
                .find(|row| row.deck == name)
                .ok_or_else(|| failure("opening configuration is absent from spec"))?;
            self.opening.insert(name.into(), row);
        } else if !records.is_empty() {
            let refs: Vec<_> = records.iter().collect();
            self.configs
                .push(config_report(self.spec, name, &refs, cancel, summaries)?);
        }
        super::super::control::check(cancel)
    }
    /// Accept a streamed opening summary without retaining its original hands.
    pub fn push_opening(&mut self, summary: OpeningHandStats) -> Result<(), ExperimentError> {
        if self.spec.mode != Mode::OpeningHands
            || !self.spec.decks.iter().any(|deck| deck.id == summary.deck)
            || summary.hands > self.spec.games
            || !self.seen.insert(summary.deck.clone())
        {
            return Err(failure("invalid or repeated streamed opening summary"));
        }
        self.opening.insert(summary.deck.clone(), summary);
        Ok(())
    }
    pub fn push_paired(&mut self, comparison: AbComparison) -> Result<(), ExperimentError> {
        let variant = self
            .spec
            .variants
            .get(&comparison.variant)
            .ok_or_else(|| failure("paired variant is absent from spec"))?;
        let n = comparison.paired_games;
        if self.spec.mode != Mode::Ab
            || variant.base != comparison.base_deck
            || n > self.spec.games
            || comparison.base.n != n
            || comparison.variant_rate.n != n
            || comparison.base.k > n
            || comparison.variant_rate.k > n
            || self.paired.contains_key(&comparison.variant)
        {
            return Err(failure("invalid or repeated paired summary"));
        }
        self.paired.insert(comparison.variant.clone(), comparison);
        Ok(())
    }
    pub fn finish(mut self, cancel: &AtomicBool) -> Result<Report, ExperimentError> {
        super::super::control::check(cancel)?;
        self.configs.sort_by(|a, b| {
            (a.config != kiln_protocol::record::BASE_CONFIG)
                .cmp(&(b.config != kiln_protocol::record::BASE_CONFIG))
                .then(a.config.cmp(&b.config))
        });
        let opening = if self.spec.mode == Mode::OpeningHands {
            opening_report(self.spec, &[], cancel)?
                .into_iter()
                .map(|empty| self.opening.remove(&empty.deck).unwrap_or(empty))
                .collect()
        } else {
            Vec::new()
        };
        let mut paired = Vec::new();
        if self.spec.mode == Mode::Ab {
            for (name, variant) in &self.spec.variants {
                let row = if let Some(row) = self.paired.remove(name) {
                    row
                } else {
                    paired_comparison(self.spec, name, &variant.base, 0, 0, &[], cancel)?
                };
                paired.push(row);
            }
        }
        let dir = self.spec.outputs.dir.as_deref().unwrap_or_default();
        let mut next = next_hints(self.spec, dir, &[]);
        if let Some((_, _, index)) = self.fastest {
            next.push(format!(
                "kiln game inspect {dir} {index}  # the fastest win"
            ));
        }
        let report = assemble(
            self.spec,
            self.manifest,
            ReportParts {
                configs: self.configs,
                ab: paired,
                opening_hands: opening,
                next,
            },
        );
        super::super::control::check(cancel)?;
        Ok(report)
    }
}
fn failure(message: &str) -> ExperimentError {
    ExperimentError::Run(message.into())
}
