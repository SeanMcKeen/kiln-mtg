# 05 — Rust ownership, protocol extensions and recovery

Existing identifiers below refer to audited code. Anything marked **proposed** does not exist yet. Add capabilities only after the associated service implementation and privacy tests exist. Keep serialized numeric conventions and the current request envelope.

## Authority boundary

Rust owns legal choices, costs, targeting, all rules, visibility, randomness, persistence, controller authorization and results. TypeScript owns display layout, local selection, focus, scroll, ephemeral filters and the presentation of offered actions. The frontend may validate input syntax but Rust validates meaning. Never serialize `Game` or owner replay setup into a friend view.

Use three distinct adapters:

| Adapter | Input | Read calls | Mutation path |
|---|---|---|---|
| Owner live | `SessionView`, `SessionOptions` | `sessions.view`, `sessions.options` | `sessions.mutate`, existing durable receipt |
| Guest live | `FriendView`, `FriendOptions`, `GuestStatus` | native `guestCommand` view/options/logs | native choose/concede/recover commands |
| Replay | `ReplaySeekView` | existing replay seek/operation flow | None; immutable |

The common renderer receives a read-only display model and capability-limited callbacks. It never receives a raw owner command function, credentials, filesystem paths, setup seeds or private host traces. Mode-specific adapters must not downcast one mode into another. A spectator renderer has no choose callback.

## Current exact choice envelopes

Illustrative owner mutation, using existing field names. Values are placeholders, not runnable fixture IDs:

```json
{
  "session_id": "<session-id>",
  "expected_revision": "41",
  "idempotency_key": "<new-key-for-this-intent>",
  "input": {
    "action": "choose",
    "seat": 0,
    "assignment_revision": "3",
    "decision_id": "87",
    "option": "12"
  }
}
```

Send that as params to `sessions.mutate` through existing `command`. The outer protocol/request envelope is managed by the current client. A display sort cannot change option `12` to its array offset.

Guest equivalent through existing `guestCommand(generation, ...)`:

```json
{
  "action": "choose",
  "expected_revision": "41",
  "decision_id": "87",
  "option": "12"
}
```

Native guest code owns durable request identity and authenticated membership; the browser does not append a seat, invitation or owner command. Reuse `recover_move` for uncertainty. Check actual result discriminants before consuming replies.

## Proposed read-only display model

Place a frontend-only `TableViewModel` in `ui/src/workbench/playmat/model.ts`. This is an adapter output, not a new wire protocol. It contains:

- `mode`: owner_live / guest_live / replay; `viewer`: seat/spectator/owner identity.
- `contextKey`: workspace or guest generation + session/game + viewer authority epoch + revision/replay boundary.
- `status`: session state, connection state, pending recovery, active seat, priority seat, deciding/controller seats and outcome.
- Ordered `players`, `objects`, `zones`, `stack`, optional `combat`, optional `decision`.
- `features`: semantic rendering availability, e.g. attachments/current characteristics/commander resources. Separate from authorization to act.
- Missing facts represented by `null`/explicit unavailable state, never zero/false.

Objects use projected opaque identity, visible name/back state, owner/controller, visible characteristics, counters, relationships and optional authorized art metadata. References are typed object/player/stack/other supported command object. Stable key is a tuple of authorized context and occurrence reference; names are display only. Preserve keys across revisions only while the backend reference remains authorized and denotes the same occurrence. Invalidate cached semantics on every revision regardless of key stability.

Do not store raw DTOs in a global long-lived store shared by viewers. Adapter-normalized facts must retain enough provenance to prevent accidentally substituting an owner object into a guest inspector.

## Proposed projection additions

Use additive optional fields for compatible existing DTOs; use a separately versioned projection if semantics cannot be made compatible. Exact Rust type names below are proposed design names, not pre-existing declarations.

| Proposed type/field | Required content | Semantics and privacy |
|---|---|---|
| `VisibleCardPresentation` | Optional public card/art identity; face index; display name; mana cost; type line; authorized rules text | Only fields visible to viewer; hidden objects cannot carry secret image URLs/IDs |
| `VisibleCharacteristics` | Current visible types, colors, P/T, loyalty/defense when applicable, keywords/status labels | Generated from engine view; separate printed and current facts; unknown stays absent |
| `BoardObject.attached_to` | Typed visible target | Owner/replay parity with friend attachment relation; absent can mean unavailable on old protocol |
| `CombatView` | Attack records, defender target, defending player, block edges, blocked flag, current damage context | Object identity, not names; preserve blocked status independently of current blockers |
| `CommanderView` | Stable rules identity per commander, visible current object ref if any, casts from command, damage-by-recipient | Commander rules identity persists across zone changes; do not key damage by transient battlefield ref |
| `PlayerResourceView` | Typed resource kind, exact value, optional source; team identity where implemented | No arbitrary editable client counter; expose only supported public state |
| `ZonePermissionView` | Visible object/ref, allowed action summary, duration/source if known | Description is not authority; options still decide actual legality |
| `VisibleStackDetail` | Occurrence ref, type, visible source, targets, modes, X, costs if relevant | Preserve last-known visible source without exposing hidden movement |
| `PublicStatusView` | Monarchy/initiative/day-night/etc. when implemented | Typed extensible tags with text fallback; no inferred status |
| `ChoicePresentationContextV2` | Selection purpose, order direction, visible candidate refs, selected/remaining, semantic action description | Safe optional enrichment; original indexed options always available |

Proposed capabilities: `table.presentation:v1`, `table.combat:v1`, `table.commander:v1`, `table.zones:paged_v1`. These strings are **reserved proposals for this plan**, not current service claims. Verify naming conventions in `HelloResult` and capability registry before adding them. Older service without a capability must retain usable text/current-protocol mode, not crash or render invented fields. Guest feature negotiation needs an explicit guest-supported mechanism; do not assume the owner hello is available to remote clients.

