---
type: design
status: proposed
tags: [gui, play, multiplayer, hidden-information]
updated: 2026-11-09
---

# Workbench Play Sessions

## Secure LAN transport and host panel — 2026-11-09

The native TLS 1.3/WebSocket listener/client and Play host panel are implemented.
Read [[Secure LAN Transport]] for exact methods, limits, pin approval, temporary
host identity, queue cancellation and the next OS-store/native Join slice. This
supersedes earlier statements that no listener exists. Guest GUI, durable OS
credential storage, stable host identity and real cross-device acceptance remain
incomplete. The local owner MCP protocol is never accepted on the LAN socket.

## Session model

Observation, replay and playable games share `GameView`. Only a live session with an authorized controller can mutate the engine. `GameView` is a transport DTO projected from the engine, not serialized `Game` or `Replay.setup`. Existing `LiveGame` controls one external seat and must be generalized; do not fork a second rules implementation for humans.

Session metadata: `session_id`, `kind: analysis|goldfish|match|judge`, engine/build/pool identities, format/player/team configuration, `revision`, `state`, current choice offset, parent replay/branch identity, seat controller assignments, and visibility policy. State is `lobby|running|waiting_for_controller|paused|complete|interrupted|failed`. `running` can be waiting for a connected human's choice; `waiting_for_controller` means the controlling connection is unavailable or explicitly unable to continue.

Each seat controller is `human|external_agent|rust_policy|api_policy`, with an opaque controller ID and assignment revision. `rust_policy` references an immutable existing policy recipe; API credentials remain a service secret. Observers are independent connections. One session actor serializes mutations; rendering and reconnect never consume its pending decision.

## Commands

All mutations use the runtime's durable idempotency envelope. Session commands require an authenticated principal established by the connection, not a caller-supplied seat string.

| Method | Required fields | Rules |
|---|---|---|
| `sessions.create` | session setup, execution/visibility profile | Validate capabilities and inputs; create lobby |
| `sessions.join` | session ID, invitation capability | Assign intended role/seat; return viewer handle and reconnect capability |
| `sessions.ready` | session ID, seat, assignment revision | Mark deck/controller ready |
| `sessions.start` | session ID, expected revision | Host starts after all required seats are ready |
| `sessions.view` | session ID, viewer handle | Filtered snapshot + revision + own legal decision if any |
| `sessions.options` | decision ID, revision, cursor, filter | Paginated legal option labels and original indices; only authorized decider |
| `sessions.choose` | session ID, seat, assignment revision, decision ID, expected revision, option index | Check identity/ownership/revision, then call engine `apply` exactly once |
| `sessions.handoff` | seat, expected assignment revision, new controller | Explicit owner-authorized transfer; invalidate old controller |
| `sessions.pause/resume` | session ID, revision | Local analysis owner; friend match policy below |
| `sessions.concede` | session ID, own seat, revision | Explicit confirmation; durable concession entry; available independently of current priority |
| `sessions.branch` | replay/session ID, boundary, setup-compatible profile | New analysis session; original unchanged |
| `sessions.reconnect` | reconnect capability, last acknowledged cursor | Fresh authorized snapshot and current assignment; no duplicate choice |

`sessions.choose` success returns new session revision and the next projected view. Unknown choice result after a lost connection is resolved with the same idempotency key. A different key for an already consumed decision gets `STALE_DECISION`. Reconnection restores ownership only if the assignment revision still matches; an old tab cannot reclaim a handed-off seat.

## Choice recording and crash recovery

Journal tables: `sessions(id, revision, state, setup_hash, visibility_json)`, `seat_assignments(session_id, seat, controller_id, revision)`, `session_inputs(session_id, offset, request_key, input_json, status, expected_decision, resulting_state_hash)`, and `session_responses(request_key, response_json)`. Only the service writes them. Journal includes every input: human/policy choices, concessions and explicit automation/handoff changes.

For a legal choice, validate ownership and decision without mutating, commit a `prepared` input with expected pre-state hash, apply to the in-memory game, then commit resulting hash/revision and stored response before acknowledging success. Actor processes no later input until this finishes. If applying fails unexpectedly, mark the prepared input rejected and return an error; do not advance revision as though successful. On restart, reconstruct setup + completed inputs; a prepared input is reapplied to the validated pre-state without invoking the policy. Verify its result and finish its response. Any divergence fails closed with diagnostics.

Automated decisions must record their result before allowing subsequent game progress. A provider request interrupted before a usable answer was recorded becomes `waiting_for_controller`/requires review; do not blindly repeat it. Saved sessions resume exact engine choices, not a model conversation. Durable session setup and trace are private host artifacts and are covered by backup/recovery policy.

## View DTO

`GameView` fields: session/game key, revision, viewer role/seat, turn number, active player, step, priority holder if applicable, deciding player and controlling player (they can differ), public player summaries, visible zones, stack entries, combat relationships, own pending decision, automation status and game outcome. Do not infer priority holder from active player. Start from `ViewSnapshot` and `Game::decider`; add missing public fields explicitly. Query expensive zones through pages at the same revision.

Visible objects retain full generation-aware `ObjectId` mapped to opaque view strings. Hidden zones return count and only authorized known cards/positions. Do not send hidden IDs, pool indexes, seeds or library permutations. Stack entries need their own occurrence IDs: a source object can produce multiple identical abilities, so source ID/name alone is not a unique key. Format stack top first in the UI, with an explicit next-to-resolve label; existing snapshot stores bottom first.

An own decision contains engine decision ID, decision kind, source/context/rule references, option count and a paginated set of `{index,label,visible_refs}`. Preserve original indices after searching/sorting. Large `ChooseNumber` uses a bounded numeric editor mapped by Rust to the legal option, without materializing millions of labels. Parsing and mapping of signed/large numeric values stays in Rust; the renderer transports decimal strings.

## Complete decision rendering

Use the actual `crates/kiln-engine/src/decision.rs` variants. The generic accessible option list is always available, including for future variants. Specialized affordances select the same indexed option and show the label before submission. Never infer game actions from card names.

| Engine decision(s) | UI |
|---|---|
| `Mulligan` | Keep / Mulligan, hand size and mulligan count |
| `BottomCard`, `Discard` | Select one offered card, display remaining count; repeat as engine asks |
| `Priority` | Pass plus grouped Play land/Cast/Activate offered actions; card click opens actions, never assumes cast |
| `ChooseTarget`, `ChangeTarget` | Highlight only offered targets; click or list choice; explicit none/keep-current where offered |
| `PayMana` | Summarized offered plans with sources/spend, plus manual option |
| `ManaStep` | One offered activation/spend at a time; remaining cost from authoritative context |
| `ChooseCost`, `ChooseSymbolPay` | Named alternative-cost/symbol choices with costs shown |
| `DeclareAttacker`, `DeclareBlocker`, `ChooseAttacked` | One creature's offered targets/block assignments, arrows as preview; explicit does-not-attack/block option |
| `AssignDamage` | Select offered recipient for next point; remaining amount visible; no unvalidated bulk allocation |
| `LegendRule` | Choose permanent to keep, distinct object identities |
| `CommanderZone` | Destination/leave-here labels from engine |
| `Optional` | Exact contextual yes/no labels; do not submit all optional effects together |
| `ChooseCard` | Filtered offered objects and purpose; stop option only if offered; ordering takes one next card at a time |
| `ChooseMana`, `ChooseColor`, `ChoosePlayer`, `Vote` | Labelled offered options with accessible text equivalents for symbols/colors |
| `ChooseName` | Server-paged search retaining original option indices, including absent-name option if offered |
| `ChooseNumber` | Integer input restricted to engine range; server maps to original index |
| `ChooseMode` | One offered mode at a time, done only when offered |
| `OrderTriggers` | Pick next trigger to put on stack; show placement/resolution direction |
| `ChooseReplacement` | Choose next applicable effect, with context |
| `ProposeShortcut`, `RespondShortcut` | Engine-offered iteration/stop choices; never permit an arbitrary unsupported loop count |

Incomplete casting is a sequence of committed choices. Escape closes an inspector; it is not a rules rewind. Local judge branching is a separate session action. Do not implement “cancel casting” unless the engine offers a legal rewind/cancel operation. Grouped tokens/cards expand for targeting; grouping must not erase individual legal choices.

Auto-pass is an explicit per-seat policy setting, disabled by default for humans. Show its scope (until next decision/step/turn), offered actions it can answer, and a persistent Stop automation control. Stop takes effect before the next automatic choice; the UI shows how many choices already committed. Never silently answer a choice merely because it has one option unless the seat has opted into that automation.

## Privacy and trust boundaries

| Role | Live view | Historical/export access |
|---|---|---|
| Local analysis owner | Explicit selected player or omniscient analysis | Full host evidence, clearly marked |
| Match participant | Public data + seat-authorized hidden information/choices | Projected seat history only |
| Public spectator | Public data, no private choice options | Public projected history |
| External seat agent | Same seat projection as participant | Scoped tools only; no other-seat/raw artifacts |

