---
type: research
status: living
tags: [interfaces, gui, agents, simulation, multiplayer]
updated: 2026-11-03
---

# Visual Workbench Plan

## Product direction

Build a desktop workbench over Kiln's Rust engine and simulation lab. Users can run everything through forms, their existing terminal agent, or both together. Prioritize subscription-authenticated Claude Code and Codex alongside explicit API billing. The same board and decision components should eventually support goldfishing, playing AI, and playing friends.

[[ADR-0016 Visual Workbench and Shared Runtime]] accepts this scope expansion; [[M14 Visual Workbench]] breaks it into deliverable slices. Implementation began with the workspace protocol and durable registry on 2026-11-03. The GUI, shared execution service and playable sessions are still pending. [[Workbench Implementation Guide]] records exact task status. M13 play quality remains a dependency for credible simulation and AI opponents. Displaying better graphs does not improve the underlying pilots.

## Implementation reading map

The 2026-11-03 review expanded this overview into the following contracts. Use their explicit behavior when an overview sketch is less precise. All describe proposed work; existing source and accepted formats remain authoritative for today's implementation.

| Document | Purpose |
|---|---|
| [[Visual Workbench Design Research]] | Primary-source research, actual code findings, design rationale and confidence limits |
| [[Workbench Implementation Guide]] | Start here for bounded tasks W00–W12, dependencies, source seams and acceptance evidence |
| [[Workbench Runtime Contract]] | Process ownership, protocol, job lifecycle, scheduling, persistence and compatibility |
| [[Workbench Screens and Interactions]] | Screen layouts, controls, states, accessibility and data mappings |
| [[Workbench Logs and Reports]] | Original-choice traces, storage/recovery, event projection, chart definitions and statistical edge cases |
| [[Workbench Play Sessions]] | Legal-choice UI, controller ownership, privacy, crash recovery and friend-play boundaries |

## Existing implementation and gaps

| Area | Present in the repository | Work needed |
|---|---|---|
| Execution | Rust engine, Rayon batch runner, seed-based experiments | Shared scheduling and resource limits across concurrent runs |
| Protocol | `kiln-spec/1`, report/record schemas, CLI JSON, stdio MCP | Versioned job/session commands, event subscriptions, capability discovery |
| Jobs | MCP process owns an in-memory job map; run files support resume | Durable ownership shared by GUI and separate terminal processes |
| Logs | Optional raw events, selected replays, progress JSONL | Live subscriptions, indexed per-game logs, retention controls |
| Agent pilot | `LiveGame` supports one external seat; MCP saves moves | Multiple human/agent seats, independent viewer cursors and control leases |
| Paid LLM pilot | `kiln-sim/src/llm.rs` calls Anthropic Messages API | Distinct adapter for terminal agents; subscription is not a flag on this policy |
| UI | Judge and replay CLI; future WASM/Python plans | Visual board, experiment editor, reports, session controls |

Code anchors: `crates/kiln-mcp/src/lib.rs`, `crates/kiln-mtg/src/mcp.rs`, `crates/kiln-sim/src/{live,llm}.rs`, `crates/kiln-sim/src/experiment/{store,inspect,stats}.rs`, and `crates/kiln-protocol/src/`.

Today the MCP work directory defaults to `work/`, whereas CLI examples write under `runs/`. Sharing a directory alone does not share ownership, cancellation or live games. The new runtime must unify these explicitly. Existing CLI artifacts remain importable.

## Subscription and API execution

Separate **who coordinates the experiment** from **who plays each seat**. A subscription agent can prepare a spec, start 5,000 games with Rust policies, inspect results and summarize them. That consumes agent usage around tool calls; the engine executes the games locally. An agent piloting a seat consumes usage at decision boundaries and runs much slower. Local form-driven runs with Rust policies need no model account.

| Connection | Authentication and billing | Initial support |
|---|---|---|
| External Claude Code | User signs into the official CLI with their Claude plan, or their API account | Primary path: CLI/MCP tools, visible GUI jobs |
| External Codex | User signs into the official CLI with ChatGPT, or an API key | Primary path: same CLI/MCP tools |
| Agent inside the workbench | Official binary/protocol, provider-specific authentication | Later, after compatibility and distribution review |
| Direct model API | Explicit provider key and usage budget | Existing Anthropic pilot first; additional providers are separate adapters |
| Local/offline | Greedy, search, playbook or human decisions | Full support without an LLM |

