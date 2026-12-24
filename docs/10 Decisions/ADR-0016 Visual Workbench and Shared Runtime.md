---
type: adr
status: accepted
decided: 2026-11-03
supersedes:
tags: [adr, interfaces, gui, agents, multiplayer]
updated: 2026-11-03
---

# ADR-0016: Visual Workbench and Shared Runtime

## Context

The user requested GUI planning on 2026-11-03, prioritizing terminal agents using subscriptions or API credits, detailed game logs, bulk graphs/statistics and a path to goldfish, AI and friend play. [[Visual Workbench Plan]] records implementation research and layouts.

[[Scope & Non-Goals]] currently excludes a GUI and human multiplayer hosting. [[ADR-0008 AI-Agent and External Interfaces]] does not include a shared workspace service and explicitly defers an HTTP job service. A local socket service does not itself contradict the HTTP restriction. This proposal extends the interface architecture and, on acceptance, supersedes the two relevant GUI/multiplayer scope exclusions. Existing interfaces remain supported; public job HTTP hosting remains deferred. Accepted ADR-0008 is not silently rewritten.

## Options

1. Independent GUI with file polling: easy to start, insufficient for shared cancellation, live decisions and eventual play.
2. Browser-only app: useful for reports, needs a companion for local terminal agents.
3. Rust desktop GUI with shared service: viable; evaluate egui for the native alternative.
4. Tauri desktop workbench with shared Rust service: recommended for reports, accessible tables, editors, logs and optional terminal integration.

## Decision

Build a Tauri/Svelte desktop workbench backed by one Rust service per workspace. Move orchestration from MCP into a shared runtime used by CLI, MCP and GUI. Keep computation in the existing Rust crates. Retain versioned artifacts and protocol types as the common boundary.

Prioritize users' own official subscription-authenticated terminal agents. Separate experiment coordination from seat pilots, and subscription from API billing. No implicit billing fallback. Embedded integrations are optional and subject to the provider's supported authentication and distribution rules.

Provide detailed per-game logs and statistical bulk reports. Share board/view components across observation, replay, judge and eventual interactive play. Generalize sessions for multiple human/agent seats; friend play requires a host-authoritative privacy boundary and reconnect protocol.

## Consequences

Adds desktop packaging, lifecycle, indexing and session authorization work. GUI closure cannot own simulation lifetime. Logging requires an explicit storage/throughput budget. A toolkit spike must confirm responsiveness and accessibility; language choice alone does not establish performance.

The implementation review is [[Visual Workbench Design Research]]. Normative proposed contracts are [[Workbench Runtime Contract]], [[Workbench Screens and Interactions]], [[Workbench Logs and Reports]] and [[Workbench Play Sessions]]. [[Workbench Implementation Guide]] supplies task boundaries and acceptance cases. Specifically, original choices are recorded before historical replay; old strict v1 artifacts receive no unversioned extra fields; raw host logs are not participant views; unknown external-agent billing remains unknown.

## Acceptance and implementation evidence

Accepted 2026-11-03 when the user requested implementation of this design. The shared Rust workspace/runtime boundary and Tauri/Svelte baseline are adopted; no comparative GUI benchmark result is claimed. W00's architecture decision is complete, while its toolkit measurement gate remains required before the desktop slice. Backend protocol and registry work can proceed independently of that measurement.

Initial implementation: `kiln-protocol::workspace` exports separate workspace request/response schemas and generated TypeScript; `kiln-runtime` owns canonical workspace identity/locking and a transactional SQLite registry. `kiln workspace init --workspace PATH` initializes that foundation. Original-choice game bundles, engine execution, daemon transports, playable sessions and a desktop window remain later tasks. Internet hosting is not settled by this ADR.
