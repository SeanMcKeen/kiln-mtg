//! Statistics for reports (M7 plan S10; `docs/11 Research/Statistics for
//! Multiplayer Simulation.md`). Inputs are integer counts and values in a
//! fixed order, and the bootstrap is seeded, so reports are bit-identical.

use super::{ExperimentError, control};
use kiln_engine::rng::{GameRng, splitmix64};
use std::sync::atomic::AtomicBool;

/// z for a two-sided 95% interval.
const Z95: f64 = 1.959_963_984_540_054;
/// Bootstrap resamples.
const RESAMPLES: usize = 1000;

/// The Wilson score interval for `k` successes in `n` trials (95%).
pub fn wilson(k: u64, n: u64) -> (f64, f64) {
    if n == 0 {
        return (0.0, 1.0);
    }
    let (all, none) = (k == n, k == 0);
    let (k, n) = (k as f64, n as f64);
    let p = k / n;
    let z2 = Z95 * Z95;
    let denom = 1.0 + z2 / n;
    let centre = (p + z2 / (2.0 * n)) / denom;
    let half = Z95 * (p * (1.0 - p) / n + z2 / (4.0 * n * n)).sqrt() / denom;
    // The bounds are exactly 0 and 1 at the extremes (rounding aside).
    let lo = if none { 0.0 } else { (centre - half).max(0.0) };
    let hi = if all { 1.0 } else { (centre + half).min(1.0) };
    (lo, hi)
}

