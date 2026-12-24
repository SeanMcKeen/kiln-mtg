---
type: design
status: proposed
tags: [gui, simulation, logging, statistics, replay]
updated: 2026-11-04
---

# Workbench Logs and Reports

## Guarantees and current gaps

Every managed game must have its original choice trace. Default retention also stores detailed structured events. Full search trees and terminal transcripts are separate opt-ins. Compact retention omits saved detailed events but preserves original choices; reconstruct events with the same engine/setup/card pool. Do not call a policy again to display a replay, especially an API or time-budgeted policy.

Current `Experiment::play` only creates a `Recorder` when requested. `store::write_replays` regenerates selected games by executing them again; `inspect::inspect` also reruns. W03 adds `Experiment::play_captured` and `ArtifactStore::replay` for managed history; W04 uses that capture path for local managed execution. Legacy helpers retain their prior behavior and must not be used to display managed history. Original evidence checks have passed; W04 orchestration acceptance remains pending. Older runs with no original choices display **Replay unavailable: original choices were not recorded**. A separately requested deterministic rerun is a new linked run; it must never masquerade as historical evidence or silently call an API.

`Replay::walk` is the starting point for validation. Preserve its setup and choice IDs/options, concessions, annotations, pool hash and final hash. Do not toggle `GameRules::log_events` when validating the original state hash. Pin engine package version plus build fingerprint, card DB content hash, actual card-pool hash, policy hashes and spec hash. A displayable text log may remain available even when a compatible engine for board reconstruction is unavailable.

## Storage contract

A game key is `(run_id, config_id, game_index)`. Run/config IDs are safe opaque identifiers; do not use arbitrary display names in paths. Each new attempt has an attempt ID so crash recovery can distinguish incomplete work. Managed games publish a directory under `games/<config-id>/<game-index>/` containing:

| File | Contents |
|---|---|
| `commit.json` | `kiln-game-bundle/1`, game key, attempt, identities, outcome, counts, retention and SHA-256 checksums for all files |
| `record.json` | Existing `GameRecord` encoding |
| `replay.json` | Original `kiln-replay/1` trace; never regenerated through policy execution |
| `events/000000.jsonl.zst` etc. | Full retention: independently decompressible ordered segments of structured events |
| `events.index.json` | Segment sequence/turn bounds and offsets within decoded segments |
| `decisions.jsonl.zst` | Recorded decision metadata/choice labels and policy provenance; annotations where available |

Implemented W03 bundles use a deterministic UUIDv8 config ID derived from run UUID + configuration label; display names never become directory components. Setup/engine execution failures publish under `failures/<config-id>/<game-index>/<attempt-id>/`, with `failure.kind/message` in the manifest, and never enter the successful-game denominator. Setup failures have no replay if no game was created. Dropped partial directories are ignored by recovery; cleanup is explicit. `events.index.json` and bundle manifests have separate generated workspace schemas.

A log envelope is `kiln-log/1` with `seq`, `choice_offset`, `engine_event_index`, `turn`, `step`, `active_seat`, `category`, `kind`, `rule_refs`, `payload` and `visibility`. All wide integers follow workspace decimal-string encoding. `engine_event_index` is null for decision/policy diagnostics. `rule_refs` contains only actual engine references, never generated citations. Host payloads may contain hidden identities and are not client DTOs.

Managed original decisions/replay and event segments are streamed to private scratch during execution. Owner-only provisional delivery is implemented through `events.subscribe` with `topic: game_logs` and a game key; rows carry the original attempt ID and `committed: false`. Default engine history remains buffered. Low-disk admission now pauses before a batch when the configured free-space reserve cannot be met. Selected pending-segment writes now run on a workspace timer; the flush/delivery latency target remains unmeasured. See the implementation guide for exact status.

