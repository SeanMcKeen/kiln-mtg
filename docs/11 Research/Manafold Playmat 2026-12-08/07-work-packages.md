# 07 — Dependency-ordered implementation work packages

These tasks are instructions for a future implementation. None was executed for this documentation request. Work sequentially by dependency; do not attempt a whole-board rewrite in one model turn. Each package should produce a small reviewable diff and evidence.

## Release boundaries

- **R1 — Current-engine table:** all 29 audited decision kinds reachable, existing authority/recovery preserved, complete basic zones and honest missing-projection labels. No claim of full paper Magic.
- **R2 — Rich projected table:** new commander/combat/attachment/current-characteristic fields implemented and verified, art optional, all modes covered.
- **R3 — Broader gameplay:** additional mechanics/teams/paging/yields/undo each independently pass engine, privacy, protocol, UI and acceptance gates. R3 is not a cosmetic follow-up.

A reduced-scope R1 can be useful, but must be called “current-engine table.” The user's full target is not complete while mandatory information or rules coverage remains unimplemented. Maintain a release coverage ledger rather than silently declaring success.

## P00 — Baseline and inventory

Dependencies: none. Read README and documents 02, 04, 05, 08. Inspect applicable AGENTS instructions and current git state. Record commit, dirty files, package pins, engine/data identity and platform. Re-read actual decision enum and protocol methods; update discrepancies in the ledger.

Run only established baseline checks that are available. Record failures as pre-existing with evidence; do not repair unrelated work. Inspect existing test fixtures and current lifecycle tests before writing replacements.

Deliverables: task ledger with P00–P14 statuses; actual decision inventory; current capabilities; baseline check record. Exit: no guessed endpoint, no unknown owner/guest boundary, existing modifications preserved.

## P01 — Authorized display adapters

Dependencies: P00. Files: proposed model/normalizers; focused tests.

Build pure mappings from owner, friend and replay DTOs to safe read-only models. Start from existing fields. Explicitly represent absent new metadata. Preserve stack and intrinsic zone order; use opaque identity. Reuse existing fixtures where possible.

Exit: same source DTO maps deterministically; no mutation of input; guest adapter cannot accept owner DTO; replay has no mutator; hidden identities absent; duplicate names/stack sources remain distinct. No visual replacement yet.

## P02 — Read-only table skeleton

Dependencies: P01. Files: TableShell/header/phase/player/cards/hand/zones/stack/table.css, owner integration.

Render real owner snapshots using text cards first. Implement 1440/960/640/390/320 layouts and compact height. Match all existing visible fields before adding artwork. Preserve old presentation behind a local development flag until verified; default switch happens in P12.

Exit: states empty/normal/dense/concealed/ended render; no gameplay mutation on mount, resize, inspection or layout change; stack top correct; information parity checklist passes. Screenshot approval is against 03, not against copied Manafold geometry.

## P03 — Shared decision controller and generic fallback

Dependencies: P01/P02. Files: owner-controller, option-query, DecisionDock, reused ChoiceOptions integration.

Extract existing owner lifecycle carefully. Add coherent context guards, query epochs, mutation mutex and durable recovery failure handling. Preserve automation/handoff/creation behavior. All 29 kinds can render their original legal choices before specialized controls.

Exit: exactly one mutation on double click; sorted/filtered options preserve indices; empty scanned page continues; large numeric query delegated to Rust; stale replies ignored; no extra policy calls or action on reveal. Dropped acknowledgement recovers same request.

## P04 — Rust presentation gap audit and schema

Dependencies: P00. Can be researched before P03 but do not change projections without tests.

For every gap in 02 classify engine-present/projection-missing versus engine-missing. Design the smallest additive types from 05. Add capability/version semantics. Update Rust protocol types and export generator; regenerate schemas/TypeScript. Do not fabricate fixture values for unimplemented semantics.

Exit: generated artifacts reproducible; old DTOs decode where compatibility is promised; incompatible shapes explicitly versioned; unknown/unavailable distinguishable from empty; tests show no hidden metadata in new fields.

## P05 — Runtime projection parity

Dependencies: P04. Files: owner/replay projection, independent friend projection, presentation metadata.

Implement visible characteristics, attachment relations, stack detail, combat graph and commander resources in separate sub-diffs. Derive each from engine views. For missing engine facts, create an engine task and keep capability off. Do not query raw game internals from the browser.

Exit: owner/friend/spectator/replay fixtures prove authorized parity and negative privacy. Planeswalker attacks, multiple identical triggers, changed control, attachment targeting and commander identity across zones have correct projections. Old client behavior remains compatible.

## P06 — Card inspector and artwork

Dependencies: P02; rich fields require P05.

