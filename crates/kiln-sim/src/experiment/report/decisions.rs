//! Configuration-level decision counts. Capped games contribute just as they
//! do to the legacy decision report; original per-game maps remain immutable.
use super::*;
use std::sync::atomic::AtomicBool;

#[derive(Debug)]
pub struct DecisionKindAccumulator<'a> {
    config: &'a str,
    counts: BTreeMap<String, u64>,
}
impl<'a> DecisionKindAccumulator<'a> {
    pub fn new(config: &'a str) -> Self {
        Self {
            config,
            counts: BTreeMap::new(),
        }
    }
    pub fn observe(
        &mut self,
        record: &GameRecord,
        cancel: &AtomicBool,
    ) -> Result<(), ExperimentError> {
        super::super::control::check(cancel)?;
        if record.config != self.config {
            return Err(ExperimentError::Run(
                "decision observations crossed configurations".into(),
            ));
        }
        for (offset, (kind, count)) in record.decision_kinds.iter().flatten().enumerate() {
            if offset.is_multiple_of(128) {
                super::super::control::check(cancel)?;
            }
            let total = self.counts.entry(kind.clone()).or_default();
            *total = total
                .checked_add(*count)
                .ok_or_else(|| ExperimentError::Run("decision kind counter overflow".into()))?;
        }
        Ok(())
    }
    pub fn finish(self, cancel: &AtomicBool) -> Result<BTreeMap<String, u64>, ExperimentError> {
        super::super::control::check(cancel)?;
        Ok(self.counts)
    }
}