Cut event segments at 1,024 rows or 1 MiB uncompressed, whichever occurs first. Use independent zstd frames so seeking never requires decompressing the entire run; compression level 1 is the initial throughput-oriented choice to benchmark. Flush the currently selected game's pending segment at most 250 ms after new events arrive for live observation. Provisional events can precede a committed game; expose attempt ID and `committed: false`, clear those rows when an attempt is abandoned. Report statistics use only committed game keys.

The provisional stream copies canonical rows after their original capture write accepts them, without waiting for a sealed segment. This is observation, not a persistence acknowledgement; an unsynced row can disappear on crash. One lazy workspace timer checks selected detailed captures every 25 ms and writes/file-syncs a private compressed pending copy after 200 ms dirty time. It works while a policy call is busy. This targets the requirement above with scheduling headroom; filesystem stalls and multiple selected games still require measurement before claiming ≤250 ms completion. Pending copies remain outside the final inventory and recovery path; canonical final segments retain their original row/byte boundaries. A subscription starts at explicit next-decision/event offsets and sends future rows only. An empty active-attempt snapshot means no attempt is executing, not that saved history is absent. Read `logs.page` for complete committed history; reconnect discards the provisional view and never reruns a policy. Classified failure, cancellation, supersession and commit have distinct attempt-end notifications.

### Publish and recover

1. Worker writes a sibling `.partial-<attempt-id>` bundle. It never overwrites an already committed game key.
2. Flush/sync files, then write and sync `commit.json` with hashes. Atomically rename the complete directory to its final game key on the same filesystem; sync its parent where supported. Document platform-specific durability behavior before shipping that platform.
3. Registry/index writer discovers the new committed bundle, upserts its unique game key and increments committed count exactly once. Job completion waits for all required bundles; reports follow separately.
4. Emit committed progress. Update legacy `games.jsonl` and `run.json` projections through one writer. Their lag cannot redefine committed state.

Crash before publication: ignore/quarantine the incomplete attempt; deterministic local work can retry on explicit resume. A published valid bundle missing from SQLite: index it and repair counts. SQLite pointing at a missing/corrupt bundle: mark artifact corruption and stop resume pending repair; never count it as a win. Duplicate committed game keys with conflicting hashes are corruption, not “take newest.” Regenerate legacy projections from sorted committed bundles into temporary files and atomically replace them.

Direct API/external actions need the durable session journal in [[Workbench Play Sessions]] before acknowledging choices; a crash must not automatically repeat a billed call whose outcome is unknown. Until the API adapter records recoverable request outcomes, mark its interrupted game `requires_review` and keep it out of automatic retry.

### Bounded memory is a separate engine task

Implementation checkpoint: `engine::history::EventArchive` and runtime `EventSpool` provide opt-in acknowledged archival seams; `FactsAccumulator` shares incremental extraction logic and engine history is copy-on-write. Default managed capture has **not** enabled prefix release; an explicit library capture opt-in now integrates acknowledgement-checked release for acceptance work. Old full-buffer APIs guard against returning a suffix after explicit archival. Original replay/decision writing is streamed; complete consumer migration, bounded remaining metadata/state and measured equivalence remain necessary before the memory gate can pass. Owner-history name/causal readers and disk-backed managed fact-object storage are implemented, with behavioral acceptance pending. See [[Workbench Implementation Guide]] for exact activation/check status.

The engine currently retains its event vector, metrics read it at game end, and policy/view code can inspect history. Do not simply drain `Game.events`: that can change policy behavior, event indices or diagnostics. First introduce a monotonic event sink/archive abstraction with explicitly preserved history access and incremental fact collection; migrate consumers and compare deterministic output. Search clones must not duplicate archived logs. Until that work lands, advertise the measured supported maximum per-game history and stop safely with `LOG_MEMORY_LIMIT` rather than silently dropping rows or claiming bounded memory. Paging completed artifacts can ship earlier; the million-row/long-game gate cannot pass until backend memory is addressed.