A local owner with filesystem access can inspect private host files. A general coding agent running under that account may also read them; MCP redaction alone is not a security sandbox or a guarantee of fair AI evaluation. Fair external-agent experiments require a restricted workspace/process with only seat-scoped tools and no access to host artifacts, other-seat transcripts or agent sessions. Keep one independent model conversation per opposing seat. If that isolation is not provided, label the run **Unrestricted analysis agent** and exclude it from fairness claims.

Remote friends receive only projected DTOs over an authenticated connection. The host remains trusted and can inspect the engine; this is a private-host model, not anti-cheat against a malicious host. Do not expose the local workspace-management protocol on the network. Full replay setups/seeds remain private during matches. Postgame reveal requires the session's agreed visibility policy; it is not automatic just because a game ended.

Project log fields at the time represented by the event/boundary. Later knowledge must not retroactively identify previously unknown hand cards in a “what the player knew then” replay. An omniscient retrospective view is explicitly distinct. Versioned cached projections are keyed by viewer/scope/revision; never reuse them across roles.

## Friend-play defaults and unresolved deployment gate

Define application behavior now: private invitations, host-authoritative engine, all seats ready before start, no ranked clocks, no automatic concession on disconnect, no automatic AI takeover, no live-match undo, and explicit own-seat concession. A disconnected required controller pauses at its next choice indefinitely until reconnect, agreed handoff or host ends the session. Host End session records abandoned/incomplete rather than inventing a winner. Local judge and goldfish can branch freely; friend matches cannot use analysis mutation commands.

Invitation tokens are random high-entropy, single-use and role/seat-bound, expiring after 15 minutes. Store token hashes; never put tokens in logs. Successful join issues a revocable reconnect token stored in the client OS credential store. Reject full/version-incompatible lobbies without changing seat assignment. A host can revoke invitations/reconnect tokens; handoff increments assignment revision.

Transport contract for later work: authenticated TLS WebSocket, sequence/revision framing and bounded payloads, heartbeat/reconnect, same seat authorization checks on every request, only `sessions.*` plus projected logs. LAN/direct host and internet relay share this application protocol. Before implementing internet delivery, resolve Q55: operated relay provider, TLS identity/pairing, deployment ownership, relay visibility of payloads and cost. Do not ask a simpler model to invent NAT traversal or a cryptographic protocol. An unresolved relay blocks internet friend delivery, not local play or the simulation workbench.

## Acceptance scenarios

- Two GUIs click different options for one revision: exactly one applies; the other refreshes without changing the game again.
- A controller reconnects after its action was accepted but response lost: same request key returns the recorded result.
- A source has three identical triggers: distinct stack/option identities remain selectable.
- An opponent searches privately: other participants see public search facts, not found card IDs/names/options.
- Hot-seat handoff conceals the previous hand before showing the next; host filesystem trust is documented.
- A friend disconnects: no hidden information broadcast, no forced loss, no paid agent takeover.
- A policy/controller fails: original choices remain replayable offline, with pilot attribution and no model rerun.

Related: [[Workbench Runtime Contract]], [[Workbench Screens and Interactions]], [[Workbench Logs and Reports]].

## Implemented local owner preview — 2026-11-06

The independent workspace service now owns local play actors on one bounded
worker queue. This is an owner analysis surface, separate from the proposed
remote participant methods above. Existing subscription-authenticated terminal
agents can use it through managed MCP without introducing an API pilot.

Actual typed owner methods are `sessions.create/list/view/options/mutate/trace`.
Creation references a frozen run and its first configuration plus a game index
and one controller per seat. `mutate` carries a strict tagged input for choose,
one-choice Rust automation, handoff, concede, pause, resume or host end. Its
expected session revision, assignment revision and decision ID are checked.
Responses are durably deduplicated across lost replies and restart.

`.kiln/sessions.sqlite` has a separate versioned FULL/WAL journal. Immutable
frozen setup/input identities are SHA-256 checked. Every concrete choice is
committed prepared before engine apply; the resulting hash/revision and response
are committed before acknowledgement. Recovery reads journal pages of 128 and
applies recorded indices without calling a policy. An uncertain prepared Rust
answer has a regression fixture that recovers exactly once. A journal divergence
fails closed. Registry-only backup helpers do not constitute a full play-session
backup: preserve this database/WAL consistently as well.

Human decisions, including one-option decisions, require an explicit answer.
Rust continuation runs at most 100 one-choice actions per UI click and can stop
between actions. Policies use fresh deterministic per-boundary streams, so this
play mode is not the bulk experiment's policy-stream equivalence claim. Rust
rationales and controller assignments are retained in the private owner trace.
A manual override requires a human/external assignment; handoff revokes the prior
assignment revision. Seat views contain only their hand/own legal options; a
no-seat view has no hands, private options or event text. Local filesystem trust
still applies. These projection checks do not certify every historical event
for network exposure.

The generic legal-option UI preserves original indices, pages 50 labels, searches
in bounded scans, and asks Rust to map exact numeric values for ChooseNumber.
No large numeric range is materialized in the renderer. Hot-seat concealment
removes the previous private hand before revealing the next seat. The all-seat
owner trace requires explicit opt-in and is not a participant export.

Friends delivery target selected by the user: **LAN/direct host first; internet
relay later**. TLS pairing, authenticated seat capabilities, invitation/reconnect
storage, lobby/readiness, remote authorization/privacy tests and cross-device
connection evidence still precede a friend listener. The owner workspace/MCP
transport must never be exposed as that listener.


## Structured choice presentation — 2026-11-08

The owner preview now advertises `sessions.options:presentation_v1`. This adds
optional context to `PlayDecision`, optional structured presentation to each
`LegalOption`, and optional `group` / `reference` filters on `sessions.options`.
The generic original-index/label contract is still authoritative. Metadata is a
read-only projection of the actual native decision; it does not create actions,
recalculate legality, apply a choice, invoke a policy or infer actions from names.
Human one-option decisions still require an explicit answer.

`PlayDecisionContext` gives a prompt, visible source/current target, remaining
card/damage count, mulligan/hand information, target slot, card purpose, exact
remaining manual mana cost and the actual groups present in the whole native
option set. It is sent only to the authorized current decider. No-seat/other-seat
views have no private decision/context. `priority_seat` reports the native player
of an offered Priority decision while running; it is not inferred from active or
controlling seat and is absent during other decisions or pause.

| Current native decisions | Implemented presentation/control |
| --- | --- |
| Mulligan; BottomCard; Discard | Keep/mulligan groups, hand/mulligan/remaining counts; offered card names and visible object references |
| Priority | Pass / land / cast / activate groups; card controls fetch actual options involving that exact object |
| ChooseTarget; ChangeTarget | Target slot, current target, player/object/stack occurrence references; no-more-targets only when offered |
| PayMana; ManaStep | Complete offered payment plan or explicit manual option; contribution/source details and native suspended-task remaining cost |
| DeclareAttacker; DeclareBlocker; ChooseAttacked; AssignDamage | Source and offered recipient references, exact original indices and remaining damage; separate no-attack/no-block groups only when offered |
| LegendRule; CommanderZone; Optional; ChooseCard | Visible source/object distinctions, native labels, purpose/remaining context; every step stays explicit |
| ChooseMana; ChooseColor; ChoosePlayer; Vote; ChooseName; ChooseNumber | Native values, mana arrays, player references, paged name search and existing exact numeric resolver |
| ChooseMode; OrderTriggers; ChooseReplacement; ChooseCost; ChooseSymbolPay | Native labels/groups/values; trigger context explicitly says last placed resolves first |
| ProposeShortcut; RespondShortcut | Native offered counts/stops as exact decimal strings; no arbitrary loop-count control |

The complete current engine set has 29 decision variants. Projection fixtures
cover each variant; that does not establish a complete real-game GUI walkthrough
for every variant or all rules/format combinations. Future decision kinds retain
the generic UI when the backend supplies their original options. Keep the v1
group/reference vocabulary stable; a new engine variant can use `other`.

### Reference and payment bounds

`PlayReferenceId` is a tagged object (`object_ref`), player (`seat`) or stack
(`stack_ref`) identity. Object references preserve generation. Stack references
use the current revision and top-first occurrence index, matching `SessionView`;
identical abilities are resolved from the native target's bottom-first `nth`.
They are not selected by source name alone. Display labels never authorize an
operation. References are emitted through native visibility checks. Library
objects have no stable board reference even while searched; an explicitly offered
card retains its authorized name and original option index. No library order or
pool-definition index is added to the wire.

