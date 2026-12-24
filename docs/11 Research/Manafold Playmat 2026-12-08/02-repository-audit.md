# 02 — Repository audit and integration map

Audited 2026-12-08 against the working tree, including existing uncommitted work. These are source findings, not results from running the application or its test suite. Paths are relative to repository root.

## Keep this architecture

```mermaid
flowchart LR
    S[Svelte table and decision controls] --> A[Mode-specific typed adapter]
    A --> O[Owner native workspace bridge]
    A --> G[Native guest bridge]
    O --> R[Rust runtime session actor]
    G --> F[Authenticated friend service]
    F --> R
    R --> E[Kiln rules engine]
    R --> J[Durable session journal]
    E --> P[Authorized projection and legal options]
    P --> A
```

`ui/README.md` identifies Svelte as the real workbench, Tauri as native host, and Rust as the game/service/storage owner. `ui/package.json` pins Svelte 5.57.3, TypeScript 5.9.3, Vite 8.3.5 and existing tooling. These are observed repository pins; do not update them just because a newer version exists.

## Files the implementer must read

| Path | Current responsibility | Planned relationship |
|---|---|---|
| `ui/src/workbench/components/Play.svelte` | Owner session lifecycle, hot-seat concealment, legal pages, saved mutation recovery, automation | Retain orchestration, extract table-facing state into an owner adapter |
| `ui/src/workbench/components/GuestPlay.svelte` | Guest connection, native profiles, lobby, projected board, options, logs, recovery | Retain native lifecycle; feed friend projection directly to guest adapter |
| `ui/src/workbench/components/GameView.svelte` | Original-choice replay and logs | Replace board presentation after live view is verified; retain immutable replay controls |
| `ui/src/workbench/components/BoardCard.svelte` | Textual owner object card | Keep during migration; replace only after information parity |
| `ui/src/workbench/components/GuestCard.svelte` | Guest-visible card | Preserve privacy-specific data input |
| `ui/src/workbench/components/BoardZones.svelte` | Stack, graveyards, exile, command | Basis for zones/stack parity; do not propagate its owner type to guests |
| `ui/src/workbench/components/ChoiceOptions.svelte` | Original indexed legal options and structured detail | Keep as universal fallback and evolve accessible display |
| `ui/src/workbench/choice-presentation.ts` | Group labels, reference keys, mana labels | Reuse; never turn label helpers into rules logic |
| `ui/src/workbench/api.ts` | Typed owner calls and native guest calls | Keep as transport boundary; adapters call these functions |
| `ui/src/lib/protocol/workspace.ts` | Generated TypeScript DTOs | Regenerate from Rust; never hand-edit |
| `crates/kiln-protocol/src/workspace/sessions.rs` | Owner session/view/options/mutations | Extend compatible presentation fields here |
| `crates/kiln-protocol/src/workspace/friends.rs` | Seat/public DTOs and friend controls | Independently extend safe projections |
| `crates/kiln-protocol/src/workspace/guest.rs` | Native guest commands/status | Credentials remain native; no new browser token store |
| `crates/kiln-protocol/src/workspace/replays.rs` | Owner board/replay DTOs | Replay projection parity; owner-only |
| `crates/kiln-protocol/src/workspace/export.rs` | Schema/TypeScript generation | Update exports for new reachable types |
| `crates/kiln-runtime/src/sessions.rs` | Session actor, choice/trace/view lifecycle | Preserve serialization, validation and journaling |
| `crates/kiln-runtime/src/sessions/presentation.rs` | Structured decision display | Add semantic metadata without changing original option indices |
| `crates/kiln-runtime/src/sessions/friends/projection.rs` | Independent authenticated projection and opaque refs | Extend here, never by filtering `SessionView` in browser |
| `crates/kiln-runtime/src/sessions/friends/logs/` | Audience-aware event history | Preserve event-time visibility |
| `crates/kiln-runtime/src/replays.rs` | Original snapshot reconstruction | Add authorized display fields from actual engine facts |
| `crates/kiln-service/src/friend_transport.rs` | Remote friend transport | Do not expose owner methods remotely |
| `crates/kiln-friends/src/guest/runner.rs` | Native guest lifecycle | Preserve heartbeat and pending-move recovery |
| `crates/kiln-engine/src/decision.rs` | Complete current decision enum | Source for exhaustive UI coverage inventory |
| `crates/kiln-engine/src/view.rs` | Visible engine objects and viewer queries | Authority for facts that projection may expose |
| `crates/kiln-engine/src/state.rs` | Steps, players, combat, stack | Inspect before claiming a mechanic exists |
| `tools/workbench-smoke/` | Existing DOM, native bridge and browser tests | Extend meaningful coverage; do not replace with screenshot-only checks |

