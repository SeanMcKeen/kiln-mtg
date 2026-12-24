//! Ordered paired outcomes use two bits per usable pair. Bootstrap draws still
//! address each original observation in exactly the same position.
use super::*;
use std::sync::atomic::AtomicBool;

#[derive(Debug, Default)]
pub struct PairedOutcomeAccumulator {
    packed: Vec<u8>,
    length: usize,
    base_wins: u64,
    variant_wins: u64,
}
impl PairedOutcomeAccumulator {
    pub fn observe(&mut self, base_won: bool, variant_won: bool) -> Result<(), ExperimentError> {
        let length = self
            .length
            .checked_add(1)
            .ok_or_else(|| ExperimentError::Run("paired observation count overflow".into()))?;
        if self.length.is_multiple_of(4) {
            self.packed.push(0);
        }
        let code = u8::from(base_won) | (u8::from(variant_won) << 1);
        self.packed[self.length / 4] |= code << ((self.length % 4) * 2);
        self.length = length;
        // The observation count is bounded by usize; each count is at most it.
        self.base_wins += u64::from(base_won);
        self.variant_wins += u64::from(variant_won);
        Ok(())
    }
    pub fn finish(
        self,
        spec: &Spec,
        name: &str,
        base: &str,
        cancel: &AtomicBool,
    ) -> Result<AbComparison, ExperimentError> {
        paired_comparison_indexed(
            spec,
            name,
            base,
            self.base_wins,
            self.variant_wins,
            self.length,
            |index| {
                let code = (self.packed[index / 4] >> ((index % 4) * 2)) & 3;
                i32::from((code >> 1) & 1) - i32::from(code & 1)
            },
            cancel,
        )
    }
}