Claude Code supports Pro subscription use. An `ANTHROPIC_API_KEY` can select API billing instead, so diagnostics must surface that conflict without reading or displaying secrets. [Claude subscription authentication](https://support.claude.com/en/articles/11145838-use-claude-code-with-your-pro-max-or-ultra-plan).

Codex supports ChatGPT subscription authentication and separate API-key billing. Report its active authentication mode using official status interfaces. [OpenAI authentication](https://learn.chatgpt.com/docs/auth).

For embedded Claude Code, use the unmodified vendor binary and native login. Current terms impose conditions on offering it in products and prohibit intermediating users' Claude credentials. Do not build a custom Claude subscription login or token proxy. [Claude Code product and credential rules](https://code.claude.com/docs/en/legal-and-compliance).

Current Claude support documentation says plan-authenticated Agent SDK and `claude -p` use still draw from subscription limits; API-key execution is a different billing route, including any plan-linked API credits. Because these arrangements can change, keep embedding optional and recheck before release. [Claude Agent SDK plan usage](https://support.claude.com/en/articles/15036540-use-the-claude-agent-sdk-with-your-claude-plan).

Codex app-server offers structured conversations, approvals, authentication status and usage notifications. Its documentation distinguishes local/open-source use from commercial or hosted integration, for which Sign in with ChatGPT is the relevant route. Do not assume an embedded local integration authorizes a hosted service. [Codex app-server](https://learn.chatgpt.com/docs/app-server).

### Concrete user flow

1. Open a workspace. Data setup checks engine/card DB versions and available capabilities.
2. Choose **Use existing terminal agent**, **Run without an agent**, or **Configure API**. Subscription access never requires a Kiln API key.
3. For an existing agent, show registration commands derived from `kiln mcp setup` with an explicit workspace. Current setup already prints Claude/Codex commands; shared-runtime connection is new work.
4. User authenticates in the vendor CLI and asks it to run an experiment. Kiln registers that job in the shared workspace and the GUI receives its ID and progress.
5. User watches logs or reports in the GUI while the agent continues in its terminal. Either authorized interface can stop the same job.
6. When the external agent stops answering, preserve the pending decision and show waiting for controller. Show a usage-limit reason only when an official adapter or user supplies it; MCP alone cannot distinguish quota exhaustion from inactivity. Independent Rust batch jobs continue. Resuming never silently changes the pilot or billing route.

Billing state belongs to the agent connection: `subscription`, `api`, `local`, or `unknown`, with when/how it was observed. For external terminals, display user-confirmed or unknown status if no official status is available. Kiln cannot guarantee another terminal's credentials or prevent that user enabling vendor extra usage. Never promise unlimited or universally free subscription execution. Never fall back from subscription to API. API adapters enforce configured request/token limits; dollar amounts remain estimates until provider accounting confirms them.

## Layout and navigation

Desktop first, with resizable panels, keyboard navigation, text scaling, visible focus, screen-reader labels and status conveyed through text as well as color. A compact window collapses the inspectors into tabs. The agent panel is optional; every essential workflow has direct controls.

```text
┌ Workspace / connection ─────────────────── Jobs 3 ── Agent: subscription ┐
│ Navigation │ Experiment / Report / Game tabs             │ Inspector    │
│            │                                             │              │
│ Overview   │ Main editor, charts, or board                │ Card text    │
│ Decks      │                                             │ Coverage     │
│ Experiments│                                             │ Legal choices│
│ Runs       │                                             │ Explanation  │
│ Games      ├─────────────────────────────────────────────┤              │
│ Judge      │ Activity | Game log | Agent | Terminal        │              │
│ Policies   │ Filter/search; follow latest; pause scrolling │              │
│ Data & Dev │                                             │              │
└ Engine / data version ─── worker budget ─── log storage ─────────────────┘
```

| Workspace | Primary interactions and outputs |
|---|---|
| Overview | Recent projects, active jobs, failed runs, data readiness, quick actions |
| Decks | Paste/file import, commanders, legalities, exact unsupported-card reasons, variants and immutable deck snapshots; URL providers only when implemented |
| Experiments | Pod, goldfish, opening hands, A/B and sweeps; deck/seat matrix, policies, balanced seating, seeds, sample size, metrics, log retention, resource and agent budgets; YAML round trip |
| Runs | Queue, progress, throughput, ETA range, worker usage, cancellation and resume; drill from configuration to individual game |
| Reports | Graphs, tables, paired comparisons, card analytics, caveats and exports |
| Games | Live observation and replay, selected viewer, timeline, full logs, later interactive play |
| Judge | Scenario editor, board setup, legal options, explanation and rule references; save reproducible scenarios |
| Policies | Baseline/search controls, Rhai editor and validation, pilot comparisons, fallback and decision audits |
| Data & Dev | Fetch/build versions, coverage, verification evidence, scenarios, puzzles and regression artifacts |
| Connections | External terminals, optional embedded agents, explicit API setup, capabilities and usage state |

This covers [[User Stories]] US-1 through US-8, plus developer card/rules work. Unsupported formats appear with their dependency rather than selectable controls that fail later. Future seat/team/zone layouts derive from engine capabilities; do not hard-code four-player Commander into the presentation model.

## Detailed logs and bulk reports

Each game gets an identity `(run_id, configuration_id, game_index)`. Its detail view shows turn/phase/step, active player and priority holder, seat policies, board, stack, visible zones and a searchable chronological log. Include casts, activations, targets, choices, costs and mana payment, zone changes, triggers, resolutions, combat, damage, state changes, outcomes and policy fallbacks **where the engine emits them**. Audit missing event types before claiming complete coverage. Show an agent rationale only if recorded; label search scores and policy diagnostics separately from rules facts.

Selecting a log entry focuses its recorded decision boundary, related cards and choice. The first version labels the board as after that decision batch: the current engine can emit multiple events inside one apply call and does not expose every intermediate board. Filters include turn, player, card/object, event type, errors and fallbacks. Support follow-live, stop following, copy selection, bookmark and export. Distinguish no-op observations from actual game events. Keep service errors and terminal output in separate activity streams so an agent crash cannot be mistaken for a game action.

Detailed logging is a first-class requirement for bulk games too. Proposed default: **structured event logs for every game**, compressed and indexed in Rust, with verbose search trees and agent transcripts separately opt-in. Every managed game also records its original choices. A clearly labelled compact mode stores those choices and reconstructs detailed events without calling a policy/model again. Pin engine/data identities and preserve recorded setup flags; unrecorded reasoning cannot be recovered. Existing replay regeneration is insufficient for this guarantee. Never silently reduce retention when disk is low: stop admission and pause or report a recoverable write failure, preserving committed evidence. In v1 a retention change creates a new linked run. See [[Workbench Logs and Reports]] for publication/recovery and memory requirements.

The GUI subscribes only to selected games and batched progress. Logging every game to disk does not mean streaming every event to the UI. A spectator must not block batch execution; lagging viewers receive a cursor and fetch older pages.

Bulk reports should include:

| Graph/table | Question it answers |
|---|---|
| Win rates with 95% intervals and sample counts | How does each deck perform under this pilot and pod? |
| Seat breakdown and draw/cap/failure rates | Is position or an execution limit distorting the result? |
| Win-turn histogram and unresolved outcome counts | When do games end? Cumulative survival/incidence curves need a later specified estimator |
| Opening-hand/mulligan distributions | How reliably does the deck start? |
| Paired A/B delta with interval | Does a swap improve the measured outcome on paired seeds? |
| Variant comparison and pod loss-destination heatmap | Which configurations differ, and who won when a deck lost? True matchup rates require separate experiments |
| Card usage, draw/cast/win-condition metrics | What happened with each card, with exposure denominators? |
| Decision/fallback and play-quality diagnostics | Did the intended policy actually play, and what limits apply? |
| Throughput, completion and log storage | What is the run doing operationally? |

Graphs filter into their underlying game rows and replays. Pair each chart with an accessible table and export. Separate preliminary from final statistics; repeated inspection is not a statistical stopping rule. Use paired-difference intervals for A/B conclusions rather than overlap of marginal win-rate intervals. Capped games are censored/unresolved where appropriate, never quietly treated as losses or completed win turns. Avoid causal claims from per-card correlations. Display coverage, deck/policy versions, seed scheme, sample counts and realism warnings beside conclusions. New metrics require versioned report support; a UI should not invent missing data.

## Board that grows into play

Use a shared `GameView` renderer for live observation, replays, judge scenarios and playable sessions. Keep rendering separate from a `DecisionController`. Replay has no controller; a human controller or external agent submits one legal choice against the current decision revision.

The board includes opponent summaries, configurable seat arrangement, battlefield groups, stack, command zone, hand, graveyard/exile inspectors, life/poison/commander damage and turn timeline. Prefer readable card rows and compact groups at large board sizes; card art is optional, fetched separately and cached under source terms. The stack and legal choices must remain usable with art disabled.

Human input needs more than clicking a card: targets, modes, X, mana sources/plans, alternative costs, mulligan bottoming, attacks/blocks, trigger/replacement ordering, shortcuts and commander choices. The engine remains authoritative for every legal option. Explicit auto-pass/stop rules are visible and scoped to a seat; pausing observation is different from pausing gameplay.

| Stage | Play capability | Required boundary |
|---|---|---|
| Initial | Watch live games and inspect replays/judge states | Viewer-specific snapshots and event cursors |
| Local play | Goldfish, human vs AI, local seats | Generalize the current one-external-seat `LiveGame`; human control and explicit handoff |
| Friends | Host-authoritative private matches | Seat identity, invitations, reconnect, privacy-filtered views and per-seat clocks/settings |
| Later deployment | Optional hosted sessions | Separate service operations, provider permissions and distribution decision |

Friend play uses a host engine and version/card-DB handshake. Clients submit intent/choices, never authoritative state. A server issues seat capabilities, validates ownership and decision revision, deduplicates retries and sends only that viewer's authorized information. Library order and opponents' hands must never reach an unauthorized client or agent prompt. Omniscient views require an authorized analysis session or postgame reveal. Decklist visibility is independent from hand visibility.

Reconnect restores the last acknowledged cursor and current pending choice without repeating it. Decide disconnect timeout, concession, spectator delay and undo policy explicitly. For internet friends, provide authenticated relay/connectivity work; a local socket or a browser build does not solve NAT traversal. Private friend matches do not imply a ranked matchmaking service.

## Implementation architecture

Recommend **Tauri 2 with a Svelte/TypeScript view layer and a Rust runtime**. Tauri uses the system webview and supports a Rust backend; that is a useful packaging fit, not evidence that it wins every performance comparison. [Tauri architecture overview](https://v2.tauri.app/start/).

Keep rules, simulations, scheduling, compression, indexing and statistical aggregation in Rust. TypeScript renders bounded view models and collects input. Avoid adding C/C++/Zig without a measured bottleneck; extra language boundaries do not inherently improve speed. Use native Rust GUI `egui` as the comparison candidate: it supports native/web rendering and accessibility integrations, but rich document, table and terminal workflows need their own assessment. [egui project](https://github.com/emilk/egui).

```mermaid
flowchart LR
  GUI[Tauri workbench] --> RT[Local Rust workspace service]
  Agent[User's terminal agent] --> MCP[stdio MCP adapter]
  CLI[Kiln CLI] --> RT
  MCP --> RT
  RT --> Jobs[Scheduler and Rust workers]
  RT --> Sessions[Authoritative game sessions]
  Jobs --> Core[Existing sim and engine crates]
  Sessions --> Core
  Jobs --> Store[Run artifacts and event logs]
  Sessions --> Store
  Store --> Reports[Rust report and query layer]
  Reports --> GUI
```

Proposed boundaries:

- `kiln-runtime`: shared application commands, scheduler, job/session lifecycle and workspace events. Extract orchestration out of MCP rather than depending on MCP handlers.
- `kiln-service`: independently running local process, one owner per canonical workspace. Unix socket on Unix and named pipe on Windows, with OS access controls and workspace identity handshake. Autostart under a workspace lock; handle simultaneous clients starting it.
- `kiln-protocol`: additive schemas for job IDs, requests, view models and cursor events, keeping existing spec/report formats usable. Send protocol/engine/data capabilities on connection.
- `kiln-desktop` plus `ui/`: Tauri bridge and Svelte UI. One thin transport adapter to the same service as CLI and MCP. No public job HTTP endpoint is needed for desktop v1.
- Later network match transport: authenticated connection to the session owner, with the same domain commands but separately reviewed authorization and redaction.

Existing scripts can retain direct CLI execution. Such runs need an exclusive artifact-directory lock; opening them in the GUI imports or observes artifacts but does not falsely claim live cancellation control. New managed runs route through the service. Before shipping installed builds, remove repo-root assumptions from asset/data discovery.

### Ownership, state and concurrency

Use a durable SQLite registry for authoritative job/control metadata and a separate rebuildable artifact index. New managed game bundles hold canonical original evidence; legacy JSONL/manifest/report files are compatible projections. Give each run an opaque ID separate from its display name. Freeze resolved spec, decks, engine/card/policy hashes and retention settings at submission; duplicate launches use idempotency keys and cannot append into one directory concurrently. See [[Workbench Runtime Contract]] for the registry/metadata boundary and [[Workbench Logs and Reports]] for atomic bundle publication.

Each game session has one mutation owner and serialized commands. Requests carry `(session_id, seat_id, decision_id, revision, request_id)`; stale revisions fail with the current choice, and repeated request IDs return the earlier result. GUI and agent cannot both own a seat without an explicit handoff. Give each viewer its own log cursor: the current compact live payload tracks what has been shown and cannot be shared as one global cursor.

The service survives GUI/agent disconnection. Persist transitions and choices before acknowledging them; publish completion only after artifacts are committed. Recover interrupted jobs from durable checkpoints; explicit resume may retry uncommitted deterministic work, while uncertain paid requests require review. The runtime contract defines queued/running/pause_requested/paused/cancelling/cancelled/complete/failed/interrupted states. Pause drains current games; cancel discards uncommitted attempts. Arbitrary in-memory search does not resume after process death. The detailed contracts specify durable publication and cancellation boundaries.

## Speed, responsiveness and resource budgets

Use a global worker budget: current runs create separate Rayon pools, so many jobs could oversubscribe the machine. Account for search parallelism and live sessions; reserve capacity for interactive work and apply backpressure. Keep model/network calls outside CPU worker pools. Share immutable card data, cache validated specs and compiled playbooks, and retain deterministic game-index scheduling independent of completion order.

Batch service messages; send bounded projected views and visible rows rather than raw game state on every event. Start with progress at 4 Hz, selected live views up to 10 Hz and terminal frames independently. Prefer snapshots initially; deltas require revision checks. Virtualize logs/tables, index turn/event offsets and retain bounded UI caches. Use paginated replay seeks/checkpoints, lazy card art and reduced-motion settings. Downsample operational chart series in Rust while preserving counts and extrema; compute statistical summaries from full records. Preserve integer/deterministic engine behavior under [[ADR-0005 Determinism and Replay]]; display timestamps and frame scheduling never affect choices.

Provisional targets, to be measured on a recorded reference machine and release build:

| Measure | Target |
|---|---|
| Input/scroll responsiveness | p95 below 100 ms; approximately 60 fps while scrolling |
| Warm workspace open | First usable view within 1 s, with data loading asynchronously |
| Job start | ID/queued response within 100 ms after validation; preparation shown separately |
| Observer cost | GUI attached vs headless with the same log mode: under 5% throughput loss |
| Detailed logs | Initial goal under 15% throughput loss vs compact mode; measure storage/game too |
| Large runs | A million game rows and multi-GB logs without loading them all into UI memory |
| Replay seek | p95 under 100 ms after index creation on the selected reference corpus |

These are budgets, not benchmark results. Profile the UI under concurrent search jobs and heavy event logs before confirming the toolkit. Optimize measured CPU/I/O bottlenecks; do not make simulations render in real time. Browser-only delivery is a later complement: ordinary browsers cannot directly own a user's terminal agent, so subscription terminal integration still needs a local companion or explicitly authorized remote host.

## Rollout and evidence

See [[M14 Visual Workbench]] for ordered work. The first complete slice is external subscription agent → shared job → live progress/logs → report graph → game replay, with no embedded model dependency. Next generalize sessions for local play; implement friend networking after the authoritative session/privacy boundary works.

Plan acceptance evidence includes consistent commands across CLI/MCP/GUI, restart recovery, per-game logging, chart-to-replay navigation, inaccessible hidden information, subscription-limit pausing without billing fallback, and measured throughput with the GUI attached. Future provider compatibility checks should be explicitly authorized and bounded; no paid calls or simulations were needed to write this plan.

## Sources

Provider/platform documentation consulted 2026-11-03; revalidate before implementing authentication or distribution.

- [Claude Code subscription authentication](https://support.claude.com/en/articles/11145838-use-claude-code-with-your-pro-max-or-ultra-plan)
- [Claude Agent SDK plan usage](https://support.claude.com/en/articles/15036540-use-the-claude-agent-sdk-with-your-claude-plan)
- [Claude Code product and credential rules](https://code.claude.com/docs/en/legal-and-compliance)
- [Claude Code MCP integration](https://code.claude.com/docs/en/mcp)
- [OpenAI authentication](https://learn.chatgpt.com/docs/auth)
- [Codex app-server](https://learn.chatgpt.com/docs/app-server)
- [Tauri](https://v2.tauri.app/start/)
- [egui](https://github.com/emilk/egui)
- Repository: [[User Stories]], [[Scope & Non-Goals]], [[ADR-0008 AI-Agent and External Interfaces]], [[MCP Server Tool Catalog]], [[C - LLM Live Decisions]], [[Hidden Information & Player Views]], [[Statistics for Multiplayer Simulation]].