Managed original execution now writes compressed decision rows and bounded event payload segments during play through a fallible runtime-owned capture sink. Managed original play and artifact seek no longer buffer replay/decision input vectors; default engine history, manifest checksum metadata and reconstructed state remain buffered; event-index segments/offsets now stream; default managed prefix release is not activated and no bounded long-game memory claim is made. Capture errors abort the attempt without creating statistical observations. See the streamed-capture checkpoint in [[Workbench Implementation Guide]] for exact implementation and remaining acceptance work.

Required migration inventory (recheck before coding): `experiment/facts.rs` scans completed events; migrate its counters to an incremental accumulator. `describe.rs` resolves historical object names and nearby causes; owner-history archive indexes/readers now exist, while session/seat projection and full activation remain pending. `view.rs::events_since` and `event_count` need absolute monotonic cursors. `kiln-policy/src/sense.rs` examines newly generated events in a search/probe; preserve that local delta behavior using absolute ranges. `runner.rs`, `inspect.rs` and `play.rs` consume/copy events; move managed paths to archive readers. `determinize.rs` clears clone events today; keep clones independent of the real-game archive. Preserve the existing full-buffer API for direct library consumers until an explicitly versioned migration. Engine code must not own filesystem/network writers; runtime drains archival batches only after all required consumers have acknowledged them.

At 1 MiB remaining writable space, writes may already fail; therefore use a preflight configurable reserve (default 1 GiB) and estimate log bytes from prior compatible runs. The managed executor now checks that reserve at batch admission and persists a storage pause reason; `.kiln/storage.json` configures it before service startup, as documented in [[Workbench Implementation Guide]]. Compatible-run byte estimation and in-flight handling remain pending. Below reserve, stop admitting games and request a pause. An estimate is shown as unknown if no suitable sample exists. Never delete events, downgrade retention or mislabel a partial game as complete to free disk. Retention changes create a new linked run in v1 so a run has one clear logging contract.

Full recovery now streams filesystem evidence into disk-backed audit state, and managed resume uses ledger membership instead of retaining all completed keys. Report staging now orders committed records on disk and streams projection/publication files; the legacy statistics builder still has corpus-sized collections, and performance/behavioral acceptance remains pending; see [[Workbench Implementation Guide]].

The initial bundle layout favors correctness and recovery. Millions of tiny game files can become an I/O bottleneck; measure both filesystem entries and bytes/game in W03. If necessary, add a separately versioned immutable multi-game pack with per-game commit/index entries after the bundle contract works. Do not hide that optimization inside an unversioned layout change or claim the million-game target from frontend virtualization alone.

## Event projection and replay semantics

Separate host evidence from `LogRowView`: `row_id`, `seq`, `turn`, `step`, `category`, `text`, authorized object references, rule references, `decision_offset`, and `committed`. Render text as text, never HTML. Use server-supplied structured filters, not string parsing of prose. Roles: workspace owner in analysis, seat participant, public spectator. Filtering/searching must occur after permission projection so counts and search hits do not reveal hidden cards.

Use existing event variants for casts, abilities, resolution, triggers, replacements, zone changes, damage, combat, counters and outcomes. Supplement with decision rows to show payment plans, ordering, chosen targets/options and pilot/fallback attribution. Do not claim a complete causal graph: most raw events do not carry parent-event IDs. An event may link to the choice that produced its batch, but that is not a proven rules cause.

Existing engine observation points are between `Game::apply` calls. A single call can emit several events and advance multiple internal procedures. Consequently selecting an event initially opens the **board after its decision batch**, labelled with that boundary. Exact mid-resolution board snapshots require additional engine instrumentation and a separate schema change; do not fabricate them from a text event. Timeline arrows step original choices, with turn/step jumps resolved through the index.