## Implemented contract facts

- `PlayDecision` includes decision kind, exact ID/count, deciding and controlling seats, optional numeric range and context.
- `LegalOption` has an exact original `index`, label, and optional structured presentation. Groups include cast, activate, costs, targets, combat, trigger ordering, replacement effects and loop shortcuts.
- `SessionOptionsParams` includes seat assignment revision, session revision, decision ID, offset, filters and optional exact number. `SessionMutateParams` contains expected revision, idempotency key and tagged `SessionAction`.
- Owner mutation method is **`sessions.mutate`**, with `input.action = choose`, not an invented `sessions.choose` endpoint. Existing older design documents include conceptual endpoint names; inspect code before calling anything.
- Guest UI calls `guestCommand(generation, command)` through the native bridge. A `choose` command contains expected revision, decision ID and option; native transport handles its durable request identity. Never invent an owner-style guest seat override.
- Owner `SessionView` and `ReplaySeekView` use `BoardObject`. Guest `FriendView` uses `FriendObject`; guest objects already have `attached_to`, and guest stack targets are typed. Owner `BoardObject` lacks attachment metadata.
- `FriendView` exposes hidden-exile count and an authorized decision. `FriendPlayer` can expose a known library top. These are not permissions to fetch the rest of a library.
- Guest object handles are host-generated opaque references. Names and array positions are not identity.
- IDs/revisions/counts using `U64`, and life/ranges using `I64`, serialize as canonical decimal strings. Do not convert them through JavaScript `Number`.
- Existing runtime snapshot projection has a **4096-object bound** and returns a resource-limit error. A frontend capable of virtualizing 10,000 objects does not remove that bound.

## Gap ledger

Classification: **P** = projection/UI gap over existing facts; **A** = audit required before promising; **E** = engine/format extension likely required. Implementer must confirm at the pinned code revision.

| Needed for target | Current evidence | Class | Required next step |
|---|---|---|---|
| Art identity, face and current characteristics | Board DTOs carry name but no stable artwork identity/current text model | P/A | Add visible card metadata; text-only fallback remains complete |
| Attachments in every mode | Friend object has relationship; owner board lacks it | P | Add owner/replay relationship projection and safe common display mapping |
| Commander damage and cast count | Engine view has commander-damage query; current board players omit matrix | P/A | Project per-commander identity and recipient totals; audit cast-count API |
| Attacking planeswalker identity | Engine decision/combat stores planeswalker; board `attacking` is seat-only | P | Add typed combat target; never draw misleading player-only arrow |
| Multiple blocks/blocked status | Current card carries one optional blocking reference | P/A | Expose combat graph rather than infer from cards |
| Complete ability/current characteristic inspector | Existing card inspector is name-based card text/support | P/A | Separate printed Oracle data from current visible object characteristics |
| Face-down presentation | Guest hides unauthorized identities; DTO requires a name string | A | Define public back/visible characteristics and opaque occurrence identity without private metadata |
| Exile permissions and linked cards | Current exile array is coarse | P/A | Project visible permissions/source relationships if engine provides them |
| Team/2HG/resource-sharing layout | Scope includes teams; current summaries are individual seats | E/A | Explicit team DTO and validated engine support before exposing format |
| Energy, experience, monarch, initiative, dungeon, day/night | Not present in audited board DTOs | A/E | Audit engine and project when supported; never fabricate counters |
| Battles and newer mechanics | Not established by audited current decision/target shapes | A/E | Track rules, engine, projection and UI separately |
| Stable pagination for huge zones | Current bounded snapshots | E/P | Rust snapshot-bound paging before claiming arbitrarily large boards |
| Yield/phase stops and transactional cancel | Current mutation enum has no such actions | E | New engine/runtime capability first; UI-only version forbidden |
| Multiplayer undo | Current mutation enum has no undo | E | Separate consent/replay policy; not a frontend button |

## What “properly coded” requires here

The new board is a presentation replacement, not a new engine, transport or database. Preserve the original view until parity is demonstrated. Share card/layout rendering via safe display models; do not merge authority into a permissive universal client. Reuse receipt recovery and native credential storage. Keep analysis information clearly labeled and unavailable to friend adapters. Add fields in Rust, generate types, implement projection tests, then render them.

Older documentation may be stale: for example early play-session notes say a guest GUI is incomplete, while the working tree now contains `GuestPlay.svelte` and native profile handling. Source existence is not release verification. This dossier asserts neither cross-device readiness nor universal card support.
