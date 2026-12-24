---
type: milestone
status: in-progress
milestone: M14
tags: [milestone, interfaces, gui, agents, multiplayer]
updated: 2026-11-10
---

# M14: Visual Workbench

**Goal:** A fast visual simulation workbench that shares runs with users' terminal agents, exposes detailed logs and useful statistical graphs, and grows into playable goldfish, AI and friend sessions.

Design: [[Visual Workbench Plan]]. Accepted architecture: [[ADR-0016 Visual Workbench and Shared Runtime]]. Implementation began 2026-11-03. The Unix shared service/client/CLI/MCP, original logs/reports, Tauri/Svelte desktop preview, owner tools and durable local play are implemented. Current local evidence includes 382 Rust tests, two desktop buffer tests, 88 DOM/real-service workflow groups, 13 route/history checks and ten service lifecycle groups. The document editor also has 20 pure round-trip checks; displayed chart export has 10 serialization/XML groups; structured play presentation has ten fixture groups. Native graphics/accessibility/performance, other platforms, native acceptance of structured choice controls, richer spatial play and LAN friend delivery remain incomplete. M13 owns play quality; broader formats depend on M12.

Implementation entry point: [[Workbench Implementation Guide]] (W00–W12, ordered dependencies and acceptance cases). Research: [[Visual Workbench Design Research]]. Detailed contracts: [[Workbench Runtime Contract]], [[Workbench Screens and Interactions]], [[Workbench Logs and Reports]], [[Workbench Play Sessions]]. Read only the task's relevant contract plus source seams; do not implement this whole milestone as one unbounded task.

## Checklist

### 14.0 Architecture and interaction spike

- [x] Map existing implementation, all user stories and future play requirements.
- [x] Research subscription/API routes and record provider boundaries.
- [x] Draft layouts, shared runtime architecture, logging/report design and performance budgets.
- [x] Review source-level replay/schema/privacy/statistical gaps and add explicit protocols, screen states, storage recovery, complete decision UI and bounded implementation tasks.
- [ ] Evaluate Tauri/Svelte against egui: both matching release hosts compile. Tool-session macOS graphical access prevents native measurements; no toolkit performance gate has passed.
- [ ] Measure headless baseline, per-game log sizes and full-log throughput on a named reference machine.
- [x] Accept ADR-0016 and record the GUI/multiplayer scope expansion and interface extension explicitly.

### 14.1 Shared runtime and external terminal agents

- [x] W01 initial strict workspace protocol, exact wide integers, separate schema/TypeScript export and compatibility tests; legacy v1 schemas unchanged.
- [x] W02 canonical workspace identity/OS locks, SQLite registry, frozen input snapshots, durable idempotency, revision checks, restart interruption and backup.
- [x] W03 original detailed/compact captures, segmented checksummed bundles, original-choice replay and separate execution failures; initial capture/publication/recovery checks passed.
- [ ] W04 acceptance: managed local execution and workspace FIFO leases are implemented; scheduler/control/restart/report-equivalence checks pass locally; broader failure/load and performance gates remain.
- [x] Initial CLI: `kiln workspace init --workspace PATH [--json]`, independent of card data and model credentials.

- [ ] Finish W05: initial service ownership/discovery/handshake, bounded Unix framing and managed MCP forwarding are implemented; local process/concurrency, automatic autostart/reconnect and owner subscriptions pass local checks. Windows and broader platform/load acceptance remain.
- [ ] Finish validation of durable IDs, immutable spec inputs, global worker budget, idempotent submission and exclusive run writers; implementation is present.
- [x] Initial managed CLI/MCP routing and workspace-bound setup configuration implemented; runtime acceptance is recorded separately.
- [ ] Establish job recovery, cancel/resume semantics and independent GUI/service lifecycle.
- [ ] Show honest external-agent billing/auth status; no automatic API fallback.
- [ ] Demonstrate external Claude Code/Codex → shared run, without requiring a model key in Kiln.

Initial structured local choice controls are implemented for all 29 native decision kinds: prompts, typed action groups, visible references and payment previews, with original-index fallback. Board controls filter choices without consuming them. Native and complex real-game acceptance remain; see the current implementation-guide checkpoint.

### 14.2 Simulation workbench

- [x] Initial stable internal run/game/session routes with Back/Forward, workspace binding, copied/opened links, cursor/filter/scroll restoration and concealed play restoration. Named multi-draft/deck routes and native navigation acceptance remain.