For replay seek, create `Game` from recorded setup and apply choices/concessions to the desired boundary, validating each ID. Cache at most eight in-memory state clones for the selected replay, subject to a 64 MiB cache budget. Their validity is keyed by engine/pool/setup identity. Disk snapshot serialization is deferred; initial random seeks can show an indexing/progress state and must be measured against the target. Final seek validates final hash. No hidden snapshot crosses to a client; serialize only the permitted view.

## Charts and statistical meaning

Saved report tables now have separate paged owner endpoints. `reports.cards` exposes per-card seen/cast/dead rates, GIH/opening-hand/cast win rates, IWD/q-values and first-cast turn summaries; the original confounding note accompanies the page. `reports.decks` exposes policy recipe/counters/errors plus recorded interaction and mana statistics. Rates use exact decimal-string counts and null estimates at zero denominator; absent metric objects remain null. Pages bind configuration/viewer/filter/revision, distinguish pending/failed/not-applicable/not-recorded/available and return exact matching row counts. They do not rerun a game. Both currently parse the bounded saved report (32 MiB cap); response paging does not yet remove that whole-source read. These saved-table endpoints do not claim exact card-based game drilldowns that the index cannot supply. Indexed deck/seat rate charts are described below.

Frontend charts display Rust-provided values. `charts.query` returns `chart_id`, `data_revision`, `config_id`, `unit`, `series`, `counts`, `warnings`, `filters`, `method` and `completeness: preliminary|final`. Counts include committed, planned, resolved, capped, failed attempts and paired exclusions as applicable. Missing metrics use `availability: not_recorded|not_applicable|building|available`, never fabricated zero values.

| Chart ID | Source and definition | Encoding and drilldown |
|---|---|---|
| `deck_win_rate` | Existing `DeckWinRate.win`; denominator is non-capped game observations for that deck | Horizontal dot + Wilson 95% interval; fixed 0–100% axis; click deck → its games |
| `seat_win_rate` | Existing per-deck `by_seat` | Grouped dots/intervals on a common axis; seat labels are 1-based; click deck/seat → exact subset |
| `outcome_counts` | Record outcomes, plus failed attempt counts separately | Counts and percentages by win/draw/lost/capped; opening-hand records in their own mode; click category |
| `win_turn_histogram` | Rust bins winning deck's own-turn values using the existing report conversion | Integer turn bars, count axis, common bins across comparisons; click turn range and winning deck |
| `mulligans` | `DeckMulligans.kept_at` and `hand_sizes` | Bars by mulligans taken; include kept size; do not assume 7/6/5 in multiplayer |
| `opening_features` | Existing `OpeningHandStats` | Feature rates and intervals; no win rate for `NotPlayed` |
| `paired_delta` | Existing `AbComparison`, plus pair exclusions | Horizontal difference interval centred on zero in percentage points; click variant → paired outcome table |
| `loss_destinations` | `WinRates.head_to_head` pod counts | Conditional count heatmap labelled “Who won when this deck lost?”; no 1v1 win-rate interpretation |
| `card_exposure` | Existing `CardStats` | Sortable table with small interval plots; display seen/cast denominators and correlation caveat |
| `run_progress` | `jobs.progress` durable count/monotonic active-time checkpoints; unknown legacy/crash time stays unknown | Completion/throughput traces; operational, excluded from deterministic report comparison |

True matchup matrices require separate experiments with comparable configurations. They are future capability-gated charts. Cumulative survival/incidence plots also remain deferred until censoring and competing outcomes have a specified estimator; the first release uses exact histograms and explicit unresolved counts. Do not infer a distribution from `Dist.mean/median/p10/p90`.

### Observed data comparison (US-8)

Provide a Reference data panel alongside a run report. Accept a user-supplied CSV or JSON table with `label`, `format`, `wins`, `games`, optional `seat`, `draws`, `date_from`, `date_to`, plus dataset-level `source_title`, `source_url`, `retrieved_on`, `denominator_definition` and `notes`. Require nonnegative integer counts, `wins <= games`, supported seat numbering, unique row keys and explicit format. Import parsing diagnostics identify row/column. Source URL is provenance, not permission to fetch/scrape. Preserve the original reference bytes and hash.

