# 09 — Instructions to give the implementing model

This document is an execution prompt for later work. The research request that produced it authorized documents only; it does not itself authorize implementation.

## Copyable starting prompt

> Implement the next authorized work package from `docs/11 Research/Manafold Playmat 2026-12-08/07-work-packages.md` for Kiln Table. Read that directory's README, repository audit, relevant visual/gameplay/protocol instructions, and acceptance cases before editing. Follow applicable repository instructions. Use existing Svelte 5/TypeScript/Tauri and Rust runtime/protocol; preserve package pins and unrelated changes.
>
> Start by reporting the package ID and checking the actual code against the audit. Work only on that package and prerequisites explicitly within scope. Do not skip a Rust dependency by faking data or implementing rules in JavaScript. Do not create all future components as stubs. Complete a small vertical slice with real data and relevant failure tests.
>
> Keep original legal option indices, exact decimal IDs, viewer authorization, revision checks, idempotent recovery, hot-seat concealment, guest native credential storage and replay immutability. Every new graphical action must correspond to a current Rust-offered option. Keep the generic legal chooser available. UI selection/inspection/layout changes never mutate the game.
>
> Treat proposed types/capabilities/files in the dossier as future design, not existing API. Current owner choices use `sessions.mutate`; guests use the native guest bridge. Do not invent endpoints or hand-edit generated TypeScript. Add optional metadata with explicit capability/absence semantics; regenerate from Rust and check compatibility.
>
> Use original Kiln Table tokens and layout. Do not copy Manafold source, assets, logo, fonts or exact composition. The retained reference image is research evidence only. Implement DOM/CSS with upright cards, a persistent decision dock, readable stack and text alternatives. Card artwork is optional to gameplay.
>
> Run the relevant acceptance cases and required checks. Record failures and blocked native/visual checks honestly. A mocked screenshot does not prove engine behavior; a DOM pass does not prove native accessibility. Finish with the per-package handoff template and the next dependency. Do not claim full Magic support while the coverage ledger has unresolved engine/projection/UI cases.

## Before editing checklist

1. Read applicable `AGENTS.md`; inspect git status. Preserve existing dirty work.
2. Identify exact package, release boundary, files and acceptance IDs.
3. Inspect current Rust enums, generated DTOs and transport methods involved.
4. Identify current owner/guest/replay authority and recovery owner.
5. Record missing data and whether it requires engine or projection work.
6. Reuse existing fixtures/tests; define only necessary new behavioral cases.
7. Make a small reviewable change; avoid unrelated refactors/upgrades.

## Decisions already made; do not reopen casually

| Question | Decision |
|---|---|
| Rewrite in React or new web framework? | No; existing Svelte 5 frontend |
| New rules implementation in frontend? | No; Rust authoritative |
| Native Rust drawing versus DOM? | DOM/CSS in existing Tauri host |
| Mandatory 3D/WebGL? | No |
| Drag as only interaction? | No; labeled click/tap/keyboard path mandatory |
| Freeform tap/draw/life edits? | No in rules-enforced live match |
| Implicit auto-pass/phase jump? | No; backend capability first |
| Use image/card name as identity? | No; opaque projected occurrence refs |
| Use owner snapshot for guests after redaction? | No; independent Rust guest projection |
| Automatically retry a move with a new ID? | No; recover original durable intent |
| Hide unsupported information as zero? | No; explicit unavailable state |
| Remove generic legal options once visuals look good? | No; permanent fallback |
| Claim all card/mechanic support after UI tests? | No; engine coverage ledger required |

## Suggested small-model task prompts

### First task

> Do P00 only. Produce a baseline/coverage ledger in the implementation work area with current code references and check results. Do not change product behavior. Reconcile any stale dossier assumptions with actual types. Identify the exact next P01 files and fixtures.

### Adapter task

> Do P01. Implement pure owner/friend/replay display mappings using existing fields only. Add focused tests for hidden data, duplicate identities, null versus zero, stack order and immutable inputs. Do not build the visual table yet. Never accept an owner DTO in the guest mapping.

### Visual task

> Do P02 using P01 models. Render the real current view in the original layout from 03, starting with text cards. Add empty/dense/concealed fixtures and responsive captures. No new gameplay mutations. Preserve old view until parity is reviewed.

### Decision task

> Do P03 for the existing owner session path. Keep exact original options, coherent query context and durable recovery. Prove double-click, stale-query, lost-acknowledgement and empty-page continuation cases. Do not add unimplemented yield/cancel/undo actions.

### Projection task

> Do one P04/P05 sub-slice: [name the missing fact]. Inspect engine support first. Add typed optional Rust projection and capability semantics, independent owner/friend projection, privacy tests and generated schemas. Render only after correct data is available. If the engine cannot provide it, document that dependency instead of inventing it.

### Review task

> Review the current package against its exit criteria, 04's relevant decision contracts and 08's acceptance IDs. Inspect actual diff and evidence. Look especially for hidden-data leakage, stale action submission, precision loss, guessed rules, missing keyboard paths and falsely claimed tests. Report blocking issues with file/line references and concrete corrections.

## Failure recovery instructions for the implementer

If a command fails, inspect the failure before changing code. If sandbox/network permissions block required tooling, use the environment's normal approval mechanism. If native browser launch is unavailable, finish nonvisual work and record the visual gate as blocked; never manufacture screenshots or mark native tests passed. If a schema extension is incompatible, resolve version/capability negotiation before enabling it. If a gameplay family lacks engine support, split out that backend task and preserve honest unsupported status.

When context is low, save the handoff template from 07 with exact files, completed tests, failures and next step. Do not summarize unfinished work as complete. Resume from the recorded package state rather than repeating the full audit or overwriting other work.