A payment preview contains native total `spend` plus up to 16 complete source
contributions. Convoke is identified separately, with no fake printed ability 256;
its contribution is not labelled mana production. Larger source lists set
`details_omitted` and omit the structured plan entirely, preserving the original
full option label rather than presenting a partial payment as complete. Manual
remaining cost comes from `PlayerView::remaining_mana_cost`, which reads the
suspended casting task only for its authorized decider. No payment logic is
implemented in JavaScript.

Whole-hand projection now uses native `PlayerView::visible_hand`: the viewer can
see their own hand even while controlled, plus the hand of a player they control
(CR 723.4). A private search/look choice does not grant an entire unrelated hand.
A no-seat snapshot still omits all hands. Engine/runtime tests cover the visibility
rule and unchanged ordinary seat/no-seat projection. This is not remote identity
or participant authorization; the owner service can request any local seat view.

### Filtering, lifecycle and UI ownership

`SessionOptionsParams.group` is an optional typed `PlayOptionGroup` and
`reference` an optional typed `PlayReferenceId`. Absent filters are omitted when
serialized, so legacy requests remain unchanged. The service validates session,
assignment revision, expected revision and decision before projecting/scanning.
It filters groups from native variants before formatting labels, combines search
and reference filters, scans at most 10,000 original options per page and returns
at most 100 labels (GUI uses 50). `next_offset` remains an original-index cursor;
`total` is the original unfiltered legal count, not a matching count. An empty
scanned page can still have a continuation. Exact numeric lookup bypasses label
search and retains group/reference and authorization checks. Reference strings
are limited to 128 bytes. None of these filters consumes a choice.

The GUI's `ChoiceOptions.svelte` renders original labels/indices, structured
references and optional complete payment details. `Play.svelte` owns filters,
paging, receipt/actor guards and concealment. `choice-presentation.ts` formats
units and identity keys; it does no rules or index arithmetic. Board/hand/stack/
seat **Legal choices** controls set a reference filter and focus the choice panel;
they never cast, attack or answer a target. Outlines represent only references in
the currently loaded page, explicitly labelled as such. Card inspection is a
separate read action. Group changes, decision/revision changes and concealment
invalidate old option replies; filters/reference names are cleared on concealment
and handoff and are not persisted in routes/history. Pending mutations disable
choice controls. The generic exact-index control remains available.

The owner can now request and confirm a specific seat concession outside that
seat's current decision, including while hands are concealed or play is paused.
This is explicitly local owner control, not authenticated friend own-seat control.
The service's existing assignment/revision/journal/concession checks still decide
whether it applies. Host End remains abandoned/incomplete.

Evidence is recorded in the implementation guide and GUI QA document. Native
layout/VoiceOver/200% zoom, spatial combat arrows, richer target visualization,
full real-game variant walkthroughs and LAN/direct-host authentication remain
open. No owner workspace/session endpoint is exposed as a friend listener.


## Durable friend credentials foundation — 2026-11-08

This is an implemented Rust library boundary in
`crates/kiln-runtime/src/sessions/friends.rs`, not an enabled LAN feature. No
friend listener, owner RPC, GUI lobby or service capability is added by this
checkpoint. Local owner methods keep their existing trust model. Do not route a
remote socket to `Request`, `SessionView`, `PlaySession`, owner traces or jobs.
`FRIEND_PROTOCOL = kiln-friends/1` is reserved for the separate future transport.

### Credentials and storage

`FriendToken` has an invitation/reconnect kind, random selector and 32-byte secret
from `getrandom::fill`. Its only explicit wire escape is `expose_secret`; Debug
prints `[REDACTED]`, and the type deliberately has no Serialize/Deserialize or
Clone implementation. `parse_secret` accepts only the canonical bounded form:
`kiln-invite-1:UUID:64-lowercase-hex` or
`kiln-reconnect-1:UUID:64-lowercase-hex`. Invalid-input errors never echo secrets.
The SHA-256 verifier digest includes a versioned domain, kind and selector.
Stored digests are checked with `subtle::ConstantTimeEq` over 32 bytes. SQL
selector lookup and whole-request timing are not claimed constant time.

Invitation expiry is exactly 900 seconds after issue, using the trusted host's
Unix clock; comparison is `expires <= now`. A backwards host-clock adjustment
can extend effective wall-clock validity; the host clock is not an adversarial
security boundary. No expiration is assigned to reconnect credentials in v1:
they survive restart until explicit revocation or assignment invalidation.
Client-generated reconnect credentials must come from `new_reconnect`, not a
user password. The host cannot infer entropy from arbitrary client input.

The existing `.kiln/sessions.sqlite` FULL/WAL journal has additive
`friend_format(version=1)`, `friend_invitations` and `friend_members` tables.
Credentials are stored as selectors plus 32-byte hashes; raw invitation and
reconnect tokens are absent from journal rows and idempotency responses. No token
is sent through a CLI argument, URL, route/history, log or ordinary DTO here.
Unknown friend-table versions fail before creating/repairing friend tables.
SQL checks reject malformed hash lengths and incomplete seat/revision pairs.
The member row is retained after revocation to prevent selector reuse.

Bounds: 10,000 unexpired invitation records per workspace (including consumed and
revoked records), 128 pending invitations per session and 256 lifetime membership
records per session, including revoked memberships. Issuing an invitation first
removes expired invitation rows inside its transaction. Expired join retry is
unavailable after that, but its existing reconnect credential remains usable.
Lifetime membership capacity is an explicit admission limit; archival/reclamation
is future work. No unbounded per-connection token cache is introduced.

### Host issue, client join and lost replies

1. The host calls `invite_friend(session_id, role)`. Role is either `Spectator`
   or `Seat {seat, assignment_revision}`. Seat must exist, be Human and have that
   exact current assignment revision; Rust/external-agent seats are not friend
   seats in this version. Ended sessions cannot issue invites. An already occupied
   seat/assignment cannot issue another invite. Multiple outstanding invites for
   an unoccupied seat are allowed; only one can win.
2. The client generates a reconnect token and **saves it to the OS credential
   store before sending join**. OS storage is not implemented by this library;
   transport/client code must complete this gate. The client sends invitation and
   reconnect credentials only inside the paired TLS channel, plus protocol and
   complete engine/build/card-data/pool identity. No caller-supplied seat or role
   is accepted by join.
3. `join_friend` verifies credential kind/hash, protocol, installed session
   identity, expiry, revocation, role and current assignment. An IMMEDIATE SQLite
   transaction rechecks consumption/occupancy, inserts the membership and marks
   the invitation consumed in the same commit. A partial unique index enforces
   one unrevoked membership per session/seat/assignment. Join does not consume a
   game decision, change controllers or advance session revision.
4. If acknowledgement is lost, retry both exact credentials. The consumed invite
   succeeds only for the original reconnect selector **and matching verifier**;
   another credential cannot recover it. The raw reconnect token is never stored
   in a host idempotency response. After invitation expiry, use `reconnect_friend`
   instead. A client that lost its saved reconnect secret needs host revocation
   and a fresh invitation.
5. `reconnect_friend` verifies reconnect hash, protocol and full engine identity,
   then rechecks current membership and assignment. It returns a server-created
   `FriendPrincipal`, not an owner session or user-selected viewer handle.

Revoking an invitation prevents future join/retry with that invitation; it does
not revoke a membership already created from it. Revoke the participant separately
for that. Both revoke operations scope IDs to the intended session and are
idempotent. Handoff increments the existing session assignment revision, so both
old invitations and old members immediately fail current-assignment checks,
even when handed to the same Human controller kind. A stale member does not
occupy the new assignment. Reconnect never restores an obsolete assignment.

### Seat mutations and connection integration

`FriendPrincipal` has private workspace/member/session fields and cannot be
constructed or deserialized by the peer. It is only a connection identity:
`authorize_friend` queries durable revocation and current assignment before every
operation. A previously authorized connection is not an authorization cache.
The session worker performs authorization and the corresponding operation without
an intervening asynchronous yield. Future transport code must preserve this rule.

`mutate_friend` already enforces this boundary for strict typed
`FriendMutationParams`. Its `FriendInput` supports only `Choose {decision_id,
option}` and `Concede`. Seat and assignment revision come from durable membership;
unknown fields, role/seat overrides and owner actions are rejected. Spectators
cannot mutate. The underlying actor still checks state, revision, native decider,
original option bounds, prepared journal and durable idempotency. Each participant
has a separate durable caller namespace. Authorization runs **before** same-key
recovery, so revocation/handoff prevents retrieving an old success receipt too.
A successfully accepted concession is recoverable after the game ends and is
available independently of the seat currently deciding. Host End remains an owner
operation and records abandonment rather than a win.

The returned `FriendMutationReceipt` contains only session ID, revision, state and
choice offset. It contains no source run, setup hash, seed, deck identity, policy,
raw event, state hash, replay or owner journal. Generated
`friend-mutation.schema.json` and `friend-receipt.schema.json` describe these
payloads; defining them does not register a method on the owner workspace API.