User explicitly maps reference labels to simulated deck IDs; never fuzzy-merge unlike decks. Show side-by-side observed and simulated rates/counts with clearly separate provenance and uncertainty. If counts exist, Rust computes the reference Wilson interval with its stated assumptions. A percentage without a denominator may be stored as a note but cannot receive a fabricated interval. Flag differing formats, seat aggregation, deck versions and denominator conventions as non-comparable; show the rows without an automated “validated” result. Real-world observations are not controlled paired trials. Existing realism target bands remain sourced heuristics, distinct from an imported dataset. This workflow supplies US-8 comparison without inventing tournament data access or treating simulator agreement as proof of rules correctness.

### Required numerical behavior

- Reuse existing seeded Wilson/bootstrap functions and rounding conventions. UI formats rates as percentages and differences as percentage points; it does not recompute intervals from rounded rates.
- If `n=0`, render **No observations**, a dash and no point/interval; existing placeholder `[0,1]` is not a measured result.
- Win-rate denominator includes draws and goldfish losses, excludes caps; opening-hand mode hides win charts. Example: 100 committed games, 10 capped, 5 draws, 25 wins for deck A → 25/90 = 27.78%, with 10% capped separately.
- A/B uses matching indices/seeds in the same paired experiment and drops a pair if either member is capped. Example: 100 planned pairs, 7 missing counterparts, 5 further capped pairs → 88 usable pairs, 12 exclusions. Do not compare 100 versus 88 denominators as though paired.
- In A/B, `delta = variant win rate - base win rate`. A +0.03 value displays **+3.0 pp**. Intervals crossing zero display **Unresolved at this sample size**; no winner badge based on point estimate alone.
- Report the selection caused by cap exclusions; no claim that excluding capped games yields an unbiased real-game win rate. Keep legacy report semantics unchanged while making the conditioning visible.
- Counts for engine/setup errors are separated in managed metadata. Legacy records that put these failures in `capped` are labelled **Legacy cap/error classification**; never reinterpret them silently.
- Repeated live previews are descriptive. No automatic stop-on-significance and no causal claims from card-in-hand win rates. Retain existing q-values where recorded; avoid proclaiming a “best card” from dozens of noisy comparisons.

Filter chips specify whether they filter the game list only or request recalculated statistics. A list filter does not silently change headline report values. Report/chart queries pin one committed-data revision, sort source game keys deterministically, and calculate summaries from all matching records in Rust. Initial raw bins and counts can stream; expensive bootstrap summaries update on explicit refresh or finalization, never 4 times a second.

## Graph presentation and exports

Use small Svelte SVG chart components for fixed chart types, maximum 2,000 visible marks. Rust supplies exact bins or an explicitly labelled aggregated view. Stable deck colors across screens, shapes/text for identity, visible axis units and sample counts, keyboard-accessible data table with the same selection actions. Preserve extrema and totals when aggregating operational time series; never downsample the statistical sample before estimation.

Exports: existing JSON/CSV/Markdown reports, chart SVG with title/units/interval method/sample size/filter/version captions, and viewer-authorized replay/log bundles. Use runtime artifact handles, no renderer-provided arbitrary file reads. A full replay includes hidden setup/seeds and is owner-only; a public log export contains projected text and cannot be used to recover hidden state. Filtered export includes the filter manifest. No vendor tokens, API keys or terminal environment in reproduction packages.

## Acceptance cases

1. Replay an API-piloted game while offline: no model request, original choices and final hash match.
2. Select an event inside a multi-event apply: boundary label appears; board is not claimed to be the exact intermediate event state.
3. Kill service between bundle rename and SQLite update: one committed game is recovered exactly once.
4. Search a seat log for an opponent's unrevealed card: no row, hit count or hidden object identifier leaks.
5. Open a run with all games capped: no 0% win-rate conclusion; cap counts remain visible.
6. Click a histogram bin: returned games match both deck and own-turn range; exported counts equal the displayed table.
7. Read a million-row run: memory scales with pages/caches, not total rows; per-game history is separately bounded and measured.

