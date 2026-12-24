//! Deterministic representation/equivalence checks with no engine/provider work.
use kiln_engine::rng::{GameRng, splitmix64};
use kiln_sim::experiment::{
    report::{
        DecisionKindAccumulator, PairedOutcomeAccumulator, PolicyAccumulator, paired_comparison,
    },
    stats::r4,
};
use std::sync::atomic::AtomicBool;

fn spec() -> kiln_protocol::Spec {
    kiln_protocol::load_spec(
        r#"
spec: kiln-spec/1
name: packed-pairs
mode: ab
games: 512
seed: 18446744073709551615
seating: fixed
decks:
  - { id: a, source: { text: '1 Synthetic card' } }
  - { id: b, source: { text: '1 Synthetic card' } }
variants:
  variant: { base: a, swap: { out: [Synthetic card], in: [Synthetic card] } }
"#,
    )
    .expect("spec")
    .spec
}
fn label_seed(seed: u64, label: &str) -> u64 {
    label
        .bytes()
        .fold(seed ^ 0xCBF2_9CE4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3)
        })
}
// The previous slice bootstrap, retained here independently of the new indexed
// implementation so representation regressions cannot agree with themselves.
fn reference_ci(differences: &[i32], seed: u64) -> [f64; 2] {
    if differences.is_empty() {
        return [0.0, 0.0];
    }
    let mut rng = GameRng::new(splitmix64(seed ^ 0xA_B0_07));
    let mut means = Vec::new();
    for _ in 0..1000 {
        let mut sum = 0i64;
        for _ in differences {
            sum += i64::from(differences[rng.index(differences.len())]);
        }
        means.push(sum as f64 / differences.len() as f64);
    }
    means.sort_by(f64::total_cmp);
    [r4(means[24]), r4(means[974])]
}

#[test]
fn packed_pairs_preserve_reference_draws_and_every_byte_boundary() {
    let spec = spec();
    let cancel = AtomicBool::new(false);
    for size in [0, 1, 2, 3, 4, 5, 15, 16, 17, 127, 128, 129] {
        let mut packed = PairedOutcomeAccumulator::default();
        let mut differences = Vec::new();
        let (mut base, mut variant) = (0u64, 0u64);
        for index in 0..size {
            let a = (index * 7 + 3) % 11 < 6;
            let b = (index * 13 + 5) % 17 < 8;
            base += u64::from(a);
            variant += u64::from(b);
            packed.observe(a, b).expect("pair");
            differences.push(i32::from(b) - i32::from(a));
        }
        let actual = packed
            .finish(&spec, "variant", "a", &cancel)
            .expect("packed summary");
        assert_eq!(
            actual,
            paired_comparison(&spec, "variant", "a", base, variant, &differences, &cancel)
                .expect("slice summary")
        );
        assert_eq!(
            actual.difference_ci95,
            reference_ci(&differences, label_seed(spec.seed, "variant")),
            "sample size {size}"
        );
        assert_eq!(actual.base.k, base);
        assert_eq!(actual.variant_rate.k, variant);
    }
}

#[test]
fn policy_fold_preserves_first_seat_caps_and_first_five_errors() {
    let spec = spec();
    let cancel = AtomicBool::new(false);
    let mut accumulator = PolicyAccumulator::new(&spec, "base");
    for (index, outcome) in [(0, "capped"), (1, "win")] {
        let record:kiln_protocol::GameRecord=serde_json::from_value(serde_json::json!({
            "config":"base","index":index,"seed":index,"seats":["a","a","b"],"outcome":outcome,"winner":2,
            "turns":1,"eliminations":[],"mulligans":[0,0,0],"decisions":1,
            "policy_stats":[{"playbook:answered":2,"fallback:answered":2},{"playbook:answered":999},{"fallback:answered":1}],
            "policy_errors":["seat 1: E0","seat 2: wrong seat","seat 1: E1","seat 1: E0","seat 1: E2","seat 1: E3","seat 1: E4","seat 1: E5","seat 3: B"]
        })).expect("record");
        accumulator.observe(&record, &cancel).expect("observe");
    }
    let rows = accumulator.finish(&cancel).expect("policy summaries");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].deck, "a");
    assert_eq!(rows[0].counters["playbook:answered"], 4);
    assert_eq!(rows[0].counters["fallback:answered"], 4);
    assert_eq!(rows[0].playbook_share, Some(0.5));
    assert_eq!(rows[0].errors, vec!["E0", "E1", "E2", "E3", "E4"]);
    assert_eq!(rows[1].deck, "b");
    assert_eq!(rows[1].counters["fallback:answered"], 2);
    assert_eq!(rows[1].errors, vec!["B"]);
}

#[test]
fn decision_fold_includes_caps_and_rejects_overflow_crossing_and_cancellation() {
    let cancel = AtomicBool::new(false);
    let mut record: kiln_protocol::GameRecord = serde_json::from_value(serde_json::json!({
        "config":"base","index":0,"seed":0,"seats":["a","b"],"outcome":"capped",
        "turns":1,"eliminations":[],"mulligans":[0,0],"decisions":7,
        "decision_kinds":{"priority":5,"mulligan":2}
    }))
    .expect("record");
    let mut fold = DecisionKindAccumulator::new("base");
    fold.observe(&record, &cancel).expect("cap contributes");
    record.outcome = kiln_protocol::Outcome::Win;
    record.decision_kinds = Some(std::collections::BTreeMap::from([("priority".into(), 3)]));
    fold.observe(&record, &cancel).expect("win contributes");
    record.decision_kinds = None;
    fold.observe(&record, &cancel).expect("absent counts");
    let counts = fold.finish(&cancel).expect("summary");
    assert_eq!(counts["priority"], 8);
    assert_eq!(counts["mulligan"], 2);

    let mut fold = DecisionKindAccumulator::new("base");
    record.decision_kinds = Some(std::collections::BTreeMap::from([(
        "priority".into(),
        u64::MAX,
    )]));
    fold.observe(&record, &cancel).expect("max count");
    assert!(fold.observe(&record, &cancel).is_err());
    record.config = "other".into();
    assert!(
        DecisionKindAccumulator::new("base")
            .observe(&record, &cancel)
            .is_err()
    );
    assert!(
        DecisionKindAccumulator::new("other")
            .observe(&record, &AtomicBool::new(true))
            .is_err()
    );
    assert!(
        DecisionKindAccumulator::new("base")
            .finish(&AtomicBool::new(true))
            .is_err()
    );
}