/// The value at quantile `q` (0..=1) of sorted `v`, by nearest rank.
pub fn quantile(sorted: &[u32], q: f64) -> u32 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = (q * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

pub fn mean(v: &[u32]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.iter().map(|x| f64::from(*x)).sum::<f64>() / v.len() as f64
}

/// A 95% percentile-bootstrap interval for the median of `v`, seeded by `seed`.
pub fn median_ci(v: &[u32], seed: u64) -> (u32, u32) {
    median_ci_controlled(v, seed, &control::NEVER).expect("uncancelled median bootstrap")
}
pub fn median_ci_controlled(
    v: &[u32],
    seed: u64,
    cancel: &AtomicBool,
) -> Result<(u32, u32), ExperimentError> {
    control::check(cancel)?;
    if v.is_empty() {
        return Ok((0, 0));
    }
    let mut rng = GameRng::new(splitmix64(seed ^ 0xB007_5747));
    let mut medians: Vec<u32> = Vec::with_capacity(RESAMPLES);
    let mut sample = vec![0u32; v.len()];
    for _ in 0..RESAMPLES {
        control::check(cancel)?;
        for (draw, s) in sample.iter_mut().enumerate() {
            if draw % 128 == 0 {
                control::check(cancel)?;
            }
            *s = v[rng.index(v.len())];
        }
        let rank = ((0.5 * sample.len() as f64).ceil() as usize).clamp(1, sample.len()) - 1;
        medians.push(*sample.select_nth_unstable(rank).1);
    }
    medians.sort_unstable();
    Ok((quantile(&medians, 0.025), quantile(&medians, 0.975)))
}

/// A 95% paired-bootstrap interval for the mean of `diffs` (A/B with common
/// random numbers: one difference per shared seed).
pub fn paired_mean_ci(diffs: &[i32], seed: u64) -> (f64, f64) {
    paired_mean_ci_controlled(diffs, seed, &control::NEVER).expect("uncancelled paired bootstrap")
}
pub fn paired_mean_ci_controlled(
    diffs: &[i32],
    seed: u64,
    cancel: &AtomicBool,
) -> Result<(f64, f64), ExperimentError> {
    paired_mean_ci_indexed_controlled(diffs.len(), |index| diffs[index], seed, cancel)
}

/// Keep the seeded bootstrap's draw positions identical across storage formats.
pub(crate) fn paired_mean_ci_indexed_controlled(
    length: usize,
    at: impl Fn(usize) -> i32,
    seed: u64,
    cancel: &AtomicBool,
) -> Result<(f64, f64), ExperimentError> {
    control::check(cancel)?;
    if length == 0 {
        return Ok((0.0, 0.0));
    }
    let mut rng = GameRng::new(splitmix64(seed ^ 0xA_B0_07));
    let mut means: Vec<f64> = Vec::with_capacity(RESAMPLES);
    for _ in 0..RESAMPLES {
        control::check(cancel)?;
        let mut sum = 0i64;
        for draw in 0..length {
            if draw % 128 == 0 {
                control::check(cancel)?;
            }
            sum += i64::from(at(rng.index(length)));
        }
        means.push(sum as f64 / length as f64);
    }
    means.sort_by(f64::total_cmp);
    let at = |q: f64| means[((q * RESAMPLES as f64).ceil() as usize).clamp(1, RESAMPLES) - 1];
    Ok((at(0.025), at(0.975)))
}

/// Benjamini–Hochberg adjusted p-values (q-values), in input order.
pub fn benjamini_hochberg(p: &[f64]) -> Vec<f64> {
    let m = p.len();
    let mut order: Vec<usize> = (0..m).collect();
    order.sort_by(|a, b| p[*a].total_cmp(&p[*b]).then(a.cmp(b)));
    let mut q = vec![0.0; m];
    let mut running = 1.0f64;
    for (rank, &i) in order.iter().enumerate().rev() {
        let adj = (p[i] * m as f64 / (rank + 1) as f64).min(1.0);
        running = running.min(adj);
        q[i] = running;
    }
    q
}

/// Two-sided p-value of a two-proportion z-test (`k1/n1` vs `k2/n2`).
pub fn two_proportion_p(k1: u64, n1: u64, k2: u64, n2: u64) -> f64 {
    if n1 == 0 || n2 == 0 {
        return 1.0;
    }
    let (p1, p2) = (k1 as f64 / n1 as f64, k2 as f64 / n2 as f64);
    let pooled = (k1 + k2) as f64 / (n1 + n2) as f64;
    let se = (pooled * (1.0 - pooled) * (1.0 / n1 as f64 + 1.0 / n2 as f64)).sqrt();
    if se == 0.0 {
        return 1.0;
    }
    2.0 * (1.0 - normal_cdf(((p1 - p2) / se).abs()))
}

/// The standard normal CDF (Abramowitz–Stegun 7.1.26 via erf; error < 1.5e-7).
fn normal_cdf(x: f64) -> f64 {
    let t = 1.0 / (1.0 + 0.327_591_1 * x / std::f64::consts::SQRT_2);
    let poly = t
        * (0.254_829_592
            + t * (-0.284_496_736
                + t * (1.421_413_741 + t * (-1.453_152_027 + t * 1.061_405_429))));
    let erf = 1.0 - poly * (-(x * x) / 2.0).exp();
    0.5 * (1.0 + erf)
}

/// Rounds for output (4 decimal places).
pub fn r4(x: f64) -> f64 {
    (x * 10_000.0).round() / 10_000.0
}

/// Compact discrete observations for report distributions. Common turn/count
/// domains retain frequencies; high-cardinality input falls back to the prior
/// value-vector representation instead of growing an unbounded tree per value.
#[derive(Debug)]
pub(crate) struct Distribution {
    data: Observations,
    count: u64,
}
#[derive(Debug)]
enum Observations {
    Frequencies(std::collections::BTreeMap<u32, u64>),
    Values(Vec<u32>),
}
const MAX_DISTRIBUTION_BINS: usize = 1024;
impl Default for Distribution {
    fn default() -> Self {
        Self {
            data: Observations::Frequencies(std::collections::BTreeMap::new()),
            count: 0,
        }
    }
}
#[derive(Debug)]
pub(crate) struct DistributionSummary {
    pub n: u64,
    pub mean: f64,
    pub median: u32,
    pub median_ci95: [u32; 2],
    pub p10: u32,
    pub p90: u32,
}
impl Distribution {
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
    pub fn push(&mut self, value: u32) {
        self.count = self
            .count
            .checked_add(1)
            .expect("distribution count exhausted");
        let convert = match &mut self.data {
            Observations::Frequencies(bins) => {
                *bins.entry(value).or_default() += 1;
                bins.len() > MAX_DISTRIBUTION_BINS
            }
            Observations::Values(values) => {
                values.push(value);
                false
            }
        };
        if convert {
            let Observations::Frequencies(bins) =
                std::mem::replace(&mut self.data, Observations::Values(Vec::new()))
            else {
                unreachable!("frequency conversion")
            };
            let mut values = Vec::with_capacity(
                usize::try_from(self.count).expect("distribution exceeds addressable observations"),
            );
            for (value, count) in bins {
                for _ in 0..count {
                    values.push(value);
                }
            }
            self.data = Observations::Values(values);
        }
    }
    pub fn summary_controlled(
        self,
        seed: u64,
        cancel: &AtomicBool,
    ) -> Result<DistributionSummary, ExperimentError> {
        control::check(cancel)?;
        let n = self.count;
        let summary = match self.data {
            Observations::Values(mut values) => {
                values.sort_unstable();
                let (lo, hi) = median_ci_controlled(&values, seed, cancel)?;
                DistributionSummary {
                    n,
                    mean: mean(&values),
                    median: quantile(&values, 0.5),
                    median_ci95: [lo, hi],
                    p10: quantile(&values, 0.1),
                    p90: quantile(&values, 0.9),
                }
            }
            Observations::Frequencies(bins) => {
                if n == 0 {
                    return Ok(DistributionSummary {
                        n: 0,
                        mean: 0.0,
                        median: 0,
                        median_ci95: [0, 0],
                        p10: 0,
                        p90: 0,
                    });
                }
                let integer_total: u128 = bins
                    .iter()
                    .map(|(&value, &count)| u128::from(value) * u128::from(count))
                    .sum();
                let average = if integer_total <= (1u128 << 53) {
                    // All nonnegative partial sums are exactly representable;
                    // this equals the old ascending f64 additions/division.
                    integer_total as f64 / n as f64
                } else {
                    // Above the exact-integer range, retain the old ascending
                    // observation/addition sequence rather than regrouping it.
                    bins.iter()
                        .flat_map(|(&value, &count)| (0..count).map(move |_| f64::from(value)))
                        .sum::<f64>()
                        / n as f64
                };
                let mut end = 0u64;
                let cumulative: Vec<_> = bins
                    .into_iter()
                    .map(|(value, count)| {
                        end += count;
                        (value, end)
                    })
                    .collect();
                let at = |q: f64| {
                    let rank = ((q * n as f64).ceil() as u64).clamp(1, n);
                    cumulative[cumulative.partition_point(|(_, end)| *end < rank)].0
                };
                let ci = frequency_median_ci(&cumulative, n, seed, cancel)?;
                DistributionSummary {
                    n,
                    mean: average,
                    median: at(0.5),
                    median_ci95: ci,
                    p10: at(0.1),
                    p90: at(0.9),
                }
            }
        };
        control::check(cancel)?;
        Ok(summary)
    }
}
impl FromIterator<u32> for Distribution {
    fn from_iter<I: IntoIterator<Item = u32>>(values: I) -> Self {
        let mut distribution = Self::default();
        for value in values {
            distribution.push(value);
        }
        distribution
    }
}
fn frequency_median_ci(
    cumulative: &[(u32, u64)],
    n: u64,
    seed: u64,
    cancel: &AtomicBool,
) -> Result<[u32; 2], ExperimentError> {
    control::check(cancel)?;
    if cumulative.len() == 1 {
        return Ok([cumulative[0].0; 2]);
    }
    let mut rng = GameRng::new(splitmix64(seed ^ 0xB007_5747));
    let rank = ((0.5 * n as f64).ceil() as u64).clamp(1, n);
    let mut counts = vec![0u64; cumulative.len()];
    let mut medians = Vec::with_capacity(RESAMPLES);
    for _ in 0..RESAMPLES {
        control::check(cancel)?;
        counts.fill(0);
        for draw in 0..n {
            if draw % 128 == 0 {
                control::check(cancel)?;
            }
            // Same below(n) draw and sorted-index mapping as rng.index(n)
            // against the old sorted input; only sample storage changes.
            let index = rng.below(n);
            counts[cumulative.partition_point(|(_, end)| *end <= index)] += 1;
        }
        let mut prefix = 0u64;
        for (index, count) in counts.iter().enumerate() {
            prefix += count;
            if prefix >= rank {
                medians.push(cumulative[index].0);
                break;
            }
        }
    }
    medians.sort_unstable();
    Ok([quantile(&medians, 0.025), quantile(&medians, 0.975)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wilson_matches_reference_values() {
        // 25 of 100: the textbook interval is about [0.1755, 0.3430].
        let (lo, hi) = wilson(25, 100);
        assert!(
            (lo - 0.1755).abs() < 5e-4 && (hi - 0.3430).abs() < 5e-4,
            "{lo} {hi}"
        );
        // 1,250 of 5,000 (p = 0.25): half-width about 1.2 points.
        let (lo, hi) = wilson(1250, 5000);
        assert!(((hi - lo) / 2.0 - 0.012).abs() < 5e-4);
        assert_eq!(wilson(0, 0), (0.0, 1.0));
        assert!(wilson(0, 10).0 == 0.0 && wilson(10, 10).1 == 1.0);
    }

    #[test]
    fn quantiles_and_bootstrap() {
        let v: Vec<u32> = (1..=10).collect();
        assert_eq!(quantile(&v, 0.5), 5);
        assert_eq!(quantile(&v, 0.1), 1);
        assert_eq!(quantile(&v, 0.9), 9);
        let (lo, hi) = median_ci(&v, 1);
        assert!(lo <= 5 && hi >= 5 && lo >= 1 && hi <= 10);
        assert_eq!(median_ci(&v, 1), median_ci(&v, 1), "seeded");
    }

    #[test]
    fn bh_adjusts_in_input_order() {
        let q = benjamini_hochberg(&[0.01, 0.04, 0.03, 0.5]);
        assert!((q[0] - 0.04).abs() < 1e-12);
        assert!((q[1] - 0.0533).abs() < 1e-3);
        assert!((q[2] - 0.0533).abs() < 1e-3);
        assert!((q[3] - 0.5).abs() < 1e-12);
    }

    #[test]
    fn proportion_test_and_paired_ci() {
        assert!(two_proportion_p(500, 1000, 500, 1000) > 0.99);
        assert!(two_proportion_p(600, 1000, 500, 1000) < 1e-4);
        let diffs = vec![1, 0, 0, 1, 0, 0, -1, 0, 1, 0];
        let (lo, hi) = paired_mean_ci(&diffs, 3);
        assert!(lo <= 0.2 && hi >= 0.2);
    }
}