Related: [[Workbench Runtime Contract]], [[Workbench Screens and Interactions]], [[Visual Workbench Design Research]].

### Win-rate query implementation contract (2026-11-04)

The next indexed chart IDs are `deck_win_rate` and `seat_win_rate`, capability
advertised separately. They require one frozen configuration and recorded
`metrics.win_rates`; opening-hands mode is not applicable. Shared game filters
add optional `participant_deck` and `participant_seat` (1-based, positive).
Together they mean that deck occupied that seat, rather than identifying the
winner. They are also included in paging cursor identity. Existing winner/turn/
outcome filters continue to select the matching source games; conditional filters
are disclosed as selected observations, not substituted headline report values.

Each rate point uses deck label and series `all` or `Seat N`, with exact `count`
(wins), optional exact `denominator`, optional `fraction` and optional `ci95`.
It uses the report's Wilson and four-decimal rounding conventions. Deck rates
count a game once when a deck occurs in multiple seats. Seat rates count that
deck's observations in each seat. Synthetic passive `opponent` is excluded.
`sample_count` is matching non-capped, played games, not the sum of per-deck
exposures. Draws and goldfish losses remain in denominators. Zero-n points have
null rate/interval and null `games_filter`; nonzero points return an exact
contributing-denominator game filter. Existing count/histogram points keep their
object-shaped drilldown filter. Limit 500 points, cancellation/deadline and
revision pinning apply. Indexed lag forces preliminary completeness even if the
job is complete. These calculations require no original game/policy execution.

### Saved-report chart implementation contract (2026-11-04)

`mulligans`, `opening_features` and `paired_delta` are final saved-report chart
projections. They use the job/report revision, not the game-index revision, and
never recalculate statistics. Each requires one frozen configuration and omits
winner, outcome, turn and seat game filters; unsupported filters are rejected.
A participant-deck filter selects saved deck series for mulligans/opening features;
it is not supported for paired deltas. `building`/`failed` availability reflects
report state, with no fabricated points. Disabled/inapplicable metrics retain
explicit availability. Existing count/rate charts remain index-based/preliminary.

Mulligan series use saved kept-at counts/intervals and label each mulligan count
with its saved kept hand size. Their denominators include capped observations,
matching legacy report semantics; sample_count counts selected deck/seat hand
observations. Opening features use the exact saved feature counts/intervals and
have no game-win interpretation. Paired delta uses the existing variant-minus-base
fractional difference/paired-bootstrap interval; the GUI multiplies by 100 for
percentage points, with no unpaired comparison. Count is variant wins,
denominator/sample_count is usable pairs, and optional `excluded` records dropped
pairs. No point is a significance/winner badge. Zero-n estimates/intervals remain
null. These saved summaries have null game drilldowns: current indexed filters do
not represent exact feature/mulligan/pair membership. No approximate filter is
invented. All results have at most 500 points and the normal read cancellation,
frame size, immutable identity and saved-report source limits.

`loss_destinations` also projects the final saved report, via the new optional
`ConfigReportView.loss_destinations` exact-count map. Point series is the losing
deck, label is the recorded winning deck, and count is losing-seat observations.
The denominator is that losing deck's observations with a recorded winner;
fraction is the conditional destination share, with no invented interval.
`sample_count` counts those losing-seat observations, not unique games. Draws,
caps and outcomes without a recorded winner do not populate this matrix. Repeated
deck labels across seats preserve the original report's seat-count semantics.
A participant-deck filter selects the losing-deck series; no game drilldown is
claimed. This is a conditional count heatmap, not a duel matchup matrix.

### Operational history source (2026-11-04)