Next steps are ordered: implement independently audited participant/public board
and log projection (including hidden library/search/facedown transitions and
stack targets); integrate a host lobby/readiness/disconnect state machine; add
paired TLS WebSocket transport with bounded frames/sequence and rate limits;
wire host invitation management (including uncertain-issue handling) and client OS secret storage; then run real
cross-device LAN/reconnect/privacy acceptance. Do not expose this foundation on
the network before those gates. Return generic transport errors for host I/O/SQL
failures, without forwarding private paths or internal diagnostics to peers.

Research used for the implementation: [getrandom 0.3.4 fill](https://docs.rs/getrandom/0.3.4/getrandom/fn.fill.html),
[subtle ConstantTimeEq](https://docs.rs/subtle/2.6.1/subtle/trait.ConstantTimeEq.html),
[OWASP session token storage](https://cheatsheetseries.owasp.org/cheatsheets/Session_Management_Cheat_Sheet.html)
and [OWASP single-use token guidance](https://cheatsheetseries.owasp.org/cheatsheets/Forgot_Password_Cheat_Sheet.html).
The OS RNG and constant-time comparison use existing libraries; no new encryption,
TLS, JWT or NAT protocol is invented here. This changes no provider or billing path.


## Participant and public live views — 2026-11-08

The next W11 library slice implements `Sessions::view_friend` and
`Sessions::options_friend`. They require an authenticated `FriendPrincipal` and
recheck durable revocation/current assignment before every read. They are not
registered on the owner workspace protocol or exposed as network methods. The
payloads are generated as `FriendViewParams`, `FriendView`, `FriendOptionsParams`
and `FriendOptions`. These are live boundary projections, not a certification of
all historical information, a friend replay/export or an enabled LAN feature.

### Separate projection and native visibility

`FriendView` is built directly from the native `Game`, never by stripping fields
from owner `SessionView`, `PlaySession`, `ReplaySeekView` or an engine snapshot.
Its fields are explicitly constructed: session/revision/state, derived viewer,
turn/step/active seat/priority/waiting controller, public player counts/life/poison/
mana, visible zones, top-first stack, authorized own decision and a typed public
outcome. No source run, host name, deck identifier/list, identity/setup/state hash,
seed, replay, owner trace, raw event or global pending decision ID is included.
Only an authorized running decider gets decision ID/kind/context/option count.
Opponents and spectators receive neither that decision nor its private options.

`Game::is_object_public` and `Game::public_object` provide an explicit public
visibility boundary independent of any seat's private hand, search or known top
card. The latter checks public visibility before using the ordinary visible-object
formatter; seat zero is not used as spectator authority. Public-zone lists and
public player counts can be borrowed through a native view without granting its
private permissions. Hand/library objects and face-down exile are not public.
Public permanents retain actual power/toughness/counters/combat/attachment facts.

A participant uses native `PlayerView` permissions: their own whole hand, a hand
of a player they control, and explicitly offered private look/search cards. A
private look does not expose an entire unrelated hand. Library object identities
are excluded even when a card is offered or its top is known. A permitted library
top is represented by **name only** on the appropriate player, without definition,
object handle, pool index or library position. Spectators receive no hands, known
library tops, private choice context or offered card names. The existing visibility
rules still apply after completion; ending does not reveal opponents' hands.

`PlayerView::option_label` now formats object names through native `can_see`.
Hidden targets become `a hidden card`; dead object fallback cannot put a raw
native object ID in a seat label. An explicitly offered library search retains
its authorized name. Owner `Game::option_label` and its private journal labels
remain unchanged. No engine rules, choice index, state hash or RNG changes are
introduced. The visibility predicate checks public/whole-hand permission before
scanning a potentially large private search choice, avoiding unnecessary scans
for public objects. Private search membership still follows native offered cards.

### Viewer-specific object and stack handles

`friend_projection_keys(member,key)` stores one independent OS-random 32-byte
host secret per membership in the existing private FULL/WAL database. It is
created lazily with an atomic insert/readback, shared across reconnects/restarts
and never serialized. It is **not derived from the client-known reconnect
credential or its hash**. A client cannot enumerate native IDs using its token.
There is no per-revision reference journal or unbounded reference cache.

`ring 0.17.14` HMAC-SHA256 creates opaque handles using the secret plus a versioned
domain, session ID, identity kind and native identity. The application uses the
standard library HMAC, not a custom crypto construction. The native identity is
never included in the returned handle. The formats are `obj-` plus 64 lowercase
hex digits and `stk-` plus 64 lowercase hex digits. Object handles retain native
**generation** identity across revisions; zone-change generations get new handles.
Stack handles include exact session revision and top-first occurrence index.
Repeated abilities from the same source remain distinct; native bottom-first
`nth` target occurrences are translated to the correct top-first handle.

Mappings contain only currently authorized objects. `FriendTarget` is a structured
player, visible object, current stack occurrence or `unavailable`. Hidden/dead
object targets never use Debug text, names or native IDs. Stack source handles are
omitted when that source is not authorized; the public stack entry name and
ability remain. Combat blocking and attachment references use the same mapping.
`FriendObject.zone` is a typed public/authorized zone, not a raw engine string.
Face-down exile is count-only for viewers who cannot see those cards; explicitly
authorized private choices retain native permissions. All other viewers receive
only that hidden count, with no stable hidden reference. This count is bounded by
the native zone, not a card-name lookup.

### Legal choices and resource/lifecycle rules

`FriendOptionsParams` has session/revision/decision, original-index offset, page
size, literal search, exact numeric value and optional typed group/reference.
It has no seat, assignment, viewer or token field. The server derives membership
seat/assignment, validates the native decision, then translates only a handle in
the viewer's **current authorized map** back to an internal reference. A raw
native ID, another viewer's handle, unknown kind, oversized reference or player
outside the session fails. A stale revision is rejected before handle lookup.
Handles are presentation identifiers, never authorization capabilities.

The existing original-index scanner still enforces page size at most 100, scan
window at most 10,000 and literal search at most 256 UTF-8 bytes; exact numeric
mapping stays in Rust. Group/reference/search intersect, and `total` remains the
unfiltered original legal count. Every returned option's source/references,
payment-source references and decision context references are rewritten through
the same map; unmatched object/stack references are removed. Original labels and
indices are retained. No filter, view, redraw or reconnect consumes a choice.

The initial projection rejects a board with more than 4096 public-zone/stack/
whole-visible-hand entries, or a map growing beyond 4096 authorized objects.
Private library contents are never materialized for projection. Public-zone
visibility checks do not clone/derive full card objects when constructing the
reference map; actual object formatting occurs when creating response objects.
HMAC key setup is shared within each projection. These are algorithmic bounds,
not measured native performance acceptance. Paged large zones remain future work.
A first successful view may persist its projection secret; it does not change the
session revision, native game or choice journal. Corrupt projection-key length
fails closed, without generating replacement handles for a known member.

Views have no history/event-text field. Owner `recent_events` and owner trace
must not be reused: temporal projection must record what each viewer knew at the
represented boundary, not apply current knowledge to prior hidden cards. That
projected-log implementation/privacy acceptance remains an explicit next task.
Public outcome maps only native winner/draw/turn-cap or explicit host abandonment;
it never forwards an owner's diagnostic/result string or invents a host-abort win.

Current evidence includes native engine visibility/label fixtures, 12 projection
fixtures with real native cast/search/face-down/stack flows, actual SQLite session
view/options/reconnect/filter tests and strict wire/schema tests. They do not
certify every supported card/format, every controlled-player transition, historical
logs, cross-device LAN, transport secrecy, UI layout or accessibility. Read the
implementation guide for final regression counts and evidence. Remaining delivery
order: temporal projected logs; lobby/readiness/disconnect rules; paired bounded
TLS WebSocket transport with rate limits; host/join UI plus OS credential storage;
then cross-device reconnect/privacy and native GUI acceptance. No listener should
be enabled before the relevant gates. Internet relay remains deferred.

Primary HMAC references: [ring hmac API](https://docs.rs/ring/0.17.14/ring/hmac/)
and [RFC 2104](https://www.rfc-editor.org/info/rfc2104/). The inspected cached ring
source and published API document key reuse and multipart contexts, which this
projection uses; no encryption/authentication protocol is replaced by these handles.


## Event-time capture foundation — 2026-11-08

`kiln-engine::temporal` now provides an opt-in producer for prospective host log
journals. It formats immutable public and per-seat text **inside native event
emission**, not when a history query arrives. This is the next W11 foundation;
the runtime does not yet persist these batches or expose friend log methods.
Current owner history and live-view APIs keep their existing boundaries. Do not
claim complete participant history merely because this producer is available.

### API and identity

- `Game::new_with_temporal_capture(pool, setup)` starts before initial setup
  events; ordinary `Game::new` remains disabled. Both use the same setup/rules/RNG.
- `enable_temporal_capture` starts a new interval at the next native emission.
  Re-enabling an enabled capture preserves unread rows. Enabling later does not
  reconstruct earlier events or silently pretend to start at zero.
- `drain_temporal_capture` returns `TemporalBatch {start_index,end_index,events}`
  in emission order. Empty drains have equal start/end. Each `TemporalEvent` has
  index, actual turn/step, CR and immutable public/per-seat text.
- `TemporalEvent::text_for(None)` selects public text; `Some(PlayerId)` selects
  only that seat; an invalid seat returns `None`. The host must derive that viewer
  from authenticated membership, not a peer-supplied seat.
- `disable_temporal_capture` drops the interval and retained metadata. A poisoned
  interval requires explicit disable/enable; its new start makes the gap visible.

The index domain is **native event emission count**, including events when raw
`GameRules.log_events` is false. It is not the existing retained raw-event ordinal
or archive cursor. Native trigger processing can nest emissions before a parent
is appended to the legacy raw vector. The future runtime writer must store this
new domain explicitly and attach original choice/revision boundaries; it must not
reuse `logs.page`/raw index cursors or infer an original choice from equal numbers.
No existing event enum/serialized event fields are changed.

`TemporalEvent` and `TemporalBatch` deliberately have no Serialize/Deserialize
implementation: each host batch contains **all seats' private text** and cannot
be passed directly through a generic serialized response. A future writer must
select one audience, build a separate strict projected DTO, recheck membership
and assignment, and only then transmit. Host storage containing all audiences is
private evidence and needs the same protected file/backup handling as session
setup and owner traces. This producer creates no files or network connections.

### Visibility at emission

`Game::log_with_visibility` captures the row before trigger matching, then follows
the original trigger/raw-log path. It observes the current native seat/control,
object and public visibility rules. It never changes the engine's rules, pending
choice, index, RNG or state hash. Ordinary games pay only disabled-branch checks;
no row/map allocations are introduced when capture is disabled.

Zone changes capture the old generation's visibility **before detach/free** and
combine it with the new generation's visibility at emission. This allows a player
to see their own hand card put into a library while other seats see `a card`,
without consulting a later game state. Native explicit card selection retains
only the selected card's decider knowledge needed through its delayed move;
controller identity is checked again, moved generations are removed, and library
shuffle removes selected-library identity. The private selection cache does not
authorize a public viewer or expose raw objects/definition indexes.

The face-down-exile producer previously marked the new object face down after
`fx_move` had emitted its zone change. `exile_all` now uses the existing entering
hook through `fx_move_with`, marking it before emission/trigger observation.
Final game state and raw event bytes match with capture enabled/disabled in the
paired native fixture. A hidden library card exiled face down is unnamed for all seats; later
turning it up/revealing it cannot rewrite that earlier row.

Draw rows name the card only for seats that may see it at that event. Explicit
reveal rows name the actually revealed objects publicly at the reveal. Other
object references use current authorized names; hidden live objects are generic,
and dead identities have no raw-ID fallback. A public last-known source cache
keeps names needed after sacrifice/resolution. At drain it retains only sources
still represented by the native stack/active effect/finish-ability tasks, bounding
retention across long sessions. It is not a retrospective raw-history lookup.
Names learned from a later reveal cannot retroactively populate earlier text.
CR, turn/step, combat amounts, mana and other event facts follow native emission.
The shared event formatter still defines the language of the other event kinds.

This is native visibility capture, not a complete model of every human's remembered
card information or a certification of every supported card/format/transition.
Further privacy fixtures and actor integration must precede friend network release.
Do not use an owner historical formatter as a fallback if capture is unavailable.

### Bounds, clones and failure behavior

Each unread interval permits at most 16,384 rows and 16 MiB of retained text,
including cached source-name bytes. Source-name and selected-identity maps are
capped at 4096 entries each. Container overhead is separately bounded by those
counts; the 16 MiB value is a text budget, not a measured total RSS guarantee.
One row is formatted before its byte-size guard, so transient formatting memory
is not proved by that retention bound. A future journal may need smaller per-row
limits/streaming for very large reveal/name events and must page its responses.

Overflow poisons the interval, clears retained rows/maps and makes every drain
return `TemporalError::ResourceLimit`. It never returns a silently truncated or
apparently complete partial batch. Capture failure does not roll back a native
choice already accepted by the game. The future actor writer must durably finish
the accepted input and record a separate projected-log failure/unavailable state,
not reapply/reask a policy or claim a complete history. Disabled capture returns
`TemporalError::Disabled`.

Cloning a `Game` starts its capture disabled and copies no private capture rows,
source-name cache or selected identities. Search, determinization and playbook
sandbox copies therefore cannot duplicate an authoritative history or emit into
its host capture. Normal game state and legacy raw history clone semantics stay
unchanged. No observer callback or I/O handle is shared through this producer.

### Evidence and next integration

Twelve targeted native fixtures cover hash/choice/raw-event equality, setup capture,
immutable draw text after reveal and owner archive reads, old-generation visibility,
face-down exile both direct and via native spell resolution, private selection and
control change, shuffle revocation, active-source cache pruning, clone isolation,
row/text overflow and audience selection. Full workspace regression passes 292
Rust tests, zero failed, three existing ignored; final all-target Clippy and the
final targeted run cover the non-serializable capture types. Exact logs/checksums
are recorded in the implementation guide's evidence summary.

Next: use the capture constructor in the session actor, drain/persist audience
rows atomically with prepared-input completion, recover the same emitted rows by
replaying recorded original choices without policy calls, version the projection
journal and membership-scoped cursors, add bounded authenticated history queries
and gap/failure handling, then integrate lobby/TLS/host-join UI. Add setup, crash,
revocation/handoff, late join, wrong-viewer and temporal all-event/complex-card
fixtures before enabling friend history or a listener. This producer alone does
not complete those requirements or any native graphical/cross-device acceptance.


## Durable audience logs and local event preview — 2026-11-09

The session actor now uses `Game::new_with_temporal_capture`, drains setup and
each accepted input boundary, and persists separate public/per-seat event rows.
`Sessions::logs_friend` provides an authenticated, bounded, snapshot-pinned library
query. Local Play now reads its recent events from this journal instead of the
retrospective owner formatter. The owner service advertises only the implemented
`sessions.view:temporal_events_v1` preview capability. There is still no friend
network dispatcher, lobby, TLS transport or host/join UI.

### Atomic publication and recovery

`friends/logs.rs` owns independent `friend_log_format(version=1)` tables in the
existing private `.kiln/sessions.sqlite` FULL/WAL database:

| Table | Purpose |
|---|---|
| `friend_log_heads` | Checksummed epoch, current session revision, native-emission end, stored row/payload totals and first projection failure |
| `friend_log_batches` | Per-revision start/end, regenerated content digest, candidate row/byte counts and publication/failure status |
| `friend_log_rows` | One strict projected entry per audience/emission, with exact revision, encoded data and scoped SHA-256 checksum |
| `friend_log_members` | Durable first eligible private-history revision per membership |

Audience `-1` means public; `0..7` means that native seat. These host rows contain
private evidence; they are not interchangeable with owner raw events or a peer
response. Row digests bind version, session, audience and the complete encoded
entry. Batch digests fold those row digests in emission/audience order. Head and
batch metadata have separate checksums scoped to session/revision. Unknown format
versions fail before creating/repairing projected journal tables.

Creation inserts setup capture in the **same transaction** as the session, frozen
setup and durable creation response. On mutation, prepared intent remains durable
before native apply. Completion drains capture and commits projected rows/head or
explicit failure **with** the resulting input hash, session revision and response.
No success response precedes that transaction. A storage failure discards the actor;
retry reconstructs the existing prepared input, not a newly asked policy answer.

Actor recovery starts with the capture constructor, drains at the same setup and
input boundaries, replays original recorded indices only, checks native hashes,
and compares existing batch digests and every published row byte/checksum. It never
overwrites divergent existing rows. A missing next batch can be appended only at
the contiguous head frontier; partial missing/changed published rows fail closed.
A fully absent projected journal can be regenerated from matching-build frozen
setup and recorded choices, with a **new epoch**. Old cursors cannot alias it.
Projection recovery does not call a policy/model. A query/reconnect may settle an
already prepared accepted input during actor load; it never chooses a new input.

The head advances through zero-event controls such as pause/handoff, with an empty
captured batch and unchanged emission end. This stream describes native events;
it does not synthesize fake native events/CRs for owner controls. Owner input trace
retains every accepted control separately. A future lobby/control timeline should
use a distinct typed control stream rather than inventing emission ordinals.

### Late joins, handoff and viewer-safe paging

Successful new membership inserts its private-history floor as current session
revision + 1 in the join transaction. It can read **public earlier rows**, then its
seat rows beginning at that floor. It does not inherit a previous controller's
private log. Existing older memberships lacking a floor receive a conservative,
durable current-revision + 1 floor on first access. Spectators always receive only
public rows. Full local owner seat analysis is a distinct owner operation and may
inspect that seat's earlier private rows, including setup; it has no friend floor.

Every friend page first revalidates workspace, membership, revocation and current
assignment, then derives viewer/floor internally. `FriendLogsParams` has only
session ID, optional opaque cursor, page size and literal search. Seat/audience,
assignment, viewer, arbitrary offsets, epoch and source run are rejected fields.
Revocation/handoff invalidate old connections before any cursor or saved page is
used. A new controller receives a new membership/floor and cannot reuse the prior
cursor or HMAC key. Completion does not change these visibility rules.

A first page pins current journal revision and exclusive emission end. Cursor JSON
is authenticated with a domain-separated `ring` HMAC-SHA256 using the independent
per-member host projection key. It binds version, workspace/member/session, journal
epoch, audience/current assignment, private floor, snapshot revision/end, last
consumed emission and normalized search. A later append does not change an older
finite snapshot. Reconnect with the same membership/key can continue it after a
service restart. Rebuild/restore epoch change, another member, changed filter,
wrong role/assignment, malformed/oversized cursor or bad MAC rejects continuation.
The cursor is integrity-protected, **not encrypted**; its query text can itself be
private. Keep it in the scoped view state, never a public URL/log or another role's
cache. It is not a credential or authorization substitute.

The SQL chooses exactly one audience per emission: public before the private floor,
then the assigned seat; spectators select public throughout. It seeks the indexed
session/emission range, verifies row checksum and exact consecutive emission/revision
metadata **before** matching search, and never searches another audience's text.
Search lowercases through Rust Unicode handling and matches a literal substring;
`%` and `_` are not SQL wildcards. Missing selected rows at the middle/tail are an
integrity error, never a false empty page. Response entries contain only exact
index/revision/choice offset, turn/step, rule and that one audience's text.
`index_domain: native_emission/1` is explicit and remains separate from raw-log or
replay-offset domains.

### Resource and failure contract

- Entry text at most 64 KiB; encoded candidate batch at most 32 MiB. The engine
  capture still has its independent 16,384-row/16 MiB retained-text guards.
- Per session, at most 2,000,000 **audience rows** and 1 GiB of encoded row data.
  Index/checksum/SQLite/WAL overhead is separate; this is not a total disk/RSS cap.
- Page size is clamped to 1..100. Encoded entry bytes reserve an 8 KiB header/cursor
  allowance under a 512 KiB page budget. Queries stream rows rather than collecting
  an entire corpus and scan at most 10,000 selected emissions or 8 MiB encoded row
  data per request. Search input at most 256 UTF-8 bytes; cursor at most 4096 bytes.
- Sparse search can return zero matches with a continuation. A byte/page boundary
  never consumes and skips the unreturned next matching row. The next cursor always
  advances over exactly the rows checked, preserving original emission identities.

Capture unavailable/overflow, oversized rows/batches or journal admission limits
record a persistent, explicit projection failure while the accepted native input
and its idempotency response remain durable. No apparent complete partial history
is delivered, no original evidence is deleted, and no request is silently reapplied
or moved to an API policy. Later native inputs can still be accepted; their candidate
batch metadata is retained as skipped, with no further row publication. Log reads
return history unavailable. Restart validates the same event-time candidates and
preserves the failure; it does not invent a repaired complete stream. Per-session
failure blocks even an older log snapshot conservatively. Ordinary host I/O/SQL
errors must be mapped to generic peer diagnostics by the future transport.

### Local Play integration

`SessionView.event_log_error` is an additive optional field. Revealed owner seat
views read the latest **up to 100** stored seat rows and retain a chronological
tail under a 256 KiB encoded-entry budget plus array wrapper. Oversized/unavailable/corrupt previews
return a generic log error with an otherwise usable board. No-seat/concealed views
return no private events and no private log error. The Play screen shows event-time
wording only under `sessions.view:temporal_events_v1`; older services retain generic
wording. An explicit **Retry events** read and normal polling can recover the preview
without submitting a choice. Error text and event rows are inside the revealed-seat
section and disappear on concealment. The separate private owner trace remains
explicit opt-in and is not a participant export.

Current fixtures cover actual event-time session recovery, join floors, signed
snapshot cursors, revocation/handoff, both prepared and post-apply crash points,
admission/corruption failures and owner board availability. Bounded-reader fixtures
seed 10,050 checksummed emissions and large rows to check sparse Unicode/literal
search, index use, scan/page-byte boundaries and every original index once; those
fixtures are not large native-game/performance claims. Full regression and packaged
GUI evidence are recorded in the implementation guide. Complete all-card temporal
privacy, broader failure/load/RSS, native visuals/accessibility, lobby/control
history, TLS/client secrets and cross-device friend delivery remain release gates.

## Host lobby and connection lifecycle foundation — 2026-11-09

This is an opt-in Rust actor boundary, not a friend listener, service capability
or GUI host/join screen. Existing local sessions remain unchanged. The host must
create the frozen local game and then open its lobby before accepting transport
connections; a future listener must never expose the legacy principal-only APIs.
The trusted host can inspect setup/private hands. Participants cannot read game
views, legal options or projected history before Start; lobby metadata contains
no cards, seed, source run, setup hash, deck identities, member IDs or credentials.
Native setup is already frozen and captured, but its disclosure is gated.

### Host commands and durable state

`FriendHostParams` is strict: session ID, exact expected session revision, optional
expected lobby revision, idempotency key and `FriendHostAction`. It is not a
workspace `Request` method. Only a trusted owner dispatcher may eventually call
`Sessions::host_friend_lobby`; never accept it on the friend endpoint.

- **Open** requires no lobby revision and an untouched running session (revision
  one, zero choices). `remote_seats` is a distinct list of existing human seats,
  bounded by player count (at most eight). It remains fixed for this lobby.
  External seat agents are rejected; Rust policy and local humans are supported.
  This avoids presenting unrestricted external-agent access as match fairness.
- **Ready** sets/unsets readiness for a current local human seat with the exact
  assignment revision. The host cannot ready a remote human on their behalf.
  Local readiness persists and remains bound to that assignment. Rust policy
  seats are ready automatically; they still require explicit continuation during
  play, as before. No policy executes during readiness or Start.
- **Start** requires every current seat ready and every required remote human's
  current connection live. It writes a durable started bit and increments the
  lobby revision, without consuming a native choice or changing the Game hash,
  session revision, setup or event-emission indexes. It cannot be reversed.

Local Ready and Start require the observed lobby revision as well as session
revision. Handoff changes session/assignment revision and therefore invalidates
old readiness without rewriting the game. Stale Start requests cannot pass the
session revision check. New commands against ended sessions fail. A repeated
same-key/exact command returns its original durable receipt even after restart;
reuse for another command is an idempotency conflict. Receipts contain the status
at acceptance and are not live presence authority; query again for fresh status.

The same FULL/WAL `sessions.sqlite` stores separately versioned
`friend_lobby_format` v1, `friend_lobby_sessions` enrollment records,
`friend_lobbies` and `friend_host_responses`. An enrollment without a lobby row,
or a lobby row without enrollment, fails closed rather than reverting to ordinary
local play. These records are committed together and never deleted by an API. Lobby JSON
contains its revision, started bit, sorted remote seats and local assignment-ready
map, with a checksum binding session ID and exact JSON. Reads validate checksum,
strict fields, 16 KiB metadata bound, at most eight seats and positive bounded
revisions. Unknown format/corruption fails closed. One transaction commits new
lobby metadata and its exact command receipt. Both lobby revision and the total
workspace host-command receipt count are bounded at 100,000; existing workspace
session admission/disk policy still applies. This is a distinct control domain,
not a fake native game event stream.

`FriendLobbyView` includes exact session/lobby revisions, current local session
state, derived phase (`lobby`, `started`, `ended`), current seat/controller and
assignment revisions, remote/connected/ready flags, and optional waiting seat.
Connected describes a remote connection; it is false for local seats. Ended derives
from Complete or Abandoned. A paused started match reports its paused session
state without claiming it is waiting on a remote choice. Use this DTO for the
future host lobby and participant waiting screen.

### Connection ownership, readiness and timeout

After paired TLS and the existing credential/version/identity handshake, call
`connect_friend` with the server-created principal. It revalidates membership,
requires a configured lobby and accepts seated members only for declared remote
seats (spectators may connect). It returns a private, nonserializable,
noncloneable, redacted-Debug `FriendConnection`; clients cannot supply its fields.
The actor keeps at most **1,024 live leases across all sessions**. Expired slots
are reclaimed on attach; replacing an existing member does not require a spare
slot. There is at most one current connection per member.

A replacement immediately invalidates the old handle and resets remote readiness.
An old connection's delayed disconnect cannot remove its replacement. Every
connection-bound method rechecks workspace/session, current membership/revocation,
assignment, current nonce and lease expiry before reads or deduplication.

`ready_friend` accepts strict `FriendReadyParams` (session ID, expected lobby
revision, boolean), never a seat/role/assignment from the client. It derives the
current seat and rejects spectators and started/ended sessions. It is an ephemeral
idempotent set operation on that connection. The future ordered transport must
serialize readiness requests and the client should keep one such request pending
at a time; do not restore Ready automatically after a new connection.

Leases expire after **90 seconds of monotonic inactivity**. The future transport
must call `heartbeat_friend` on validated application heartbeats, normally every
30 seconds, and `disconnect_friend` when its stream closes. Merely querying a view
or retrying an input does not renew a lease. An expired handle cannot renew itself;
a new authenticated connection is required. No durable wall-clock match timer is
invented. Restart drops all leases/remote readiness but retains the started bit
and local readiness; a match already started waits for remote reconnect at the
appropriate choice instead of reopening the lobby.

Existing authenticated members may reconnect after completion/host end to read
permitted history and recover an accepted input receipt. This is necessary when a
concession or final choice succeeded but its reply was lost. It never permits a
new invitation/join to an ended match or a fresh mutation after completion.

### Choice gating and dispatcher requirements

Before Start, the shared owner mutation path rejects Choose, Automate, Concede,
Pause and Resume. Only explicit host Handoff and End remain available. All hosted
sessions reject handoff to an external agent. After Start, a disconnected remote
human blocks native choice/automation only when that current controlling seat is
needed. Other seats can finish their current choices; no pass, loss, concession,
AI handoff, clock penalty or paid fallback is generated. The waiting condition is
derived from the pending native controlling seat and current assignment, not a
journaled native choice or winner. Reconnect resumes the same pending decision.
Explicit host handoff remains possible and invalidates the old principal.

A future friend dispatcher must hold its connection handle server-side and use
**only** `lobby_connected_friend`, `view_connected_friend`,
`options_connected_friend`, `logs_connected_friend`, `ready_friend`,
`mutate_connected_friend` and the heartbeat/disconnect hooks. Each queued request
must return to this same serialized session worker. Do not authorize just once
at socket setup. Principal-only read helpers remain for trusted embedding/tests;
`mutate_friend` explicitly rejects configured lobbies so hosted writes cannot
bypass the current-connection check. The connected mutation wrapper derives the
seat and uses the original durable native input path with unchanged deduplication.
No new model calls are made by lobby, presence, reconnect or recovery.

Host End uses the existing durable `SessionAction::End`, records Abandoned with
no assigned winner and leaves the original choices/events intact. Closing a GUI
or a socket is not Host End. A future Stop hosting action must distinguish stopping
transport from explicitly ending a match; do not silently end on a listener error.

Remaining integration: serialized service worker commands/owner dispatcher,
TLS certificate pairing and bounded WebSocket framing, OS reconnect-secret
storage, host/join/wait/reconnect UI, disconnect notifications, native and
cross-device LAN acceptance. This foundation does not deliver remote play yet.


## Owner lobby service integration — 2026-11-09

The local Unix owner service now exposes `sessions.lobby.host` using
`FriendHostParams` and `sessions.lobby.view` using strict `FriendViewParams`.
Their result is `FriendLobbyView`. The advertised capabilities are
`sessions.lobby.host:local_owner` and `sessions.lobby.view:local_owner`. These are
local owner operations and supersede the earlier library-only checkpoint above;
no `friends.*` method is registered, and no socket listener for friends is created.
The existing managed MCP call can forward these owner methods using its terminal
agent's existing account; Kiln still makes no provider calls. The desktop has typed
command support, but host/join controls await transport integration.

Both methods use the same bounded 32-call play queue and the same `Sessions` actor
as local play. Do not create another actor/database connection owner when adding
friend transport. The service uses its stable local owner caller identity for
host idempotency; different GUI/MCP connections recover the same exact receipt.
No remote caller may choose that identity or forward an arbitrary owner Request.

### Nonblocking CPU admission

`sessions.admission:nonblocking_fifo_v1` means play-actor dispatch uses
`WorkerBudget::try_acquire(1)` instead of waiting while a bulk simulation owns CPU
capacity. It returns `RESOURCE_LIMIT` with `retryable: true` before the session,
policy, native Game or journal operation starts. The client retains its exact body
and idempotency key and retries with bounded backoff. Draining returns a
nonretryable cancellation before admission. This busy response neither changes a
choice nor establishes that an earlier uncertain transport attempt was unaccepted;
its same key must still be retained.

Immediate admission never bypasses any existing FIFO waiter, never allocates a
queued ticket and never exceeds the shared capacity. It therefore cannot starve
larger simulation reservations. The lease is released on success/error/unwind.
The play queue stays bounded and the main dispatcher still uses nonblocking send.
This change removes waiting for a CPU lease from the actor; native replay/load and
individual admitted operations may still take time. It does not establish latency
or friend-heartbeat acceptance under load.

Before a friend listener is delivered, add a typed connection/control command
path to this worker. Heartbeats/disconnects must be handled independently of bulk
CPU admission, while still revalidating the server-held handle and current durable
membership/assignment. Audit cache misses (authorization can load an original-choice
actor) and long admitted operations; do not claim that adding a heartbeat to the
ordinary budgeted owner queue satisfies the 90-second lease contract. Add saturation,
restart, revoked/stale-connection and same-key-recovery integration tests using the
actual dispatcher before exposing LAN. TLS identity/pairing, framing/backpressure,
OS reconnect storage and host/join screens remain required.

## Independent heartbeat/disconnect control worker — 2026-11-09

The service now starts a dedicated typed connection-control worker alongside the
single native play actor. It has no socket listener, JSON decoder, model/policy
access or game authority. This implements the control-plane prerequisite from the
owner integration checkpoint; LAN delivery still needs typed friend data dispatch,
TLS/pairing, credential storage and host/join UI.

### Runtime ownership and read-only authentication

`Sessions::friend_controls()` opens `sessions.sqlite` READ_ONLY/NO_MUTEX with
`query_only=ON` and a 50 ms SQLite busy timeout. The resulting `FriendControls`
can heartbeat/disconnect only an existing server-created `FriendConnection`.
It cannot mint a principal, join, change readiness/assignment, return a board/log,
apply input, finish prepared intent, or write the journal. It owns no `Game`.
A heartbeat acknowledgement is connection health, not permission to skip full
membership/native validation on a subsequent operation.

The actor and control handle share only bounded ephemeral presence (at most 1,024
leases), through an `Arc` and short mutex. The mutex is never held during SQLite
I/O, game recovery or policy/native work. View/start gates copy the relevant lease
then recheck current durable membership/assignment. Ready revalidates the nonce
under the presence lock so a concurrent disconnect returns denied instead of
panicking. Dropping `Sessions` marks presence inactive and clears leases, so an
old control handle cannot survive actor replacement/restart. Cache eviction or
`discard_cached()` does not drop connection health or trigger native recovery.

Every heartbeat reads one consistent WAL snapshot:

1. Check the handle's workspace and exact member/session binding, current durable
   membership, revocation and role.
2. Read bounded session metadata (64 KiB maximum), validate session ID, positive
   bounded revision, player count and the current human assignment/revision.
3. Query at most two input rows strictly beyond the committed metadata revision
   using the `(session, revision)` key. At most one next-revision prepared input is
   valid. Extract only its action/post-hash fields; require a bounded action and
   no post-hash. Unknown/malformed/gapped completed-looking intent fails closed.
4. A prepared Handoff for this member's seat already represents accepted ownership
   change: deny the old handle before native apply/recovery. A prepared ordinary
   choice, another seat's handoff or a spectator heartbeat does not change this
   member's authority. Never settle or reapply that input in a heartbeat.
5. Validate the checksummed lobby/enrollment metadata. Commit the read snapshot,
   then check current presence nonce, role and 90-second monotonic expiry under
   the mutex before renewing only the in-memory heartbeat time.

Authorization linearizes against that read snapshot and current connection nonce.
Concurrent later revocation/handoff remains authoritative for every game operation;
a delayed health acknowledgement cannot authorize a move or revive a replaced
connection. Expired handles require a new authenticated connection. SQLite lock or
metadata failures never return healthy status or renew the lease. The 50 ms busy
timeout is a database-lock bound, not an end-to-end latency measurement.

### Service queue and lifecycle

`kiln-service/src/friend_controls.rs` provides a nonserializable `ControlClient`
and `ControlTicket`. It accepts only `Arc<FriendConnection>` held by the server and
Heartbeat/Disconnect. The queue holds at most **64 calls**, independent of the
32-call CPU-admitted native play queue. Enqueue uses `try_send`; full returns
retryable RESOURCE_LIMIT without enqueueing, and a stopped worker returns
OPERATION_CANCELLED. A ticket polls nonblockingly until one reply/error; polling
again after consumption is an invalid transition. Replies contain only health or
a disconnect boolean, never private metadata.

The dedicated worker does not acquire `WorkerBudget` and never waits for the game
actor, so bulk CPU reservations and native cache reconstruction do not prevent
processing controls. It rechecks service drain/actor lifetime, polls shutdown at
50 ms receive intervals and rejects pending tickets when its receiver closes.
Dropping an acknowledgement does not replay the action. Stale disconnect checks
workspace/current nonce and cannot remove a replacement. It changes no game state,
seat controller, winner or native choice/event index. Service startup logs failure
to construct/start the control worker; local owner play remains usable. A future
friend listener must require successful control startup before advertising delivery.
No friend capability is currently advertised.

The future TLS handler must bind a wire heartbeat/close to its own server-held
connection Arc, never accept connection fields or an arbitrary owner Request from
the wire, and keep at most one heartbeat pending per connection with bounded retry
backoff/rate limits. Validate join/reconnect and all game data/mutations on the
original serialized actor. Keep host/controller identity fixed by authenticated
membership. Integrate live friend connections with service idle/shutdown accounting;
owner Unix connection counts alone are insufficient once a listener is added.
These transport/data-path integration gates are not implemented by this worker.

### Evidence scope

Nine runtime groups cover no cache/journal recovery, read-only writes rejected,
prepared handoff versus prepared choice behavior, exact choice recovery afterward,
replacement/revocation/stale disconnect, expiry/drop/restart, WAL writer plus fully
reserved CPU budget, corruption/missing lobby metadata and cross-workspace handles.
Three service groups exercise the real typed worker with real runtime credentials,
all CPU slots held, bounded admission, worker loss, drain and actor drop. Their
short reply deadlines establish fixture liveness, not application latency/RSS,
TLS delivery, an all-card privacy certificate or cross-device play acceptance.

## Shared native friend data dispatcher — 2026-11-09

`kiln-service/src/friend_data.rs` now provides a typed server-side data gateway
for the original play actor. It is not a socket listener, JSON method, workspace
Request or GUI screen. No `friends.*` capability is advertised. All native games
still belong to the one `Sessions` instance; the independent read-only control
worker remains responsible for heartbeat/disconnect.

### Allowed commands and connection ownership

`FriendCommand` accepts only Join, Reconnect, Lobby, View, Options, Logs, Ready
and Mutate. The latter six carry the authenticated socket's own server-held
`Arc<FriendConnection>` plus their existing strict scoped DTOs. There is no owner
Request, run/export/setup API, arbitrary-seat controller command, policy invocation,
pause/end/handoff or other guest concession variant. Commands/replies deliberately
do not implement serialization; Debug is redacted. A future wire handler must decode
a separate friend protocol and construct this enum itself, rather than decode an
owner workspace envelope or accept connection fields from the client.

Join takes the original invitation and client-chosen reconnect credential, friend
protocol and frozen engine/data identity. `Sessions::join_connected_friend`
verifies invitation kind/hash and a configured checksummed lobby, then preflights
volatile connection capacity **before consuming the invitation**. The original
durable single-use/idempotent membership path and full identity/assignment checks
then run, followed by connection attachment. The serialized actor is the only
producer of new leases; concurrent controls can remove leases but cannot fill a
preflighted slot. A missing lobby or full capacity leaves the invitation unconsumed.
Reconnect uses the existing hashed credential/protocol/identity checks and creates
a new current connection, invalidating the old nonce and remote readiness.

A successful handshake returns a native `FriendReply::Connected` containing the
opaque connection Arc, derived `FriendViewer` and public `FriendLobbyView`.
**Keep the Arc on the server.** Only the viewer/lobby DTOs can enter the wire reply.
The reconnect secret is not returned or journaled by the host. The future client
must save its chosen reconnect credential in the OS store before sending Join;
this dispatcher does not implement that store. A lost join acknowledgement retries
both exact credentials or uses the already-saved reconnect credential. It does not
create another member/seat. A dropped reply can leave a bounded unobserved lease
until reconnect replacement or the normal 90-second expiry.

Every data command revalidates the current connection and member/session/assignment
through the existing actor APIs. View/options/logs are independent authorized
projections, not owner DTOs. Mutation returns only the four-field friend receipt,
using the original durable native input and caller namespace. Exact same-key retry
never applies another choice. Role, deciding seat, own-seat concession and offered
original indices derive from the authoritative actor; guest parameters cannot
select another viewer. Ready still requires the current assignment/connection and
explicit host Start before game data is disclosed. No dispatcher action calls a
model or changes the existing subscription-agent billing route.

### Shared queue, admission and uncertain replies

Owner and friend data requests now share the **same 32-call play queue** through
separate `PlayRequest::Owner` and `PlayRequest::Friend` variants. `FriendClient`
enqueues nonblockingly and returns a nonblocking one-shot `FriendTicket`.
A full queue returns retryable RESOURCE_LIMIT without enqueueing. Closed actors
return OPERATION_CANCELLED. Before execution, the actor rechecks readiness/drain
and obtains the existing immediate FIFO-respecting CPU lease. A busy CPU budget
returns retryable RESOURCE_LIMIT before credentials, projection or native work.
Retain the exact request/key/credentials and use bounded backoff. No automatic
policy answer, concession, AI assignment or paid API fallback is introduced.

Both queue variants own one RAII pending-count guard. Processing, rejection,
queue-full return, receiver loss, dropped replies and unwind release their count
exactly once. This also fixes owner queued-call accounting on receiver loss; the
service cannot be kept draining by an abandoned counter. A timed-out/dropped ticket
is still an uncertain operation if the actor had already accepted it: never invent
a new mutation key or rerun a model to recover the outcome. The dispatcher catches
native panic, clears only the native cache and returns an explicit recovery error.
The journal and membership remain authoritative.

Guest calls execute on the same native actor as owner commands, so host handoffs,
revocation, Start and guest input observe one serialized ordering. The independent
64-call heartbeat/disconnect queue remains outside native CPU admission. These
bounds are queue bounds; they do not establish transport frame sizes or a bound
on arbitrary trusted callers retaining reply objects.

### Startup, idle and shutdown

The control worker now publishes Booting/Running/Stopped lifecycle state. Dropping
its receiver or exiting/unwinding the worker marks Stopped. The native actor has a
separate Booting/Running/Stopped guard and attaches a read-only `FriendActivity`
observer. `FriendClient::is_ready` requires both actors running and no service drain.
Requests during boot return retryable busy; a stopped actor/control worker cancels.
Readiness is checked again on dequeue, so queued handshakes cannot consume a token
after shutdown begins. Local owner play remains available if only friend control
startup fails; future LAN listener startup must require `is_ready()`.

`FriendActivity` reads only bounded in-memory live leases (no Game or database).
The service now resets its idle timer for live friend leases **and queued play
calls**, alongside existing owner connections/jobs. A revoked lease can remain an
idle-count contribution only until its last successful heartbeat's bounded expiry;
it cannot authorize data or moves. Disconnect, expiry and actor drop remove that
contribution. Health processing does not acquire a native CPU slot or reconstruct
an evicted game. This prevents closing the host GUI from idling out a future match
whose friends are still connected.

The native queue receiver now uses a 50 ms drain check rather than waiting forever
on cloned senders. Explicit service shutdown rejects pending calls and drops its
actor even if an external transport retains a `FriendClient` clone. Dropping the
actor invalidates old activity/control handles. Closing a data ticket or socket
still does not End/concede a game; Host End remains the explicit original journaled
abandonment command.

### Remaining delivery gates and evidence scope

Seven service data groups use real runtime credentials and the same dispatch
function as the native worker: full join/ready/view/options/logs/mutation flow,
pre-start privacy, exact choice recovery, startup/control loss, CPU busy before
invite consumption, lost join/reconnect replacement, bounded queue/counter cleanup,
revocation/wrong-session scope, disconnect activity and dequeue-time shutdown.
Two runtime groups cover configured-lobby/capacity preflight and activity lifetime.
The large capacity fixture seeds bounded lease records; it is not a network-load
measurement. Existing membership/projection/event-time journal tests remain required.

No wire decoder, TLS/WebSocket framing, discovery/pairing, OS secret store, remote
GUI or listener lifecycle is delivered here. The next handler must keep one data
request and one heartbeat pending per socket, bind its own connection Arc, enforce
frame/backpressure/client/rate limits, encode only the matching friend DTO, require
successful worker startup, and close/drain its sockets on worker/service loss.
Add actual listener, client-reconnect, native accessibility/performance and
cross-device LAN acceptance before claiming friend play is usable.