Separate printed card details from current object characteristics. Add authorized stable face/art identity and optional cached image loading under existing policy. Preserve text fallback and source provenance. Add state treatments, attachment tabs and resource expansion.

Exit: blocked images never block gameplay; hidden object produces no art request or secret alt text; dual-face inspection cannot alter game; current P/T/damage/counters do not conflate; duplicate names inspect correct occurrence.

## P07 — Specialized choices: setup, cards, targets and values

Dependencies: P03; optional rich references P05.

Implement D01/D02, D04, D10–D22, D26 using shared options. Add every CardPurpose fixture. Handle temporary information purge, order direction, explicit optional semantics and exact integers. Generic list stays one click away.

Exit: each specialized selection emits same original index as generic choice; no stale options after accepted step; mandatory prompts cannot be skipped; search/library identities don't outlive permission.

## P08 — Specialized choices: costs, mana, triggers and loops

Dependencies: P03/P07; rich metadata P05.

Implement D05/D06/D23–D25/D27–D29. Show complete payment options, remaining cost, symbol alternatives, trigger placement direction, replacement refresh and loop proposals. Respect `details_omitted`.

Exit: hybrid/Phyrexian/colorless/generic examples correct; alternative cost distinct; no client auto-tap or inferred loop; a dropped response mid-payment recovers and resumes the actual next decision.

## P09 — Combat interaction and overlay

Dependencies: P05/P07. Implement D07–D09/D19 with combat graph and textual equivalent. Current engine sequence remains one acknowledged choice at a time. Add optional SVG only after text graph works.

Exit: multiplayer split attacks, planeswalker target, multiple blockers, blocked-but-blocker-gone, first-strike boundaries and point-by-point damage tests pass. Keyboard/touch require no dragging. No stale allocations on revision change. Unsupported battle/complex mechanics remain ledger blockers.

## P10 — Friend and spectator integration

Dependencies: P03/P05/P07–P09. Integrate table with existing GuestPlay without replacing native profiles/credentials/heartbeats. Preserve disconnected/revoked/pending/staged states and event-time log filtering. Lobby remains existing flow.

Exit: seat cannot view/act as another; spectator has no actions; pending native move recovers; generation change purges private state; disconnected human is not replaced or conceded. Native credential behavior tested separately from DOM rendering.

## P11 — Replay and owner analysis

Dependencies: P02/P05/P06/P09. Use same presentation with read-only replay adapter. Preserve saved-choice seek, identity validation, step navigation and source artifact immutability. Add persistent mode label.

Exit: no session mutate calls from replay; seeking doesn't change original journal; stale card selection cleared; owner-only information never enters friend model. No imitation shared undo.

## P12 — Accessibility, responsive and performance acceptance

Dependencies: P06–P11. Complete keyboard/screen-reader checks, touch/safe-area/zoom, state fixtures and native measurements in 08. Fix issues within table scope. Make new table default only after R1/R2 applicable gates pass. Keep generic choice fallback permanently, even if old visual board is removed.

Exit: documented supported device/viewports, no unexpected horizontal overflow, no inaccessible choice, no private focus announcement, budget evidence recorded. Browser launch failures mean visual/native gate remains incomplete, not passed.

## P13 — Broader backend capabilities

Dependencies: appropriate engine work plus P12. Separate tasks for paging beyond bounds, team formats, missing mechanics, bounded yields/stops and shared undo. Do not bundle all into a frontend PR.

For each: pin rules/version → implement deterministic engine behavior → add replay tests → safe projection → negotiate capability → frontend → positive/negative/failure acceptance. No feature flag can claim support before all seven steps pass. Full-gameplay coverage requires the long-tail ledger in 04 to be resolved or explicitly excluded by accepted scope.

## P14 — Release handoff

Dependencies: applicable release boundary. Run targeted checks plus required workspace/build/protocol checks; inspect complete diff. Document supported/unsupported mechanics, platform limitations, schema changes, migration behavior and evidence paths. Remove temporary development flag only after parity. No automatic deployment or publication is part of these documents.

Exit: reviewer can run each scenario, reproduce screenshots, inspect generated schemas, and distinguish passing tests from unverified claims. Remaining blockers have a named dependency and next task; no “all MTG works” statement without proof.

## Per-package completion template

```text
Package / release boundary:
Baseline commit and relevant existing changes:
Files changed:
Behavior before -> after:
Exact protocol methods/capabilities used:
Scenarios covered (Dxx / Axx):
Commands run and results:
Visual/native evidence paths:
Privacy/recovery checks:
Remaining blockers and next package:
```

A smaller model should receive one package plus the specific reference sections it needs. Require this handoff before the next package. If code diverges from the audit, update the ledger first rather than copying stale instructions mechanically.
