---
type: index
status: living
tags: [adr, index]
updated: 2026-12-29
---

# ADR Index

A live table is in `Decisions.base`. New ADRs use the [[ADR Template]]. Accepted ADRs are never edited in substance. They're superseded by a new ADR instead.

| ADR | Title | Status |
|---|---|---|
| [[ADR-0001 Rust as Engine Language]] | Rust | ✅ accepted |
| [[ADR-0002 Licensing and Card Data Distribution]] | MIT/Apache; data fetched, not bundled | ✅ accepted |
| [[ADR-0003 Docs as Obsidian Vault in Repo]] | Docs-as-vault | ✅ accepted |
| [[ADR-0004 Engine as Decision State Machine]] | PendingDecision/Choice state machine | ✅ accepted 2026-10-21 |
| [[ADR-0005 Determinism and Replay]] | Seeded, replayable, bit-identical | ✅ accepted 2026-10-21 |
| [[ADR-0006 Pluggable Decision-Makers]] | All four policy kinds | ✅ accepted |
| [[ADR-0007 Card Definition Approach]] | How cards get behaviour | ✅ accepted 2026-10-21: D (hybrid) |
| [[ADR-0008 AI-Agent and External Interfaces]] | Protocol + CLI + MCP + docs (+ Py/WASM) | ✅ accepted (M8) |
| [[ADR-0009 Card Data Source of Truth]] | Scryfall primary, MTGJSON secondary | ✅ accepted 2026-10-21 |
| [[ADR-0010 Commander-First N-Player Core]] | Commander-first | ✅ accepted |
| [[ADR-0011 Experiment Spec and Report Schema]] | Spec, report, replay schemas | ✅ accepted (M7) |
| [[ADR-0012 Relationship to phase.rs]] | E3: borrow selectively (clean-room core) | ✅ accepted |
| [[ADR-0013 Project Name]] | Kiln; crate `kiln-mtg`, `kiln-*` workspace | ✅ accepted |
| [[ADR-0014 Search AI Design]] | Own-decision SO-ISMCTS, greedy playouts, integer PUCT | ✅ accepted 2026-10-28 (M9) |
| [[ADR-0015 Goal-Directed Play]] | Progress budget instead of once-a-turn guards, engine-verified win lines, evaluation v2, learned integer weights | 📝 proposed 2026-11-02 (M13) |
| [[ADR-0016 Visual Workbench and Shared Runtime]] | Rust workspace service, desktop workbench, subscription terminal agents, logs/reports and future play | ✅ accepted 2026-11-03; desktop measurements pending (M14) |
| [[ADR-0017 Construct-Level Card Verification]] | A parser-built card is verified when every IR construct it uses has a scenario-verified card; supersedes ADR-0007's scenario-per-card rule | ✅ accepted 2026-12-29 (M15) |