- [ ] Deck/coverage browser and spec editor: basic form and complete raw spec workflow implemented; document round trips preserve advanced inputs. Additional form seats/variants and native walkthroughs remain.
- [ ] Run queue, progress, resource controls and lost-reply recovery are implemented and DOM-tested; native walkthroughs remain.
- [ ] Complete log delivery/memory/disk gates; original captures, compressed bundles and owner indexed game/log queries are implemented.
- [ ] Capture every original choice; historical inspection must never rerun a model/policy. Resolve bounded engine history before claiming long-game memory support (Q56).
- [ ] Production-preview log viewer/live flush are implemented; native accessibility/performance acceptance remains; owner log filters, independent job subscriptions and original-boundary seek operations are implemented.
- [x] Displayed chart JSON/CSV/SVG exports preserve counters, scope/revision, method and frozen engine/data identity; native download/visual acceptance remains.
- [x] Owner complete run/game exports: durable service journal, finite committed snapshot, portable inputs/ready reports, per-file digests, GUI/CLI recovery and cancellation. Filtered/seat/public exports, large-load/native acceptance and archive/import/restore remain.
- [ ] Production-preview report UI is implemented; native acceptance and filtered/seat/public exports remain; summary/hand/paired projections, validity warnings and outcome/own-turn chart aggregates with game drilldowns are implemented.
- [ ] Replays, exports, pinned versions, scenario/judge and policy/developer views.

### 14.3 Playable local sessions

- [ ] Generalize one-external-seat LiveGame to multiple seat controllers and separate viewers.
- [ ] Authoritative IDs/revisions, durable command deduplication and explicit seat handoffs are implemented and locally tested; full play acceptance remains.
- [ ] Complete human choice UI: casting/payment/targeting, mulligans, combat and ordering.
- [ ] Local goldfish/human vs Rust AI preview has explicit automation/stop and durable recovery; full-game native walkthroughs remain.

### 14.4 Friends

- [ ] LAN/direct hosting selected; internet relay deferred. Hashed credentials, scoped inputs/views/options, durable audience logs, lobby readiness/start/leases and independent health share the original actor. Actual TLS 1.3 pinned-root/IP SAN WebSockets and native Rust client now exist, with strict guest-only wire methods, bounded queues/sockets and room cancellation. Play has the owner host panel for reserved seats, readiness/Start, listener lifecycle, full temporary fingerprint and explicitly revealed invitations. Eight real loopback transport groups and the full 382-test Rust regression pass. The immutable credential vault, corrected macOS Keychain adapter, durable native profile references/storage controller and published Join/move gate now pass deterministic/socket tests, but real authenticated Keychain CRUD acceptance remains open. The initial Unavailable result masked an adapter request bug; the corrected no-prompt probe now reports Locked. Native store/manager integration and acceptance, stable host identity, native background health, guest Join/play GUI, privacy/load and native/cross-device acceptance still gate delivery. Bundled SQLite is updated to 3.54.1 to include its documented WAL-reset fix; linked-version and older copied-workspace compatibility checks pass. See [[Native Guest Profiles]], [[Secure LAN Transport]] and current phase evidence in [[Workbench Implementation Guide]].
- [ ] Invitations/seat identity, viewer-specific snapshots/logs and hidden-information isolation.
- [ ] Reconnect cursors, timeouts/concession, spectators and documented undo behavior.
- [ ] Human/AI mixed seats with server-side legal-choice validation.
- [ ] Restrict external seat-agent artifact access for fairness claims; label unrestricted local analysis otherwise (Q57).

### 14.5 Optional integrations and release

- [ ] Embedded official CLI terminal or structured Codex adapter, after provider review.
- [ ] Explicit API pilot setup with budgets; bounded provider compatibility checks when authorized.
- [ ] Portable engine/data discovery, desktop packaging and platform accessibility checks.
- [ ] Record measured responsiveness, memory/storage and throughput against the design budgets.

## Exit criteria

The simulation workbench slice delivers the simulation/judge/report workflows in US-1 through US-5 and US-8; US-6's visual controller follows in local play and existing live MCP remains usable. US-7 links library/schema/artifact workflows; M12 still owns Python/WASM delivery. An external terminal agent and GUI observe/control one job; disconnecting either leaves durable execution intact. Detailed game logs and report charts lead to the same original-choice replay and show sample size/validity. Missing agent responses preserve the pending decision; a confirmed subscription limit never triggers API billing fallback. Measured observation overhead meets the recorded budget.

Local play and friend play have separate release gates: complete legal-choice input, reliable reconnection and no unauthorized hidden information in clients, logs or prompts. They need not delay the first useful simulation workbench.