Distinguish absence from emptiness. Example: old protocol omits commander-damage projection → “Commander damage unavailable”; new supported projection with no damage → known zeros for each applicable identity. Add a projection version/feature indicator so `attached_to: null` does not ambiguously mean “not attached” on a service that cannot project it.

## Numeric and identity rules

Use generated `U64`/`I64` serialization. In TypeScript keep canonical decimal strings and use `BigInt` only for comparisons/validation. Never JSON-serialize BigInt directly. Numeric editor accepts ASCII sign/digits, trims surrounding whitespace, rejects exponent/fraction notation, canonicalizes through `BigInt(...).toString()`, validates the offered range, then asks Rust for the option. Seat indices and bounded display pixel values remain ordinary numbers.

Do not interpolate opaque references into CSS selectors without escaping. Do not derive authority from presence of a card, local route or display name. A new object after blink is a new occurrence even if the art/name match. Stack entries need unique occurrence keys even if the source produces repeated identical triggers. Authorized commander rules identity is separate from occurrence identity.

## Mutation state machine

```mermaid
stateDiagram-v2
    [*] --> Concealed
    Concealed --> Loading: reveal authorized viewer
    Loading --> Ready: coherent view and options
    Ready --> Submitting: explicit choice
    Submitting --> Loading: durable acknowledgement
    Submitting --> Uncertain: transport outcome unknown
    Uncertain --> Recovering: recover original request
    Recovering --> Loading: committed or definitively rejected
    Recovering --> Uncertain: still unknown
    Ready --> Loading: stale decision or new revision
    Ready --> Concealed: viewer changes
    Loading --> Concealed: viewer changes
    Ready --> ReadOnly: disconnected or ended
    ReadOnly --> Loading: reconnect and reauthorize
```

Only Ready with matching authority, revision, decision and loaded option can mutate. A stale click cannot transition directly from Loading to Submitting. Enter key repeat/double-click cannot create a second request. Keep an in-flight mutex in the adapter, not only a disabled CSS button. Do not queue choices while disconnected.

Owner recovery: persist the original mutation envelope before send using the existing receipt mechanism. If durable client receipt persistence fails, fail closed before issuing a new gameplay mutation unless an existing native durable receipt guarantees recovery; show “Could not save action recovery information.” Do not silently swallow storage failure. If the runtime accepted but reply was lost, resend/recover the same envelope/key according to existing semantics. Never create a new key to “retry.”

Guest recovery: the native client persists pending moves. Respect `pending_move`, staged profile state, generation and recovery command. No browser localStorage credential or move-journal replacement.

An authorization change conceals UI immediately and increments local authority epoch. An in-flight original receipt remains owned by the adapter/native recovery mechanism until resolved; clearing visible options must not delete an unresolved receipt. Reconnect always obtains a fresh authorized view before enabling controls.

## Read request race rules

Every read captures `(generation, session, viewerEpoch, revision, decisionId, queryEpoch)`. Only apply a reply if all relevant values still match. Increment query epoch before starting a new filter request; debounce search 200 ms. Cancel obsolete network reads where supported, but still guard results because cancellation can race completion.

No mixed revisions: if page 1 belongs to revision 41 and page 2 arrives at 42, discard/refresh rather than merging. Options carry original indices and scan offsets. `next_offset` is opaque continuation state; do not calculate next page as `offset + returnedRows.length`. Cache key includes all filters and numeric query. Limit cache to current authorized context.

## Large boards and paging

Current runtime limits snapshots to 4096 objects. First delivery must show its resource-limit error honestly. Future paging is a required prerequisite to a broader scale claim:

1. Rust issues an authorized snapshot token bound to session/revision/viewer/visibility policy and expiration.
2. Zone pages use opaque cursors and the same token, preserving intrinsic order. Counts use exact strings.
3. If the snapshot expires or game revision invalidates it, service returns a distinct restart condition; frontend clears partial pages and reloads.
4. Hidden-zone counts do not expose identities, identifiers, fetch timings or per-card metadata. Snapshot tokens cannot be reused across viewers.
5. Combat/stack/decision context stays coherent with displayed snapshot. A selection from an old page never becomes a current action without revalidation.

Do not implement paging solely by slicing the full owner game in JavaScript.

## Card data and art

Use the repository's installed card-data identities and existing licensing policy. The backend should resolve authorized stable printing/face identities; the renderer must not search a third-party API by hidden card name. Treat artwork as optional: cached image failure gives a text card, not a blocked action. Fetch lazily through an approved allowlist/cache path; never accept arbitrary image URLs from untrusted game text or markup. Preserve normal TLS validation and restrictive native CSP.

No reference-site assets, fonts, styles or logos ship with Kiln. Never bundle scraped card images into tests. Test art can be original placeholder SVG/data fixtures; visual acceptance with real card art uses locally authorized fetched data and records provenance.

## Privacy acceptance invariants

- Unknown hand/library identities absent from wire, DOM, accessibility tree, logs, image requests, error objects and browser storage.
- Friend logs enforce audience at event time; gaining control later does not automatically reveal past private events.
- All temporary private caches purge on concealment, viewer/seat change, membership revocation and context switch.
- Spectators cannot request another seat's options through crafted callbacks/bridge commands.
- Owner analysis controls never reach the friend transport.
- Old assignment, decision, revision and session identities cannot choose on a new context.
- Public errors never dump seeds, deck order, native credentials or private request contents.

Implement these as Rust negative authorization tests plus browser-side absence checks. Hiding a DOM element is not a security test.
