---
type: index
status: living
tags: [research, index]
updated: 2026-12-29
---

# Research Index

## Prior art
- [[Prior Art - phase.rs]]: the closest analog (Rust, MIT/Apache, Oracle parser). ⭐ Highest leverage. M1 hands-on evaluation: [[phase.rs Evaluation]].
- [[Prior Art - Forge]]: Java, GPL-3.0, card script DSL, AI hints.
- [[Prior Art - XMage]]: Java, MIT, code per card. Used by MageBench.
- [[Prior Art - MTG Arena GRE]]: C++/CLIPS, a parser for ~80% of new cards, the whiteboard model.
- [[Prior Art - Others]]: mage-go, Magarena, goldfish calculators.

## Theory & AI
- [[MTG Complexity & Loops]]: MTG is Turing complete, so caps and shortcuts are necessary.
- [[MCTS & ISMCTS for MTG]]: ensemble determinization (Cowling et al. 2012), ISMCTS.
- [[LLMs Playing MTG]]: MageBench, MTG Bench, UrzaGPT.
- [[High-Level Play Principles]]: what strong cEDH players agree on (interaction for wins, turn order, development, card discipline); applied in [[Play Quality Audit]].
- [[Decision Model R&D]]: why simulated pods don't look like cEDH (once-a-turn activations block combos, forgotten library positions, a "fair Magic" evaluation) and the plan, [[M13 Goal-Directed Play]].

## Data & statistics
- [[Card Data Sources]] (in 06): Scryfall vs. MTGJSON.
- [[Oracle Text Corpus Analysis]] (in 05): 89% of distinct ability lines are unique.
- [[Statistics for Multiplayer Simulation]]: Wilson CIs, seat effects, paired A/B.
- [[cEDH Ground-Truth Data]]: EDHTop16, TopDeck, EDHREC, cedhstats.
- [[cEDH Meta Snapshot 2026-11]]: the top 30 commanders' real tournament lists (≈59% of the meta), their coverage (53.6% of slots verified) and the engine features that block them; the evidence for [[M15 Tournament Meta Decks]].

## Engineering

- [[History Archive Measurements]]: release-mode synthetic archive/RSS tradeoffs, raw samples and next profiling work (2026-11-06).
- [[Rust Ecosystem]]: candidate crates.
- [[AI-Agent Integration Research]] (in 07): MCP, CLI, Python. Tool-design guidance.
- [[Visual Workbench Design Research]]: source audit, primary-source GUI/runtime/accessibility research and implications for [[Workbench Implementation Guide]].

## Research backlog
- [x] Read phase.rs source: parser, decision model, AI (M1) → [[phase.rs Evaluation]]
- [ ] Read the full Cowling et al. 2012 papers (M9)
- [ ] Introspect the EDHTop16 GraphQL schema and check usage terms (M11)
- [ ] Topdeck.gg data availability
- [ ] Verify the ⚠ entries in the [[Tricky Interactions Catalog]] against Scryfall rulings
- [ ] Magarena architecture (low priority)
- [ ] LLM authorability: Rhai vs. Lua vs. YAML playbooks (M8)

### Desktop continuation evidence (2026-11-06)

Real Tauri/Svelte workbench, owner tools and durable local play are implemented.
See [[Workbench Implementation Guide]] and the `benchmarks/2026-11-06-desktop-*.json`
summaries: 233 workspace tests, actual service/DOM workflows and relocated bundle
IPC checks. Native graphics/performance/accessibility acceptance remains unverified;
LaunchServices/bootstrap failures are recorded separately from successful builds.

- [[Secure LAN Transport]] — implemented TLS/WebSocket host/client, trust research, exact bounds and remaining native Join/credential-store slice.

- [[Native Guest Profiles]] — implemented nonsecret durable references, OS leases, pending-action publication/recovery and ordered native storage controller; SQLite WAL fix and next actor/GUI contract.

- [[Card Long Tail Throughput]] — why the card tail is flat (one card per parser template), verification by construct (ADR-0017), and bulk IR generation behind deterministic gates (Q79).
