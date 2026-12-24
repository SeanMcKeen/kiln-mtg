# Synthetic history archive measurements

Measured 2026-11-06 on Mac17,8, Apple M5 Pro, 18 logical CPUs, 64 GiB RAM,
macOS 26.6 arm64. Rust 1.99.1, optimized release with debug information. Binary
SHA-256: `e78d17662e87d0709dfc60043f8effdb0f86cb2717768fe41deb4732cb25bc2d`.

## Method

The Rust `history_profile` example runs four synthetic decks, each with 5,000
cards, seed 104, and deterministic option zero. Both modes log identical engine
events. Archived mode commits an owner-private SQLite spool and releases the
engine prefix at a 4,096-row checkpoint. Buffered mode retains engine rows.
This measures that boundary, including setup and archive I/O. It does not run
managed original capture, metric extraction, queries, reports, observers,
search policies, provider adapters, or a native GUI.

Each turn limit uses one warmup process per mode followed by five measured
processes per mode. Modes alternate order between samples. Peak RSS comes from
Unix `wait4` for each individual child, normalized to bytes. Numbers below are
median [minimum–maximum]. No competing compilation/test job ran during these
samples. Filesystem caches were warm after warmup; cold storage, long-run
thermal behavior, and repeatability on other hardware remain unmeasured.

## Results

| Events | Mode | Elapsed ms | Peak RSS MiB | Peak retained engine rows |
|---:|---|---:|---:|---:|
| 14,062 | Buffered | 32.9 [31.9–41.4] | 5.30 [5.28–5.31] | 14,062 |
| 14,062 | Archived | 50.8 [50.0–51.3] | 8.78 [8.75–8.80] | 4,097 |
| 70,062 | Buffered | 390.7 [386.7–400.4] | 8.84 [8.84–8.89] | 70,062 |
| 70,062 | Archived | 497.6 [494.2–509.8] | 9.08 [9.03–9.20] | 4,099 |
| 140,062 | Buffered | 1,458.4 [1,427.9–1,498.9] | 11.64 [11.59–11.66] | 140,062 |
| 140,062 | Archived | 1,679.4 [1,645.6–1,718.5] | 9.28 [9.16–9.30] | 4,099 |

Final state hashes matched across all samples and both modes for each turn
limit. Peak retained rows slightly exceed 4,096 because one accepted engine
choice can emit several events before the host checkpoint.

At the largest sample, archive RSS was about 20% lower and elapsed time about
15% higher. At smaller samples, the spool's fixed memory cost outweighed the
released event memory. These observations do not establish a whole-game memory
ceiling, a service throughput budget, or desktop performance. Other game state
and a single engine choice's event burst can still grow.

## Decision and next work

Keep normal managed capture buffered. The opt-in archive has useful behavioral
equivalence evidence, but these measurements do not justify enabling it by
default under the application's speed requirement.

Before selecting an implementation:

1. Measure actual detailed/compact managed capture with equivalent original
   choices and all metrics, including spool reads at final extraction.
2. Profile serialization, checksums, SQLite writes/fsync and historical lookup
   independently. Do not weaken durable acknowledgement to improve a number.
3. Investigate reading already committed detailed event segments through an
   archive handle, with bounded historical object/cause indexes. Compact mode
   still needs private scratch history for dependent consumers. Any reuse must
   keep segment identity/checksums, clone lifetime and incomplete-acknowledgement
   failure semantics.
4. Repeat size scaling with event-rich games, search/determinization, long
   histories and observers, then perform the broader Q76/W06 acceptance matrix.

The raw [measurement artifact](benchmarks/2026-11-06-history-boundary.json)
contains every observation and process CPU usage.

## Reproduce

```sh
cargo build --offline --release -p kiln-runtime --example history_profile
python3 -I tools/workbench-smoke/history_profile.py \
  --binary target/release/examples/history_profile \
  --output /private/tmp/kiln-history-NEW
```

The output directory must be new. No provider calls, downloads, or user card
data are used. The example rejects nonpositive/excessive turn/deck sizes and
has a ten-million-choice emergency bound. The runner requires at least five
samples and rejects a debug executable or any buffered/archive hash mismatch.