Use `jobs.progress` for the run-progress view. Its samples count committed originals
across the run's configurations against checkpointed admitted active milliseconds.
They exclude preparation/queue/pause/report phases and are separate from the
seeded report. Historical samples remain immutable; current job metadata may be
newer than the returned through-sequence. Paginate the pinned snapshot before
adding a fresh live observation. Do not infer a current checkpoint during an
in-flight long game, sum parallel per-game timings as elapsed time, fill a crash
gap with zero, or divide by a zero-millisecond interval. Missing cumulative timing
and unmeasured tails remain explicitly unknown. GUI collection/rendering and
operational throughput acceptance remain pending.

## Implemented original playback — 2026-11-07

The replay client now schedules original-choice seeks sequentially, with explicit
Play/Pause and selectable minimum delay after each completed seek. It never
calls a pilot or changes committed-game statistics. Errors and the final saved
boundary stop playback. Pause also invalidates late acknowledgements; a new play
generation cannot be stopped by a retired loop. Manual navigation, inspection,
hidden-document visibility and view destruction stop the timer.

Global-turn lookup uses an indexed `logs.page` query restricted to decision rows
and one global turn, then seeks the returned original choice offset. An empty
result reports no decision recorded and retains the current board. Newer manual
seeks and edits invalidate an older turn query. This implements a global-turn
jump, not arbitrary event reconstruction or a step-specific index/filter.

## Implemented step filtering — 2026-11-08

The preceding missing step-specific navigation item is now implemented for the
first recorded decision in a chosen global turn and optional recorded step.
Both replay navigation and ordinary log viewing call the same typed server-side
step filter, advertised as `logs.page:step_filter`. Category and text filters
remain independently composable. Missing/filtered-out decisions never create a
new observation or approximate a state. New step selection invalidates older
lookup replies. `kiln jobs logs ... --step PrecombatMain` exposes the same filter
to terminal agents through their existing account and the managed service.


## Implemented chart downloads — 2026-11-08

Every displayed chart offers JSON, CSV and standalone SVG exports. These export
exactly the returned chart/configuration snapshot, with its committed revision,
owner viewer, all-outcome query scope, method, completeness/availability, sample
count, failed attempts, warnings, per-point denominators/exclusions and contributing
game filters. Engine version/build and card-data/pool hashes come from the frozen
job identity. They do not recalculate a population or invoke a policy/provider.

JSON uses `kiln-chart-export/1`, includes explicit scope/filters/identity and the
complete `ChartView`, and keeps wide counters as decimal strings. CSV repeats
provenance on each row and quotes/escapes text. Formula-like text cells receive a
leading apostrophe; numeric negative estimates are preserved. Empty/unavailable
charts have one metadata row with empty point fields. Spreadsheet imports may
round wide counters unless imported as text; JSON is the exact typed interchange.

SVG is a self-contained bar/interval graphic with title, axis units, sample size,
exact row counts, method/version/filter captions and warnings. Signed paired
changes use a zero baseline and percentage-point labels; intervals crossing zero
are explicitly unresolved. Null estimates are labelled and do not draw an estimate.
The complete JSON package is embedded as escaped XML metadata; long row labels
are visually shortened but remain complete in tooltips/metadata. No scripts,
links, images or foreignObject content are emitted. SVG rejects more than 2,000
marks rather than dropping observations; JSON/CSV remain available. Geometry
uses approximate floating-point positions; authoritative counts stay exact text.

Implementation: `chart-export.ts` is a pure serializer; ReportChart supplies the
frozen job identity and exposes downloads of the already authorized DTO. The
renderer does not read artifact paths. Existing page-only log/report downloads
remain page-only. This slice does not implement full run/report/log/replay bundles,
public/seat projection exports, asynchronous `artifacts.export` or native save
location dialogs. New export controls and SVG typography still need login-session
visual, accessibility and native download acceptance. Structural checks alone do
not establish publication layout quality.
