---
type: plan
status: living
tags: [gui, implementation-plan, acceptance, interfaces]
updated: 2026-11-10
---

# Workbench Implementation Guide


## Native profile storage controller and SQLite WAL fix — 2026-11-10

Implemented `kiln-friends/src/profiles{.rs,/session.rs}`: nonsecret SQLite profile
references, bounded roster, checksummed CAS, OS file leases, staged/current/retired
publication, discoverable cleanup and Forget tombstones. `ProfileSession` orders
vault writes/read-back/publication/cleanup on blocking workers. Cancelled native
awaits keep their OS lease until the worker returns. Vault records preserve exact
pending requests and parent lineage; only correlated acknowledgement or definite
nonretryable rejection can release an accepted/uncertain move. Native clients now
have join/reconnect/mutate_published methods requiring the durable current proof.

[[Native Guest Profiles]] is the source/contract entry point, including all APIs,
state transitions, interrupted-write and cleanup recovery, and the ordered next
native actor/Tauri/Join/play screen implementation. The actor, background heartbeat
and guest GUI remain the next required delivery slice. Real Keychain and native/
cross-device acceptance remain open. Do not substitute the memory test store for
production OS credentials or expose lower-level token/owner APIs to the renderer.

Research also identified SQLite's documented WAL-reset corruption race in the old
bundled 3.46.0. Updated to Rusqlite 0.41.1, bundled SQLite 3.54.1; adapted schema,
backup and fallible progress-handler APIs while retaining checked wide-integer
conversions. A regression tests the actual linked SQLite includes the fix. No user
database corruption is claimed; existing apps/services/jobs were not restarted.
A numeric Keychain diagnostic also exposed an adapter request bug: the earlier
Unavailable result masked errSecParam. The corrected adapter binds one default
file Keychain, uses exclusive local add, and preserves scoped read/delete errors;
invalid parameters now report NativeRequestRejected. The corrected no-prompt
probe returns Locked, so real authenticated Keychain CRUD acceptance remains open.
Final current-build checks pass: **382 Rust tests, zero failed, three existing
ignored**, **29 feature-enabled vault/profile groups** (28 overlap the workspace
run plus one macOS status group), **88 actual Svelte/native-bridge workflow groups**
with zero page errors/warnings, and **ten independent service/MCP lifecycle groups**.
Root/all-feature Clippy, schema freshness, formatting and Svelte checks pass.
Relocated package signature/resources/IPC pass. A stopped prior QA workspace was
copied and opened by the new engine: both original jobs, 24 committed evidence
rows, and original artifacts stayed identical, while every source file hash stayed
unchanged. Only the copied service was started/stopped; no model call or simulation
was started by that compatibility check.

Evidence is `2026-11-10-friend-profiles-{workspace-tests,features,dom,service,bundle,
upgrade,keychain}.json` under `docs/11 Research/benchmarks/`. Current distributable
checkpoint (owner/simulation/local Play/LAN host UI; guest GUI still pending):

```sh
open -n "work/packages/Kiln-native-profiles.app"
```

This supersedes earlier package recommendations and includes the bundled SQLite
fix. Existing user apps/services/jobs were left running. Native visual, real
interactive Keychain CRUD, cross-device, guest actor/GUI and remaining M14 gates
are not passed by these local checks.

## Native credential vault and saved Join gate — 2026-11-09

Implemented the immutable native vault and optional macOS Keychain adapter in
`kiln-friends/src/vault{.rs,/macos.rs,/peer.rs}`. Canonical random profile IDs,
exclusive create, bounded exact read-back, strict saved pairing/credentials,
redacted/zeroizing ownership and explicit storage errors precede any SavedPeer.
The native client's `join_saved/reconnect_saved` checks connected root/session
against that proof before transmitting a credential. Approved listener replacement
creates a new record, preserves old credentials and requires the same session.
Read [[Secure LAN Transport#Native immutable credential vault — 2026-11-09 follow-up]]
for exact contracts, official research, lifetime and integration instructions.

Full Rust workspace regression: **365 passed, zero failed, three existing ignored**.
Thirteen feature-enabled vault groups pass (12 overlap the workspace run plus one
macOS status test); all eight real loopback TLS groups pass. Root and feature-
enabled Clippy, formatting and generated-schema freshness pass. Evidence:
`2026-11-09-friend-vault-{workspace-tests,features,keychain}.json` under
`docs/11 Research/benchmarks/`. The first Keychain probe reported Unavailable; the later numeric diagnostic found
an invalid-parameter adapter request. See the current section for the correction.
The corrected no-prompt probe reports Locked; authenticated CRUD acceptance stays
open without plaintext fallback. The vault is not yet wired into a native desktop guest
manager or Join/play screen. The fully QA'd **host GUI** package below remains
the distributable checkpoint and does not claim guest credential UI delivery.

Next implementation: persist native nonsecret profile references before vault
writes; bounded native guest actor with 30-second background health and generation
fences; versioned pending-move records retaining original keys; typed guest bridge
and Join/ready/board/options/log screens. Run real login-session Keychain and two-
machine LAN acceptance before marking guest delivery complete. Root/host keys
remain ephemeral until stable authority is stored and CA/key agreement validated.

## Secure LAN listener/client and host GUI — 2026-11-09

Implemented TLS 1.3 private-root/IP SAN verification, strict typed WebSocket
protocol, per-session sockets and a native Rust client. The shared owner actor
still owns every Game; independent heartbeats use cancellation-safe async oneshot
replies. Room/socket stop cancels queued guest calls before execution. New owner
start/stop/status/invite methods are available through the original bridge/MCP.

Play now has a **Friends on LAN** host panel: reserved remote human seats, readiness,
explicit Start, concrete IP/port, active listener status/stop, full fingerprint and
public connection details. Invitations require explicit reveal and are cleared on
leave/dismiss, with no renderer persistence. Nonsecret host action receipts retain
original bodies/keys across uncertain replies and navigation. Temporary root
identity and changed-pin approval are labeled explicitly. Listener start defaults
to loopback; a LAN host must enter its own concrete interface IP.

Source seams:

1. `kiln-protocol/src/workspace/friend_transport.rs`: separate strict guest envelope,
   redacted secrets, owner request/result DTOs and exact string u64 correlation.
2. `kiln-friends/src/{tls,client}.rs`: TLS configuration, host certificate issuance,
   pinned native WSS client and bounded exchanges.
3. `kiln-service/src/friend_transport{.rs,/peer.rs}`: listener manager and network
   reactor; original native data/control queues remain the only runtime path.
4. Runtime `friends.rs`: room preflight before invitation consumption/reconnect.
5. `ui/src/workbench/components/HostLobby.svelte`: owner host panel, no guest or
   arbitrary network proxy. `Play.svelte` mounts by session to clear private state.

Read [[Secure LAN Transport]] before extending this slice: exact limits, official
research links, ephemeral identity/retry contracts, tests and ordered next work.
**Next:** OS credential storage/read-back before guest Join, native background
heartbeat/connection manager, guest board/options/log GUI and stable stored host
authority. No plaintext file fallback. Real two-machine LAN, hidden-information
acceptance and native graphics/accessibility/load gates remain open; M14 is active.

Full Rust workspace: **352 passed, zero failed, three existing ignored**. Root
and native Clippy, native two buffer tests, generated schemas, format and Svelte
checks pass. The actual Svelte/native bridge workflow passes **88 groups**, including
reserved seats/readiness, lost listener acknowledgement, stale Stop, and private
invitation reveal/dismiss. No page errors or Svelte warnings. The independent
service lifecycle and relocated package checks are recorded with final GUI evidence
in `2026-11-09-friend-lan-{workspace-tests,dom,service,bundle}.json` under
`docs/11 Research/benchmarks/`. These do not establish native pixels, VoiceOver,
zoom, latency, two-machine privacy or OS credential-store acceptance.

Latest package after final QA:

```sh
open -n "work/packages/Kiln-lan-host-final.app"
```

## Shared native friend data dispatcher — 2026-11-09

Friend Join/Reconnect/Lobby/View/Options/Logs/Ready/Mutate now use typed server-side
commands on the same 32-call native queue as owner operations. Guest commands cannot
contain an owner Request. Server-created connection Arcs stay outside serialization;
only authorized friend DTOs and mutation receipts can become eventual wire results.
Control worker/actor readiness gates admission and is rechecked before execution.

Source seams:

1. `kiln-service/src/friend_data.rs`: typed command/reply/client/ticket, lifecycle
   guards, CPU admission, panic/recovery and explicit actor method mapping.
2. Service `unix.rs`: separate owner/friend queue variants, shared RAII pending
   counters, one native actor, drain checks and idle accounting for live friends.
3. `friend_controls.rs`: explicit Booting/Running/Stopped state; receiver loss
   cannot leave a ready-looking gateway. No new friend method is advertised.
4. Runtime `friends.rs::join_connected_friend`: verified configured-lobby and
   capacity preflight before invitation consumption. `lobby.rs::FriendActivity`
   observes in-memory lease lifetime without native cache recovery or SQLite I/O.

Read [[Workbench Play Sessions#Shared native friend data dispatcher — 2026-11-09]]
for every command, authority boundary, limit, lost-reply and lifecycle contract.
Seven new service data groups and two runtime groups cover the new path. Full
workspace: **340 passed, zero failed, three existing ignored**. The rebuilt engine
passes **84 actual Svelte/Rust bridge workflow groups**, no page errors/Svelte
warnings including teardown, plus **10 independent service/MCP lifecycle groups**.
The latter check racing autostart, independent observers, original-choice seeks,
MCP disconnect survival, exact artifact export recovery, restart/frozen-input resume
and cancellation. Root/native Clippy, two native buffer tests, schema freshness,
Svelte check and formatting pass. No real providers were called.

Evidence: `2026-11-09-friend-data-{workspace-tests,dom,service,bundle}.json` under
`docs/11 Research/benchmarks/`. Relocated bundle signatures/resources/autostart and
real IPC pass. The GUI/service runs are owner regression evidence; the seven guest
fixtures use the actual dispatch function with real runtime credentials, not a
remote socket or friend GUI. Latest local package:

```sh
open -n "work/packages/Kiln-friend-routing.app"
```

Next: paired TLS and
bounded friend framing/client lifecycle, OS reconnect-secret storage and actual
host/join UI, followed by native/cross-device/privacy/load acceptance. The shared
runtime still rejects automatic paid policy fallback.

## Independent heartbeat/disconnect controls — 2026-11-09

The native actor now shares only bounded ephemeral presence with a separate
read-only control worker. Heartbeat/disconnect processing does not require a CPU
slot or native Game recovery, including when the native actor cache is empty.
Prepared ownership handoffs invalidate old health handles before native recovery;
ordinary prepared choices remain unsettled until the original actor recovers them.

Source seams:

1. `sessions/friends/lobby/controls.rs`: READ_ONLY/query-only SQLite handle,
   consistent metadata snapshot and bounded prepared-intent inspection; no Game,
   policy, journal write, join, readiness or projection authority.
2. `sessions/friends/lobby.rs`: short shared presence mutex, copied view/start
   lease checks, atomic Ready nonce check and expiry. `Sessions::drop` invalidates
   all surviving controls; cache eviction preserves connection health.
3. `kiln-service/src/friend_controls.rs`: independent 64-call typed nonblocking
   queue, nonblocking one-shot tickets, heartbeat/disconnect-only replies and
   service/actor shutdown. `unix.rs` starts it alongside the one native actor.
   No friend listener or JSON method is registered.

Read [[Workbench Play Sessions#Independent heartbeat/disconnect control worker — 2026-11-09]]
for exact authority/linearization, bounds, failure and lifetime behavior. Nine runtime
and three real service-worker fixture groups cover the new path. Full workspace:
**331 passed, zero failed, three existing ignored**. The frozen engine passes all
**84 actual Svelte/Rust bridge workflow groups**, no page errors/Svelte warnings
including teardown. Root/native Clippy, two native buffer tests, schema freshness,
Svelte check and formatting pass. No real providers were called. Evidence:
`2026-11-09-friend-controls-{workspace-tests,dom,bundle}.json` under
`docs/11 Research/benchmarks/`. Relocated signatures/resources/autostart/IPC pass.
The unchanged native release bridge rebuilt to the same SHA-256 as the prior
verified owner-lobby bridge; the GUI regression uses the new engine.

Latest local package:

```sh
open -n "work/packages/Kiln-friend-controls.app"
```

Next: serialized friend join/reconnect/data
commands on the original actor, successful-control-start/idle accounting, then paired
TLS, OS credential storage and host/join UI. Broad privacy/load, native graphics and
cross-device LAN acceptance still gate delivery.

## Owner lobby service and immediate worker admission — 2026-11-09

The local service/desktop/MCP now understand `sessions.lobby.host` and
`sessions.lobby.view`, explicitly advertised as local owner capabilities. Both run
on the existing bounded play actor. No friend listener or host/join screen is
advertised. The earlier library-only checkpoint below is superseded by this adapter.

`kiln-runtime/src/scheduler.rs::WorkerBudget::try_acquire` admits an interactive CPU
operation only if capacity is available and no FIFO waiter is ahead. It never
queues or bypasses a larger pending simulation. `kiln-service/src/unix.rs::admit_play`
uses it before any actor/policy/journal work and returns retryable busy immediately.
This prevents a bulk worker lease from holding the play actor waiting indefinitely.
It does not guarantee UI latency or heartbeat delivery; native recovery and an
admitted operation still run serially. Friend controls need their own typed worker
path and saturation tests before LAN delivery.

Source seams: strict methods/result in protocol `workspace/mod.rs`; all three play
routing sites, handler and capability list in service `unix.rs`; typed desktop
commands in `ui/src/workbench/api.ts`; managed MCP instructions in `managed.rs`.
Read [[Workbench Play Sessions#Owner lobby service integration — 2026-11-09]] for
exact busy/idempotency semantics and the next transport/control integration gates.

Final full workspace: **319 Rust tests passed**, zero failed, three existing ignored.
New checks cover immediate admission bounds/no tickets, FIFO fairness, busy/draining
service guards and strict owner method registration. The frozen debug engine passes
**84 actual Svelte/Rust bridge workflow groups**, no page errors or Svelte warnings
including teardown. New real owner RPC checks cover lobby creation, pre-start
rejection, explicit start, exact same-key recovery, safe metadata and abandonment
without native choices. Root/native Clippy, two native buffer tests, schema freshness,
Svelte check/build and formatting pass. No real providers were called.

The live-log fixture now pauses at a committed prefix, subscribes to the next
uncommitted game and resumes. It no longer assumes game 100 will begin within a
fixed throughput window. Failed attempts remain recorded: a startup deadline, the
original game-100 fixture race, and a sandbox socket denial. Final GUI QA ran with
local socket permission; these checks do not establish load/startup latency.

Evidence: `2026-11-09-owner-lobby-{workspace-tests,dom,bundle}.json` under
`docs/11 Research/benchmarks/`. Relocated package signatures/resources/real IPC pass,
including all owner lobby/admission capabilities. Latest package:

```sh
open -n "work/packages/Kiln-owner-lobby.app"
```

Next: typed server-held connection/control dispatch that can process heartbeats
independently of bulk CPU admission, then TLS pairing, OS secrets and actual
host/join screens. Native graphics/accessibility/load and cross-device gates remain.
Earlier dated sections describe their original checkpoints.


## Host lobby and connection lifecycle — 2026-11-09

The opt-in friend lobby now has durable owner Open/Ready/Start commands, exact
session/lobby revision checks and idempotent receipts. Start requires every current
seat ready and remote humans connected. Local readiness binds to assignment revision;
remote readiness additionally binds to the current ephemeral connection. The host's
explicit End remains abandonment with no invented winner.

Implementation seams:

1. `kiln-protocol/src/workspace/friends.rs`: strict host/readiness payloads and a
   small public lobby DTO; generated schemas/TypeScript. Neither method is a
   workspace Request, and no service capability advertises remote play.
2. `sessions/friends/lobby.rs`: independent versioned/checksummed lobby tables and
   atomic host receipts, admission bounds, metadata projections, opaque connection
   ownership, heartbeat/expiry/replacement and connection-bound reads/mutations.
3. `sessions.rs`: mutation gate before native apply or policy execution. Before
   Start only host handoff/end are allowed. After Start a missing remote human
   blocks only choices requiring that controller. No concession, AI or paid fallback
   is generated. Original prepared-input recovery still replays accepted actions.
4. `friends/projection.rs` and `friends/logs/query.rs`: game/options/history withheld
   before Start. Owner inspection remains trusted. Hosted friend writes must use
   the current connection handle; old principal-only mutation calls are rejected.

Read [[Workbench Play Sessions#Host lobby and connection lifecycle foundation — 2026-11-09]]
for the complete implementation contract, 90-second monotonic leases/30-second future
heartbeat, fixed remote roster, limits, all DTO fields, paused/end semantics and
future dispatcher entry points. Existing members may reconnect to an ended match
for permitted reads and exact lost-reply recovery; fresh ended-match moves fail.
The state is derived separately from the original native game/event index domain.

Ten new lobby groups pass, covering gating, readiness, replacement/stale disconnect,
expiry/revocation/spectators, handoff, restart, idempotency, bounded admission,
corruption/version rejection (including independently missing enrollment/head rows)
and completed-concession receipt recovery. One protocol
group checks strict scope fields and rejects accidental owner method registration.
Final full workspace: **314 passed, zero failed, three existing ignored**. The
rebuilt engine passes **82 actual Svelte/Rust bridge workflow groups**, no page
errors or Svelte warnings including teardown. Root/native warnings-denied Clippy,
two native buffer tests, schema freshness, Svelte check/build and formatting pass.
Evidence: `2026-11-09-friend-lobby-{workspace-tests,dom,bundle}.json` under
`docs/11 Research/benchmarks/`. Relocated bundle signatures/resources/real IPC pass.
These are local regression/package results, not friend networking or graphics proof.

Latest package (run from repository root):

```sh
open -n "work/packages/Kiln-lobby-lifecycle.app"
```

No LAN listener, TLS, host/join UI or OS secret storage is delivered by this boundary.
Those remain the next integration tasks, followed by native and cross-device acceptance.

## Durable audience logs and local Play preview — 2026-11-09

The session actor now captures and journals immutable public/per-seat text in the
same FULL/WAL transactions as setup and accepted input completion. Recovery checks
original choices against the stored audience batches; it never asks a policy to
recreate an answer. Independent checksums, bounded admission and explicit projection
failure preserve the game while refusing incomplete-looking history.

`Sessions::logs_friend` authenticates membership on every query, derives visibility
and the private-history floor, and returns bounded pages with HMAC-protected finite
snapshot cursors. It is a library API; no remote dispatcher or network capability is
advertised. Private seat history begins after join; earlier history remains public.
See [[Workbench Play Sessions#Durable audience logs and local event preview — 2026-11-09]]
for schema, recovery, corruption, cursor, scanner and resource-limit contracts.

Local Play now uses the durable event-time seat preview (latest up to 100 rows,
256 KiB encoded-entry budget plus array wrapper), rather than reformatting older
native events using current knowledge. The additive `sessions.view:temporal_events_v1`
capability identifies this behavior. A visible history failure preserves the board
and choices, and Retry events performs a read only. Concealment hides history/errors.

Evidence: **303 Rust tests passed**, zero failed, three existing ignored; **82 actual
Svelte/Rust bridge workflow groups passed**, no page errors or Svelte warnings.
Ten journal test groups cover actual native hidden draws, join floors, revocation,
snapshot/filter/member cursor binding, prepare/apply crash recovery, admission,
corruption, schema version, handoff and byte/row scanner bounds. Seeded large-table
fixtures demonstrate query bounds, not native huge-game throughput. The DOM run
injects/restores an actual isolated SQLite projection failure and verifies visible
error, usable choices and read-only recovery. Runs refresh stability remains covered.
Root/native Clippy, two native buffer tests, Svelte checks/build and schema freshness
pass. No real provider calls were made.

Checked-in evidence: `2026-11-09-friend-logs-{workspace-tests,dom,bundle}.json` under
`docs/11 Research/benchmarks/`. The relocated ad-hoc-signed package passes manifest,
resource, engine discovery, autostart and real IPC checks, including the temporal
preview capability. Launch the new package from the repository root:

```sh
open -n "work/packages/Kiln-seat-event-logs.app"
```

Native pixels/VoiceOver/zoom and cross-device acceptance remain outstanding. Next:
lobby/readiness/disconnect lifecycle, then paired TLS, host/join UI and OS credential
storage. Full historical privacy, performance/load and other M14 gates remain open.
Earlier dated sections below describe the implementation at those checkpoints.

## Native event-time capture producer — 2026-11-08

W11 now has `kiln-engine::temporal`, an opt-in event-time text producer for the
pending projected session journal. It captures public/per-seat rows at native
emission, before later card knowledge can change them. There is no friend log
RPC, durable projected journal or network listener in this checkpoint.

Source seams: `temporal.rs` owns bounded host batches, audience selection, current
visibility, selected-card knowledge, public source-name retention and clone isolation;
`Game::log_with_visibility` calls it before native trigger/raw logging. Zone changes
save pre-detach visibility. `Game::new_with_temporal_capture` covers initial events;
normal constructors remain disabled. `exile_all` uses `fx_move_with` to mark face-down
exile before its zone change is emitted. The same shared description formatter is
used with authorized name resolution for other native event text.

Capture batches deliberately do not implement serialization, because they contain
all seats' private text. The future actor must persist privately and emit only a
separate authorized per-audience DTO. Emission indexes are a new domain, not legacy
raw event cursors. Overflow is explicit and never returns complete-looking partial
history. Capture cannot undo an already accepted choice; journal integration must
record projection failure independently while preserving original input recovery.

Evidence: **292 workspace Rust tests**, zero failed, three existing ignored; twelve
capture fixtures check actual native face-down spell resolution, immutable knowledge,
selected/control/shuffle visibility, setup, old generations, active-source pruning,
clone isolation, row/text guards and equal native hashes/raw events/choices with and
without capture. Final targeted tests/all-target warnings-denied Clippy also cover
removing automatic serialization from the host capture types. Format/whitespace
checks pass. Summary: `docs/11 Research/benchmarks/2026-11-08-temporal-capture-workspace-tests.json`.
The rebuilt engine also passes all **80 actual Svelte/Rust bridge workflow groups**,
zero page errors/Svelte warnings including teardown. Summary:
`docs/11 Research/benchmarks/2026-11-08-temporal-capture-dom.json`. This retains owner
Runs refresh/local play/report/replay/navigation/export behavior; no friend GUI,
native graphics, all-card privacy, latency/RSS or cross-device claim follows here.

Read [[Workbench Play Sessions#Event-time capture foundation — 2026-11-08]] for
API semantics, all bounds, index domain, overflow/clone behavior and exact remaining
integration tasks. The next chunk is the durable session audience journal, original-
choice recovery and bounded membership-scoped queries; follow with lobby/readiness,
TLS, host/join UI, OS secrets and LAN/native acceptance. Existing owner/subscription-
agent billing routes remain unchanged; tests use no real providers.

## Participant/public live projection — 2026-11-08

W11 now has explicit live participant/spectator DTOs and authorized options on
the existing Rust session actor. `view_friend`/`options_friend` revalidate the
connection principal and derive the seat internally. They never convert/redact
an owner response. This remains an unexposed library boundary: no friend listener,
workspace method, Hello capability, lobby or new GUI package is enabled.

Implementation seams:

1. `kiln-protocol/src/workspace/friends.rs`: strict view/options parameters and
   independently constructed view/player/object/zone/target/stack/outcome types.
   Generated schemas/TS include exact wide integer types. Requests cannot select
   seat, viewer, role, assignment, source run or credentials.
2. `kiln-engine/src/view.rs`: explicit `is_object_public`/`public_object` exclude
   hand/library and face-down exile independently of any seat's choice. Native
   `visible_library_top` follows own/controlled-player permission. `PlayerView`
   labels redact hidden/dead object names/IDs; owner labels stay unchanged.
   Ordinary public/whole-hand visibility is checked before private search scans.
3. `sessions/friends/projection.rs`: explicit public/seat construction with a
   4096-object guard, private hands/known-top names only under native permission,
   current authorized running decision only, top-first stack occurrences and
   structured visibility-checked combat/attachment/stack targets. Hidden targets
   are `unavailable`, never Debug strings. Public outcomes do not copy host text.
4. One independent OS-random key per member is persisted in
   `friend_projection_keys` (same FULL/WAL journal). It is unrelated to the
   client-known reconnect secret/hash. Cached `ring 0.17.14` HMAC-SHA256 generates
   viewer/session/generation-scoped object handles and revision/occurrence-scoped
   stack handles. Current authorized maps translate input filters; native IDs,
   other-viewer handles and stale revisions cannot select private references.
   No per-revision reference journal or unbounded cache is added.
5. Option/context/payment references are rewritten through that same map while
   native labels, original indices, exact numbers and scanner/page bounds remain.
   Reads/filters/reconnects never invoke a policy or consume a choice. A first
   read can persist the member key; it never changes game/session revision.

Evidence: final full workspace regression **280 passed, zero failed, three existing
ignored** with approved localhost fixture permissions, no real provider calls.
Twelve new projection groups include actual native private-search, face-down-exile,
repeated stack ability and known-top flows; real SQLite session read/filter/
reconnect/revocation checks; hidden-ID/owner-metadata absence; generation/stale/
cross-viewer rejection; and bounds/corrupt-key failure. Three native visibility/
label groups prove seat-zero private choices cannot authorize spectators and
hidden/dead targets are not named. Strict friend request/schema checks pass.
Root all-target Clippy with warnings denied, Svelte check, format, generated
freshness and whitespace checks pass. The rebuilt engine also passes the existing
**80 actual Svelte/Rust IPC workflow groups**, with zero errors/warnings, including
Runs refresh, local play, report/replay/navigation and export regressions.

Summaries: `docs/11 Research/benchmarks/2026-11-08-friend-projection-{workspace-tests,dom}.json`.
Read [[Workbench Play Sessions#Participant and public live views — 2026-11-08]]
and [[Workbench Runtime Contract#Friend live-view payloads — 2026-11-08]] for the
precise fields, algorithms, scope and remaining gates. This is not a complete
all-card/format privacy audit, native visual acceptance or friend network demo.

Next W11 work: temporal participant/public log projection that records knowledge
at the represented boundary; lobby/readiness/disconnect/handoff rules; paired
bounded TLS WebSocket transport and rate limiting; host/join UI plus OS credential
storage; and real cross-device LAN/reconnect/privacy/native evidence. Do not
reuse owner events, owner trace or replay setup for participant history. Local
owner preview and subscription terminal-agent billing paths remain unchanged.

## Friend credential and seat-mutation foundation — 2026-11-08

W11 now has an unexposed Rust foundation for host-issued invitations,
client-generated reconnect credentials, durable single-use join, revocation,
current assignment checks and authenticated seat-only mutations. It shares the
existing FULL/WAL session database and serialized actor. No listener, owner RPC,
GUI capability or provider/billing path is enabled by this checkpoint.

Source seams:

- `kiln-runtime/src/sessions/friends.rs`: `FriendToken` uses 32 OS-random verifier
  bytes, strict bounded parsing, redacted Debug, domain-separated SHA-256 storage
  and fixed-size `subtle` comparison. `FriendPrincipal` fields are private.
- `Sessions::open` initializes independently versioned friend tables; unknown
  friend versions fail before friend schema changes. `invite_friend` validates
  current Human assignment, active session, admission limits and a 900-second
  host-clock expiry. Expired invitation rows are reclaimed at admission.
- `join_friend` validates protocol/full engine identity and atomically consumes
  an invitation into one membership. The client saves its reconnect credential
  before joining; both exact credentials recover an uncertain join without raw
  tokens stored in host idempotency responses. A unique index serializes seat
  occupancy. Public join/reconnect take no caller-supplied seat or role.
- `authorize_friend` rechecks durable membership/revocation and current assignment
  on every operation. A cached principal grants nothing alone. Handoff invalidates
  old members and invitations even when the controller remains Human.
- `mutate_friend` derives seat/assignment from membership, permits only choose or
  own-seat concede, then uses the original prepared-input journal and durable
  caller/key deduplication. Authorization precedes receipt recovery, so revoked
  principals cannot retrieve prior successes. It returns a four-field receipt,
  never the owner `PlaySession`, setup/source, trace or replay.
- `kiln-protocol/src/workspace/friends.rs` and generated friend mutation/receipt
  schemas/TypeScript describe these strict payloads without registering a
  workspace method. `Concede {}` is intentionally an empty struct: internally
  tagged Serde unit variants can otherwise ignore extra fields. A regression
  check rejects a caller-supplied seat on concession.

Targeted evidence: 13 real Rust/SQLite credential tests and all 12 workspace
protocol tests pass. The credential suite covers actual simultaneous connections,
expiry boundary, wrong token kinds/verifiers, lost join replies, persisted
revocation, cached principal rejection, wrong workspace/session/decider,
assignment invalidation, occupied-seat races, bounded admission, raw-secret
absence from database/WAL, unknown schema versions, full identity checks,
prepared-choice restart recovery, exactly-once receipt recovery and independent
own-seat concession. Root Clippy with warnings denied, Svelte check and generated
artifacts pass. The final approved full workspace regression passes **264 tests**,
zero failed, three existing ignored. Initial sandbox attempts failed only because
existing canned-provider fixtures could not bind localhost; the final run uses
approved local permissions and makes no real provider calls. Summary:
`docs/11 Research/benchmarks/2026-11-08-friend-credentials-workspace-tests.json`.

Read [[Workbench Play Sessions#Durable friend credentials foundation — 2026-11-08]]
for the algorithm, API sequencing, exact limits, host-clock assumption and remaining
requirements. Primary-source implementation research is in
[[../11 Research/Visual Workbench Design Research#2026-11-08 friend credential implementation research]].

The initial participant/public live view/options slice is now implemented; see
the newer checkpoint above. Temporal projected logs and their privacy acceptance
remain. Follow with lobby/readiness/disconnect behavior,
paired TLS WebSocket framing/rate limits, host invitation UI and client OS secret
storage, then real cross-device LAN/reconnect/privacy evidence. The existing owner
view contains source setup/deck metadata and unaudited historical text/stack
references; do not expose it through a network whitelist. Internet relay remains
deferred. This foundation is source-level and has no new GUI package; the prior
`Kiln-play-choices.app` remains the packaged local-play checkpoint.

## Structured local play choices — 2026-11-08

The owner service now advertises `sessions.options:presentation_v1`. Native
Rust decisions project prompts, action groups, visible object/player/stack
references, exact numeric values and bounded complete payment plans. The GUI
adds group filtering and board **Legal choices** controls that focus the relevant
original-index options. Existing labels and explicit choice submission remain.
A single legal option still waits for the human. Owner seat concession is available
with confirmation outside the current decision, including while concealed.

Implementation seams, in order for follow-up work:

1. `kiln-protocol/src/workspace/sessions.rs` defines additive optional context,
   presentation, priority-seat and filter fields. The context is boxed to bound
   the response enum size. Regenerate schemas/TypeScript with the existing exporter.
2. `kiln-engine/src/view.rs` exposes read-only authorized remaining manual cost
   and whole-hand visibility. Own and controlled hands use the native visibility
   rule; a private search does not expose an unrelated whole hand.
3. `kiln-runtime/src/sessions/presentation.rs` maps all 29 native decision kinds.
   It emits only authorized visible references, omits library object identities,
   resolves repeated stack ability occurrences and caps payment detail at 16
   sources. Larger plans retain the full original label and omit partial detail.
4. `sessions.rs` validates revision/assignment/decision before filtering; pages
   retain original indices and unfiltered total. Search/group/reference combine;
   exact numeric lookup bypasses text search. Existing scan/page bounds remain.
5. `ChoiceOptions.svelte` renders the original submit button plus presentation;
   `choice-presentation.ts` formats only. `Play.svelte` owns paging, reference/group
   filters, revision/query invalidation, concealment and receipt guards. No rules,
   casting, payment or target selection is inferred from a card name in the GUI.
6. `BoardCard.svelte`/`BoardZones.svelte` expose optional read-only filter actions;
   replay callers retain their existing behavior. Old services retain the generic
   option path through capability gating.

Read [[Workbench Play Sessions#Structured choice presentation — 2026-11-08]]
and [[Workbench Runtime Contract#Owner choice presentation capability — 2026-11-08]]
for the complete wire, privacy, cursor and implementation contract.

Evidence: **250 Rust workspace tests**, zero failed, three existing ignored;
**80 actual Svelte/Rust IPC workflow groups**, no DOM errors or Svelte warnings;
**10 presentation fixture groups** and **10 release CLI/service lifecycle groups**.
Both desktop tests, root/native Clippy with warnings denied, Svelte check/build,
format, generated-schema and whitespace checks passed. Rust fixtures exercise all
29 native variants; this is projection coverage, not 29 full real-game walkthroughs.
The integration suite checks group/reference intersections, original indices,
revision invalidation and authorized views. GUI/service QA verifies explicit
single-option choice, late-filter rejection, card filtering/focus without casting,
concealment and confirmed non-deciding-seat concession. The same pass retains the
Runs refresh stability, replay, report, navigation and artifact-export regressions.
No paid provider calls were made. Billing and terminal-agent routes are unchanged.

Evidence summaries: `docs/11 Research/benchmarks/2026-11-08-play-choices-{workspace-tests,dom,fixtures,service,bundle}.json`.
The desktop package is `work/packages/Kiln-play-choices.app`. Bundle verification
checks signing, embedded resources and relocated real IPC/capability discovery;
it does not measure graphical layout. Native layout, VoiceOver, 200% zoom,
real-game coverage of complex variants, spatial combat/target presentation,
other platforms and authenticated LAN friend transport remain open release gates.
The owner service is not a friend listener. Do not expose owner endpoints to LAN.

## Durable owner original-artifact exports — 2026-11-08

The shared Rust service now implements `artifacts.export` for a complete committed
run snapshot or one complete original game. Optional portable frozen inputs and
ready whole-run reports are copied with exact original bytes, source job/revision
and checksummed streaming inventory. GUI review/confirmation, saved request
receipts, progress, recovery and cancellation are implemented. `kiln jobs export`
and managed MCP use the same durable journal; polling/cancellation use the existing
operation commands. There are no policy/model calls or API billing changes.

Implementation seams:

- `workspace/exports.rs`: strict typed owner scope, selection, operation/result and
  versioned completion manifest; generated request/response/manifest schemas/TS.
- `Registry::export_snapshot`: one read transaction pins reviewed job/global ledger
  high-water; no full-run count in the service actor. `committed_game_at` prevents
  selecting a game beyond that snapshot.
- `artifact_export.rs`: WAL/FULL durable caller/key digest, snapshot, progress and
  prepared-result journal. A unique indexed running status caps admission to one.
- `artifact_export/copy.rs`: bounded 64 KiB copies, original verification/copy
  checksums, reserve/cancellation checks, report locking, portable inputs, relative
  inventory and no-replace completion marker. Existing original retention is kept.
- Service: dedicated export thread, durable operation routing, cooperative drain,
  report-rebuild exclusion and reconnect-safe idempotency; no simulation lease.
- `ArtifactExport.svelte`: revision/count review, explicit owner acknowledgement,
  request persistence before send, immutable same-body recovery, progress/cancel,
  late-acknowledgement guards and protection for newer saved receipts.

Read [[Workbench Runtime Contract#Durable owner artifact exports — 2026-11-08]]
for the exact wire body, output layout, resource bounds, failure/restart semantics
and terminal examples. Read [[Workbench Screens and Interactions#Implemented original artifact export controls — 2026-11-08]]
for UI state ownership. `export.json` is the final completion marker;
`inventory.jsonl` contains one relative path/digest per payload file. The service
preserves interrupted crash remnants and never restarts copying into an existing
destination. Recovery reconciles published success with the durable prepared
result; it is not a startup full-file corruption audit.

Evidence: **241 Rust workspace tests**, zero failed, three existing ignored;
**74 actual Svelte/Rust IPC groups**, zero DOM errors or Svelte warnings;
**10 release CLI/service lifecycle groups**, including same-key export status after
a real service restart; both desktop tests; Svelte check/build, root/native Clippy,
format, generated-schema and whitespace checks passed. Runtime fixtures exercise
detailed/compact byte identity, fixed snapshot despite later commits, checksum
inventory/counts, changed-body rejection, pre-copy cancellation, persisted cancel
flags, interrupted output preservation and recovered completion. The runtime
export tests were rerun after the final 16 MiB completion-metadata guard. DOM
checks audit every copied file of the one-game and 54-game exports, recover a lost
reply, leave late replies off newer screens, and cancel a real bulk copy without
changing observations. Release CLI tests audit every file and recover across an
actual service restart. Repeat QA also fixed a closed-view report-poll read and
waits for a final chart before asserting final exported counts.
Summaries: `docs/11 Research/benchmarks/2026-11-08-artifact-export-{workspace-tests,dom-final,service,bundle,seed}.json`.

Current limits are explicit (64 GiB/file, 1 TiB payload, 4096-byte inventory rows,
16 MiB completion metadata); per-game verifier/record memory remains separate.
The rebuilt `work/packages/Kiln-artifact-exports.app` passed ad-hoc signature,
resource manifest, relocated service/IPC and required export-capability checks.
The actual portable spec in the 54-game export also retains the raw max-u64 seed.
Originals currently receive a verification read and a copy/hash read. Native
visual/zoom/VoiceOver acceptance, very large export RSS/throughput/disk-pressure,
real process kills at every export publication boundary and broader filesystem/
platform races remain unpassed. No such gate is inferred from local tests.
Filtered/seat/public bundles, export history without a saved receipt, native
location pickers, standalone full-export verification/import/restore and archive
packaging remain separate work. Authenticated LAN friends and richer play/form
controls remain open; the milestone/overall goal is not complete.


## Displayed chart JSON/CSV/SVG exports — 2026-11-08

The chart panel now exports its exact returned snapshot as JSON, CSV or standalone
SVG. JSON pins `kiln-chart-export/1`, owner scope, source filters/revision and
frozen engine/card-data identity. CSV preserves exact counter bytes and point
filters; formula-like text is neutralized. SVG includes units/sample sizes,
confidence intervals/method, exclusions, completeness and version/filter captions,
with exact source JSON in escaped metadata. No statistics are recomputed and no
runtime/artifact/provider access is added. Signed paired effects also display
percentage points correctly in the on-screen chart; null estimates remain absent.

Evidence: **10 pure export groups** and **70 actual Svelte/Rust IPC DOM groups**
passed, zero DOM errors. Cases include max-u64 counters, multiline quoted CSV,
XML/element injection attempts, negative paired effects/unresolved intervals,
empty/unavailable charts, absent estimates, all eight chart IDs, the 2,000-mark
SVG limit and actual downloaded Blob contents from a real-service chart. Svelte
check/build pass. Summaries:
`docs/11 Research/benchmarks/2026-11-08-chart-export-{values-final,dom-final,bundle}.json`.
The rebuilt `work/packages/Kiln-chart-exports.app` also passed ad-hoc signature,
resource manifest and relocated real service/IPC checks.
The preceding navigation checkpoint records the 238-test Rust suite and nine
release service lifecycle groups; this export slice changes no Rust behavior.

See [[Workbench Logs and Reports#Implemented chart downloads — 2026-11-08]] for
format/limits. Native download handling, exported SVG typography, new control
layout/VoiceOver/zoom and the full scoped artifact export pipeline remain open.
This implements displayed-chart export, not full-run/replay/public projection
bundles. Existing page-only exports remain explicitly labelled.


## Internal routes and history restoration — 2026-11-08

The desktop preview now has internal hash routes for run/game/session identity,
queue/library filters, selected run/tool tabs and replay/log controls. Back and
Forward restore saved page cursors, filters and scroll; replay restoration is
paused and play sessions reopen concealed. Top-bar Copy view link and Workspace
settings → Open a saved view expose links without a native address bar. Links
bind the workspace UUID and never execute mutations. Filesystem paths, credentials, raw
draft source, hands and owner trace text are excluded from history snapshots.
Read [[Workbench Screens and Interactions#Implemented internal view navigation — 2026-11-08]]
for exact paths, fields, bounds, state ownership and implementation seams.

`games.get` is a strict owner query for one committed GameKey. It uses the indexed
primary key and verifies authoritative commit hash/key; missing originals,
index catch-up, corrupted rows and 4 MiB row limits fail explicitly. This avoids
scanning preceding pages when restoring a game link. Older services must advertise
`games.get` before direct links are used; table navigation remains available.
No original artifact, game rule, metric, provider or billing behavior is changed.

QA also exposed a replay-worker cancellation/reopen race. Admission now labels
only temporary worker contention retryable; the viewer waits in 100 ms increments
for at most two seconds, cancelling the retry when its view/seek is superseded.
Capacity/draining failures remain explicit and no accepted operation is repeated.

Evidence: **238 Rust workspace tests passed**, zero failed, three existing ignored
entries; **69 real Svelte/Rust IPC DOM groups**, **13 route/history checks**, **nine
release service lifecycle groups**, both desktop tests, generated schemas, Svelte
check/build, Rust/native builds, warnings-denied root/native Clippy, formatting
and whitespace checks passed. The initial sandboxed full-suite rerun could not
bind canned localhost sockets; the permitted rerun passed with no real provider
calls. Tests cover malformed/oversized indexed rows, exact wide keys, second-page
restoration, delayed game responses, wrong workspace, copied/opened links,
concealed session history and temporary replay contention. Summaries:
`docs/11 Research/benchmarks/2026-11-08-navigation-{workspace-tests,dom,routes,service,bundle}.json`.

`work/packages/Kiln-navigation.app` passed ad-hoc signature/resource verification
and real service autostart/IPC from outside the checkout. New top-bar controls
still need login-session visual/VoiceOver/zoom acceptance; Terminal-03 screenshots
are the earlier visual baseline. Named deck/draft/judge routes, multi-draft
storage, external OS deep links, complete scoped artifact exports, richer choice/
form controls, authenticated LAN delivery and remaining performance/platform
gates are open. This checkpoint supersedes earlier statements that all stable
navigation is missing; it does not mark the whole milestone complete.

## Exact log-step filters and replay step navigation — 2026-11-08

This supersedes the prior playback checkpoint's missing step-navigation item.
`logs.page` now accepts optional `step`, an exact recorded step name. It combines
with category, kind, text and global-turn bounds on the Rust/SQLite query worker.
The filter reads the existing indexed row JSON; no original artifact, persisted
index schema, game rule, metric or policy is changed. Game/turn indexes still
narrow the query; no dedicated step expression index or new performance pass is
claimed. Existing query deadlines/cancellation and 256-byte text limits apply.

Absent `step` is omitted on the wire and in cursor hashing, retaining unfiltered
request encoding. A supplied step participates in the cursor filter identity;
reusing a cursor with a different step returns `CURSOR_EXPIRED`. The service
advertises `logs.page:step_filter`. The GUI only displays/sends these controls
when advertised; the CLI refuses `--step` against a service without it. Restart
an older workspace service after its work drains and reconnect the GUI to enable
this capability. Do not stop active jobs merely to upgrade the UI.

The log viewer has Log step; replay navigation has Replay step alongside Global
turn. Recorded engine names are sent unchanged, such as `PrecombatMain`; visible
labels add spacing. Navigation finds the first original decision in the selected
turn/step, then uses its saved choice offset. Missing decisions keep the board
and explain the missing record. Editing the selected step invalidates a pending
navigation query. Raw owner CLI/MCP calls can filter arbitrary recorded step names
within the text bound; the GUI lists current engine steps plus setup.

Evidence: **236 Rust workspace tests passed**, zero failed, three existing ignored
entries; **60 DOM/real Rust IPC groups passed**, zero DOM errors; **9 release CLI/
service lifecycle groups passed**; both desktop tests passed. The new runtime
regression uses synthetic original games in detailed and compact retention and
checks exact rows/counts, complete filtered pagination, turn combination, cursor
rejection, empty results and byte limits. Protocol tests check legacy omission.
The service smoke uses actual `kiln jobs logs --step` pages and cursor errors.
Svelte check (zero diagnostics), frontend/engine/native release builds, full
warnings-denied Clippy, format, generated-schema and whitespace checks pass.
Summaries: `docs/11 Research/benchmarks/2026-11-08-step-{workspace-tests,dom,service}.json`.
The rebuilt `work/packages/Kiln-steps.app` also passed signature/resource checks
and real IPC/service autostart from outside the checkout; summary:
`2026-11-08-step-bundle.json`. Both root and native Clippy pass with warnings denied.

`desktop.cjs` now exercises the step control and captures its resulting board on
its next login-session renderer run. That new visual pass is pending; prior
Terminal-03 screenshots remain baseline evidence. LAN/friend authorization,
stable routes, richer choice/form controls, scoped exports and remaining memory/
performance/platform acceptance are still open. No provider calls or automatic
API billing fallback were introduced.

## Replay playback and indexed turn navigation — 2026-11-07

W08 now has explicit Play/Pause replay and 1/2/4-choice-per-second speed choices.
These select saved original-choice boundaries through the existing Rust replay
operations. There is one request per active playback loop; the next timer is
scheduled only after its seek completes. Speed denotes a minimum delay after
loading, not a guaranteed native frame/seek rate. No policy, live choice or model
is invoked. End-of-recording and errors stop playback.

Pause invalidates both its timer and an outstanding automatic seek. Even an
acknowledgement arriving after Pause is discarded and its operation cancelled.
A playback generation prevents a retired loop from stopping a newly resumed
loop. Manual seeks, boundary editing, inspection, view destruction and hidden
windows stop playback. Manual seeks still await cancellation of an already known
operation. An unfinished read never optimistically changes the displayed board.

Global turn lookup queries the existing log index for its first recorded decision
and seeks that exact original offset. It does not scan renderer log pages or run
another game. Missing turns retain the displayed board and give an explicit
message. Separate query generations prevent an old turn lookup from overwriting
a new input/manual seek. Step-specific navigation remains unimplemented.

Evidence: **57 DOM/real Rust IPC groups passed**, zero DOM errors; Svelte check
has zero errors/warnings; Vite and the native release host build. Tests cover
speed rescheduling, held paused boundaries, delayed acknowledgements, immediate
pause/resume, hidden-document pause, recording end, indexed turn lookup, absent
turns and superseded lookup replies. Completed-game counts remain unchanged.
Summary: `docs/11 Research/benchmarks/2026-11-07-playback-dom.json`.
Both desktop buffer tests passed after the rebuild. The new
`work/packages/Kiln-playback.app` passed resource/signature and relocated real-IPC
checks; summary: `2026-11-07-playback-bundle.json`. Relaunch the workbench window
to load its new embedded frontend.

The real-browser retry failed before page creation with bootstrap error 141;
`2026-11-07-playback-renderer-attempt.json` records that limitation.

The existing Terminal-03 screenshot review (96 images / 24 baseline screen states)
is successful and supersedes earlier blanket rendering-blocker statements below;
see [[Workbench GUI QA 2026-11-07]]. New playback controls require a new screenshot
pass. `desktop.cjs` now includes paused playback and turn-jump checks/capture for
that next run; no new screenshot pass is inferred from DOM checks.

## Keyboard command navigation — 2026-11-06 continuation

The workbench now exposes Search commands in the top bar and Cmd/Ctrl+K. Commands
reuse existing navigation and read-only queue refresh; unavailable service
capabilities disable their commands. No command automatically submits a run,
chooses a game option or changes model billing. Search, Arrow Up/Down and Enter
work without a pointer. Tab stays in the dialog, Escape closes only that dialog,
and focus returns to its original connected control (or the main landmark).
The opener is captured before setting the background inert; repeated shortcut
keydown events do not toggle the dialog repeatedly. There is no global Space
or Enter game action. Cmd/Ctrl+S in the experiment editor invokes the same draft
save as its visible button, reports success/failure, and keeps editor focus.

Evidence: **45 DOM/real Rust IPC workflow groups passed**, zero DOM errors;
**20 pure editor round-trip checks passed**; Svelte check has zero errors/warnings.
The command tests exercise keyboard filtering, arrow focus, Tab containment,
Escape restoration, visible opener/Enter navigation and draft saving. Summary:
`docs/11 Research/benchmarks/2026-11-06-keyboard-dom.json`. These DOM checks do not
establish native screen-reader, zoom, paint, or performance acceptance. Existing
234-test Rust and two-test desktop evidence is retained from the preceding
backend/socket verification; this chunk changes frontend and test/docs only.

The rebuilt `work/packages/Kiln-editor.app` passed signature/resource checks and
real IPC/service startup from outside the checkout; summary:
`docs/11 Research/benchmarks/2026-11-06-editor-bundle.json`. Both native desktop
buffer tests also passed after rebuilding. Relaunch the desktop window to load
its new embedded assets.

Sources: `ui/src/workbench/components/CommandMenu.svelte`, shell commands in
`Workbench.svelte`, editor document helper and draft lifecycle in
`ExperimentBuilder.svelte`, `tools/workbench-smoke/{dom,experiment-document}.cjs`.
Next incomplete areas remain richer form/deck/choice controls, stable routes,
scoped full-artifact exports, measured/native acceptance and authenticated LAN
friend delivery; none is marked complete by adding these shortcuts.

## Experiment editor document round trips — 2026-11-06 continuation

The previous form/raw toggle could reuse stale raw text and discard raw edits
when returning to the form. The editor now parses one document, decodes all
supported form fields before changing any state, and patches only controls that
changed. It retains per-deck pilots, search budgets, seating, metrics, outputs,
limits, original deck/variant IDs and unrepresented fields. Unknown fields remain
available for authoritative Rust diagnostics. An unchanged document is returned
byte for byte; edited YAML may be reformatted. Wide integers are parsed as
BigInt and written as numeric YAML scalars, never rounded through JS Number.

The current simple form still has one/two inline deck rows and at most one
variant of the first deck. Additional seats, file-backed decks, multiple variants,
unsupported shapes and aliases stay in the raw editor with an explanation. No
conversion failure partially updates the form. Advanced default pilot settings
are preserved until the user explicitly chooses a different default pilot.
Drafts retain the backing document through navigation and are saved after a
300 ms debounce, with a final flush when leaving and a visible quota/storage
failure. Save draft is also an explicit action. Validation and immutable
submission remain service-owned, with no API-pilot billing fallback.

Late preparation results are ignored after navigation; editing while validation
runs invalidates that result. A closed editor cannot clear a pending submission
receipt or invoke navigation when its acknowledgement arrives later. The DOM
suite deliberately delays both validation and accepted submission replies.

Evidence: **20 pure document checks passed** and **41 DOM/real Rust IPC groups
passed**, zero DOM errors; Svelte check has zero errors/warnings. Vite builds a
106.87 kB workbench chunk (35.16 kB gzip) and a separately loaded 99.74 kB document
editor chunk (31.45 kB gzip). These are artifact sizes, not native timing/RSS.
Retained summaries: `2026-11-06-editor-{roundtrip,dom}.json` under the research
benchmarks directory. The YAML dependency is pinned to 2.9.1 with lockfile
integrity. Registry DNS required the existing registry-only CONNECT helper; TLS
verification remained enabled and no system settings were changed.

Parser/API research: [yaml document editing and integer options](https://eemeli.org/yaml/).
Native paint/accessibility and LAN friend delivery remain separate unpassed gates.

## Refresh defect and expanded QA — 2026-11-06

The runs-list poll shared the manual loading state, changing the Refresh label,
width and enabled state every 2.5 seconds. Background requests now leave the
button idle; manual refresh keeps a stable label and joins an identical in-flight
request. Newer workspace/filter requests supersede old responses and errors.
Rows are keyed by run identity. List failures retain the saved view and recover
on a successful poll without clearing unrelated connection/form errors.

Run-detail refresh now fetches current job status, retains game/report/progress
and card/pilot cursors, and preserves an expanded same-query chart. Changed chart
queries clear the old chart. Report/progress replies have independent generation
guards; game paging disables navigation while loading. Expired cursors explicitly
restart their own pager rather than presenting first-page rows as page two.

The expanded 54-game DOM scenario exposed macOS accepted sockets inheriting the
listener's nonblocking flag. A response exceeding the socket buffer could be
truncated with `WouldBlock`. Connection workers now explicitly clear that flag
and retain bounded read/write timeouts; the listener remains nonblocking. A new
multi-megabyte-frame test delays its reader to exercise socket backpressure.

Observed verification: **234 root tests passed**, zero failed, three existing
ignored entries; **2 desktop tests passed**; **37 DOM groups passed**, no DOM
errors; **8 real service lifecycle groups passed**; Svelte checks had zero
errors/warnings; Vite and both release executables built. Service Clippy with
warnings denied, formatting and whitespace checks passed. The new
`work/packages/Kiln-qa.app` passed content/signature checks and actual IPC
from outside the checkout. Summaries are
`docs/11 Research/benchmarks/2026-11-06-refresh-{workspace-tests,dom,service,bundle}.json`.

DOM regression coverage includes quiet button attributes/node/focus, a delayed
poll without duplicate requests, manual joining, outage recovery, stale errors
following a filter change, exact 50+4 game pages and cursor preservation, job
status refresh, expanded chart preservation, and all previous play/tools/log
workflows. Local play additionally invalidates delayed private trace/option/view
replies when concealing a hand, switching sessions or closing the screen. Pending
action receipts lock session navigation, recovery reopens the receipt's session,
and destroyed views cannot erase receipts when creation/mutation replies arrive
late. A delayed accepted creation is recovered with the original session ID,
and first-page controls make older setup/session pages reversible. Closing a
replay before its seek acknowledgement arrives now cancels that late operation;
the DOM suite deliberately delays that reply and checks the actual cancel RPC.

This does **not** prove pixels, accessibility, native timing, or LAN
friend play. Browser launch in this tool session still fails macOS bootstrap
registration (141); System Events fails -10827 even outside the sandbox. The user
reports the real window is open. CoreGraphics window enumeration also returns zero
visible windows inside and outside the sandbox. Its idle service was cooperatively
restarted on the rebuilt engine; the window needs relaunching to load the new embedded assets.

## Current implementation checkpoint — 2026-11-06 desktop continuation

This checkpoint supersedes earlier statements below that native dependencies
could not be downloaded or that production screens had not begun. Earlier dated
notes remain as historical evidence. The user explicitly directed continuing
implementation after the failed download/graphics attempts; W00b acceptance has
**not** been inferred from that authorization or from DOM checks.

- Resolved registry downloads with `tools/network/cargo-resolver.py`: direct DNS
  plus a temporary allowlisted CONNECT tunnel, without TLS bypass/system edits.
- Built Tauri 2.12.5 desktop and measurement hosts, tauri-build 2.7.4 and eframe
  0.37.0 in release mode; independent lockfiles are retained artifacts.
- W07/W08 screens now use real typed service calls: workspace/decks/experiments,
  frozen validation, exact seeds, persisted drafts and uncertain receipts, shared
  lifecycle controls, saved charts/tables and original-choice logs/replay. Native
  selected-game live logs now have a bounded pull bridge with explicit expiry.
- W09 owner tools now include card text/actual coverage, isolated scenario judge
  command sequences with source versions, content-addressed immutable Rhai
  publication, dry-run experiment preparation, counted reference imports and
  installed engine/card-data identity. Compilation is never called runtime proof.
- W10 local owner session actors now use a separate FULL/WAL SQLite journal.
  Prepared concrete indices precede engine apply; response/revision commit
  precedes acknowledgement. Recovery replays recorded inputs, never policies.
  Legal options are paged/searched with original indices and exact numeric resolution. Controller handoff increments
  assignment revision. UI supports explicit human choices, Rust-pilot continuation,
  external local agents, hand concealment, pause/resume/concede/abandon.
- Local play begins from the first frozen configuration of an existing run; the
  current GUI requires one committed game to discover its seat count. Policy
  automation uses deterministic fresh per-boundary streams, distinct from bulk
  pilot streams. It does not claim bulk statistical equivalence or agent fairness.
- User selected LAN/direct hosting first for friends. No network friend listener
  is enabled by the owner-only play APIs. Do not expose these APIs remotely.

Evidence: Svelte checks pass with zero diagnostics; Vite production assets build;
standalone desktop release builds; local play recovery/idempotency/handoff,
immutable policy, judge branch and reference-denominator regressions pass. Native
live-buffer overflow/oversized-row checks pass. Expanded DOM checks call the actual Rust IPC boundary and service;
retain their final observed results separately, without relabelling them screenshots.

Graphical launch remains blocked by this tool session's macOS bootstrap registration
(error 141, Reentrancy avoided; LaunchServices launch also fails). Browser/native
paint, keyboard-only/screen-reader, native latency/RSS and cross-device LAN evidence
remain unverified. Do not mark W00b or full W07–W11 acceptance complete from builds
or synthetic fixtures. The implementation is reviewable through source and real
service/DOM integration while that environment-specific graphics failure persists.

### Final observed verification for this continuation

- **233 root workspace tests passed**, zero failed; three existing ignored entries
  (two subprocess crash helpers exercised by their parent tests, one diagnostic).
  Localhost canned-provider mocks required socket permission; no real provider ran.
- **2 native desktop buffer tests passed** for slow-window overflow and oversized
  rows. Root and desktop release Clippy with `-D warnings`, formatting, generated
  schema checks and `git diff --check` passed.
- Svelte check: **zero errors/warnings**. Vite release frontend builds with 139
  modules; the actual workbench chunk is about 102.4 kB before gzip / 33.8 kB gzip.
  These are artifact sizes, not native latency or total-process RSS measurements.
- Final DOM/native-bridge workflow passed all 24 groups, including real service
  autostart, exact seeds, draft/lost-reply recovery, saved originals/replay, local
  play/pilots, judge/policy/reference/data tools, provisional in-flight rows and
  stale-workspace rejection. No DOM errors were reported. HTML snapshots are not
  screenshots or screen-reader evidence.
- Final service lifecycle smoke passed its eight groups against the current engine:
  racing starts, detach/MCP lifetime, typed errors, paging/charts/progress/replay,
  pause/restart/frozen resume/cancel and portable input export/verification.
- `tools/package-macos.py` produced `work/packages/Kiln.app`. Its manifest,
  ad-hoc signatures, sibling engine, bundled resources, service startup and typed
  IPC were verified from outside the checkout. Code-signature generated files and
  the signed main executable are checked through the bundle envelope, avoiding a
  circular content hash inside a sealed manifest.
- LaunchServices still returns `-10827 kLSNoExecutableErr` from this tool session,
  even though the executable is present, arm64, executable and signature-checked.
  Direct graphical processes also failed macOS bootstrap registration earlier.
  A final `launchctl asuser 501` attempt also failed with `141: Reentrancy
  avoided` while obtaining the user context. The graphical acceptance failure
  is retained, not called a working window.

Retained summaries: `2026-11-06-desktop-{workspace-tests,dom,service,bundle}.json`
under `docs/11 Research/benchmarks/`. No real provider calls, credential scraping,
external messages, commits or system DNS changes were performed.

Source map: `ui/desktop/src/{main,bridge,follow,stdio}.rs`, `ui/src/workbench/`,
`crates/kiln-runtime/src/{sessions,tools}.rs`, protocol `workspace/{sessions,tools}`,
`tools/workbench-ui`, and `tools/workbench-smoke/{dom,desktop}.cjs`.


## Start here

Implementation began 2026-11-03 at the user's request. The workspace protocol, durable registry, original game bundles and local managed executor are implemented. The independent Unix service/client/CLI/MCP slice and desktop/local-play/tool screens are implemented; graphical, performance and platform acceptance remain pending. Core macOS service, lifecycle and statistical-equivalence scenarios now have local evidence recorded below. Take one task below at a time. Do not infer permission to run paid provider evaluations from a GUI task.

Reading order:

1. [[Visual Workbench Plan]] for product scope and subscription requirements.
2. [[Visual Workbench Design Research]] for observed code gaps and evidence.
3. The contract linked to the selected task below.
4. Actual source symbols listed for that task; older design sketches are not a substitute for source inspection.

The detailed runtime/log/screen/play contracts govern new M14 behavior. Existing formats and accepted ADRs govern existing behavior. ADR-0016 is accepted for architecture; its desktop performance gate remains pending. Any future implementation that changes an accepted contract must record its supersession first. Unresolved decisions are listed at the end; use the stated defaults for everything else.

## Current handoff

| Task | Status | Evidence / remaining work |
|---|---|---|
| W00a architecture | Complete | ADR-0016 accepted; Tauri/Svelte baseline and shared runtime boundary adopted |
| W00b toolkit measurement | Pending acceptance | Both release hosts compile; tool-session graphical bootstrap failure prevents native measurements. User directed proceeding with implementation; no performance pass inferred |
| W01 initial typed protocol | Complete | `kiln-protocol::workspace`, separate JSON Schemas, generated `ui/src/lib/protocol/workspace.ts`, strict/exact-value tests. Later task methods/views are added when implemented |
| W02 workspace/registry | Foundation complete; later schema acceptance pending | OS-held lock, canonical identities, frozen inputs, transactional dedup/revisions, backup/recovery; initial fake-executor checks. Schema 5 adds restore-aware transition identities; schema 4 operational checkpoints and standalone frozen-input export/verification implemented; migration/backup/restore-branch regression checks pass; broader process/platform acceptance remains |
| W03 original evidence | Implemented, initial checks passed | `experiment::capture`, `play_captured`, `runtime::artifacts`; original-choice replay, detailed/compact capture, segmented zstd, checksummed atomic publication, separate failure attempts, schema-v2 reconciliation |
| W04 managed executor | Implemented, behavioral acceptance pending | Workspace-owned FIFO leases, bounded Rayon pools, frozen-input preparation, build/data checks, cooperative control, incremental evidence adoption, reports from saved records, synchronous local CLI. FIFO/capacity, same-run exclusion, pause/restart/resume/cancel, report failure/retry and all-mode report equivalence now pass local checks; broader failure/load scenarios remain |
| W05 service/client/adapters | Unix implementation expanded; acceptance pending | `kiln-service`, engine-independent `kiln-client`, async validation, schema-v3 pinned tokens, job paging, service/jobs/sim-submit CLI, managed MCP forwarding/setup. Trusted CLI/MCP autostart, reconnect and bounded owner job subscriptions implemented. macOS racing starts, detached CLI/MCP lifetime and restart evidence pass; Windows pipes, other platforms and broader load cases remain pending |
| W06 query foundation | In progress | Rebuildable SQLite game/log index, streaming readers, owner-only paged report/card/deck statistics, indexed outcome/turn/deck-rate/seat-rate and final saved-summary charts, cancellable preparation/recovery/index/report work and original-choice seek/read queries, provisional logs and selected pending-write timer implemented; engine/report memory, performance and behavioral/authorization evidence remain |
| W07 desktop workflow | Implemented preview | Real Tauri/Svelte workspace/deck/experiment/queue screens; actual service/DOM workflow and uncertain-reply recovery pass; native accessibility/paint acceptance pending |
| W08 reports/log/replay | Implemented preview | Saved statistics/graphs/tables/drilldowns and original-choice replay/log pages; expanded DOM workflow passes; scoped full-artifact/chart exports and native measurements remain |
| W09 owner tools | Implemented preview | Card coverage, judge source branches, immutable policies/dry-run review, counted reference import/comparison and installed data; scenario/policy/reference regressions pass |
| W10 local owner play | Implemented preview | Durable actor, prepared-choice recovery, paged/searched/numeric legal options, hot-seat/AI/external-agent controls and owner traces; full remote privacy/specialized controls/session branching remain |
| W11 friends | LAN/direct target selected | TLS/pairing, seat-scoped authenticated transport/lobby/reconnect and cross-device evidence remain; no network listener enabled |
| W12 packaging/optional embedding | Local macOS bundle implemented | Separate engine/resources, local ad-hoc signatures and manifest; no publisher notarization/updater or live provider validation |

Use `cargo run --offline -p kiln-mtg -- workspace init --workspace PATH --json` to create/reopen metadata without a card DB. This does not launch a service. Generate schemas/declarations with `cargo run -p kiln-protocol --example export_workspace`; use `-- --check` to check committed output. Run targeted foundation checks with `cargo test -p kiln-protocol -p kiln-runtime`.

### Current memory implementation map

This is source status, not a passed RSS/performance gate. Later checkpoints supersede earlier implementation details.

| Area | Current path | Remaining growth / acceptance |
|---|---|---|
| Original decisions/replay output | Streamed decision file, bounded replay envelope and digest, row-wise replay serialization | Setup and current engine state remain resident; synthetic detailed/compact original/replay equivalence passes |
| Replay seek input | Choices/concessions spill to disposable SQLite; annotations discarded after validation; decision rows streamed | Reconstructed engine history and selected Game remain resident; seek from setup, no checkpoint cache |
| Event payloads/index | Bounded payload segments; index rows written/read one segment at a time, offsets capped at 1,024 | Full manifest checksum dictionary remains resident |
| Selected pending writes | One lazy timer; existing ≤1 MiB buffer shared with capture; weak registrations and private compressed scratch copy | Synchronized selected filesystem I/O can delay its producer; ≤250 ms latency/throughput acceptance unmeasured |
| Engine history | Default executor buffers it; explicit library opt-in releases acknowledged prefixes at boundaries | Synthetic archive equivalence passes; release measurements show a speed/RSS tradeoff; full capture/visibility gates pending; a resolution may burst beyond the trigger |
| Fact objects | Managed historical associations use disposable disk storage | Current pool/card summaries and game state remain resident; synthetic all-metric archival equivalence passes; broader content cases remain |
| Run recovery/resume | Controlled streaming audit stages keys in SQLite TEMP storage; resume uses ledger membership | Final atomic audit/insert can still be large; cancellation behavior/performance unmeasured |
| Job/game/log list reads | Shared ≤4 MiB raw JSON/key selection; per-row decode; fixed row maxima | Current SQLite row, decoded DTO and transport buffers remain; oversized individual rows error; byte/count paging regression checks pass; large-corpus RSS pending |
| Startup/migration metadata | Shared keyset pages ≤128/~1 MiB; migration parses one frozen input; service startup discards changed-job list | One oversized row/lookahead and one decoded input may exceed budget; full transaction/scan time unmeasured; compatibility recovery still collects |
| Report staging/publication | Pages committed ledger rows, orders records on disk and streams JSONL/file copies | One bundle/record plus fixed pages/cache; all-four-mode managed/legacy report equality passes on synthetic inputs |
| Report table queries | Exact saved fields; two workers; card selection retains ≤page_size+1 candidates | Full ≤32 MiB report/frozen input parsed per request; largest deck's duplicate-name set remains resident |
| Managed report statistics | One compact configuration record vector; streamed card/policy/decision-kind folds; disk-backed paired base lookup; packed paired outcomes; shared seeded summaries | One configuration, output results, high-cardinality distributions and ordered packed pairs still grow; no memory gate passed |
| Opening-hand report counting | One verified record/hand at a time; exact category/feature counts | Configured features, categories and final outputs remain resident; synthetic legacy equality passes, RSS pending |
| Legacy standalone report statistics | Line-wise I/O; shared card fold, counters and adaptive distributions | Still loads complete record/configuration corpus; high-cardinality fallback and paired data grow |
| Desktop | Frontend dependencies pinned; fixture check/build pass | Native dependencies unavailable; hosts unbuilt/unmeasured; W07 gated |

### W01/W02 validation record (2026-11-03)

- `cargo test --offline -p kiln-protocol -p kiln-runtime -p kiln-mtg`: 26 tests passed. The ignored subprocess helper is executed by the abrupt-exit parent test; it is not an untested recovery path.
- `cargo clippy --offline --workspace --all-targets -- -D warnings` and `cargo fmt --all --check`: passed.
- Workspace schema/TypeScript regeneration check and Node syntax check of the generated declarations: passed. A full frontend TypeScript project has not been created yet.
- Ran `kiln workspace init` twice against the same temporary workspace: stable identity and successful reopen, no card data/model authentication required. CLI help exposes the new command.
- Tested on macOS with the repository's Rust 1.99.1 toolchain. Windows/Linux execution and all GUI performance/accessibility measurements remain pending.
- Crates.io DNS was unavailable even after network approval; the foundation uses locally cached `rusqlite 0.32.1` with bundled SQLite, recorded in Cargo.lock. No existing dependency versions were upgraded.

### W03 implementation and validation record (2026-11-03)

- Original capture stores setup, successful choices/concessions, decision annotations, engine events and explicit setup/choice rejection failures during the actual game. `Replay::walk` reads saved choices without constructing a policy. Detailed and compact paths retain the same engine logging flag, preserving state hashes.
- `cargo test --offline -p kiln-runtime -p kiln-protocol`: passed, including bundle round trips, multi-segment bounds, malformed/symlink evidence, conflicting publication, missing/corrupt indexed evidence, abrupt exits before/after publication/indexing and opening-hand schema migration. Subprocess helpers are invoked by parent tests.
- `cargo test --offline -p kiln-sim --lib`: 20 passed. `cargo test --offline -p kiln-sim --test golden`: passed. Workspace Clippy with all targets passed at this checkpoint.
- These checks precede the W04 executor/incremental-adoption edits; they do not establish W04 behavioral acceptance or measured throughput.

### W04 implementation handoff (2026-11-03)

The synchronous Rust API is `ManagedExecutor::{submit,resume,execute}` with `RunControl`. Submission copies referenced decks/scripts into the transactional `InputSnapshot`, rejects nested paid API policies, prepares the experiment, and freezes the actual engine/build/DB/pool identity. Preparation converts frozen deck files to text and compiles scripts from temporary content-addressed paths under `.kiln`; original source files are not reopened on execution/resume. `build.rs` fingerprints repository crate sources/manifests, Cargo.lock, compiler identity, target/profile and Rust flags. A different fingerprint blocks resume; this is intentionally conservative and can reject a rebuild after unrelated crate source changes.

`Workspace` owns one `WorkerBudget`, with a default of cores minus one (minimum one) and explicit `open_with_worker_budget` override. FIFO whole-job leases cover pools of exactly `worker_slots`; there is one execution lock per run. Tasks are enumerated lazily and at most one game per reserved slot enters a batch. Pause drains that batch. Cancel checks between engine decisions and discards an uncommitted batch when observed at its boundary. Already published bundles remain evidence. Requests made directly in the registry are observed at queue/batch boundaries; the W05 service now forwards cancellation to the active `RunControl` for decision-level cancellation (behavioral checks pending). Long search/policy calls remain a cancellation latency bound.

Recovery reconciles published evidence before scheduling, skips committed keys, and incrementally adopts each newly published batch without rescanning the whole run per batch. Explicit owner startup calls `recover_interrupted` once, never once per concurrent job. Complete runs build legacy JSON/Markdown/optional CSV reports in a private staging directory from saved records, then atomically replace individual projections; report readiness is acknowledged separately. Report failure preserves completed games and can be retried by executing the complete job again. Managed replay uses `ArtifactStore::replay`; legacy inspection/rerun helpers are not the managed history path.

Local commands (headless; synchronous ownership, no background service):

```bash
cargo run --offline -p kiln-mtg -- workspace run /path/to/spec.yaml \
  --workspace /path/to/project --request-id experiment-001 --workers 2 --json
cargo run --offline -p kiln-mtg -- workspace resume RUN_UUID \
  --workspace /path/to/project --json
```

Both accept existing `--db`/`--cache` flags. Choose workers within the workspace budget. Reuse the submission key/body after uncertain submission; a stopped run requires explicit resume. Progress is written to stderr; `--json` writes the final Job to stdout. Process termination leaves durable committed bundles; the next owner marks active jobs interrupted. Closing this synchronous CLI terminates its execution; independent client/service lifetime arrives in W05. No Claude/Codex process is launched and no model API key is required or consumed by this runner.

W04 compilation/lint checks use `cargo check --offline --workspace` and `cargo clippy --offline --workspace -- -D warnings`. Dedicated scheduler/control/restart/report-equivalence tests and actual CLI execution have not been performed for W04. Before marking W04 complete, validate FIFO starvation/cancel behavior and simultaneous leases, same-run exclusion, pause/drain/resume, cancellation without partial observations, resume after publication-before-index crash, source-edit isolation, changed-build refusal, report retry, and report equality against equivalent deterministic legacy fixtures. Preserve the W03 fault checks after the incremental-adoption refactor.

Remaining delivery work: W04/W05 behavioral acceptance and remaining transport/lifecycle capabilities; W06 memory/archive migration, permission projection, paged logs/queries, live flush and disk reserve admission; W00b measurement before W07 desktop. `workspace-run.json`/portable input exports and linked parent metadata remain planned; frozen input authority currently resides in SQLite. There is no job-list UI or playable window. No provider billing integration or performance claim follows from compilation.

### W05 initial service/client handoff (2026-11-03)

Implemented source map:

| Area | Implementation |
|---|---|
| Discovery/framing/client | `kiln-client/src/{lib,local,unix}.rs`; engine-independent. The service reuses its small framing/peer-auth helpers |
| Service owner/dispatcher | `kiln-service/src/unix.rs`, hosted by hidden `kiln service serve`; owns Workspace, immutable DB/library, active controls and preparation operations |
| Protocol | `workspace/service.rs`, added strict request methods and generated service discovery schema/TS |
| CLI | `kiln-mtg/src/service.rs`; sim submission in `sim.rs`; synchronous `workspace run/resume` retained |
| MCP | `kiln-mcp/src/managed.rs`; one typed `kiln_workspace_call` forwarding tool; legacy toolset remains the default |

The service publishes private `.kiln/service.json` atomically while holding the workspace OS lock. Unix sockets live under private `/tmp/kiln-UID/`, with a hashed workspace prefix and service epoch in their short filename. Both endpoints check same-user peer credentials using safe `nix` APIs (`getpeereid` on macOS; socket credentials on Linux). The handshake pins workspace ID/protocol/epoch. A stale descriptor/PID grants no ownership. The initial implementation has been compiled on macOS only; Linux is implemented but unexercised, and Windows named pipes are not implemented. No TCP listener exists.

Connections and command queues are bounded (32 connections, 64 queued commands, 8 MiB frames). Reads/writes use timeouts, partial EOF is rejected, and frame assembly checks elapsed time between bounded reads. Idle connections can be closed after 10 seconds; callers reconnect and retry an uncertain mutation with the same key/body. Client disconnect only drops its transport; dispatcher threads own execution independently. An explicit stop rejects new submissions/resumes, requests pause/drain for admitted jobs, then releases ownership after active jobs/preparation finish. Idle exit is five minutes with no clients, preparation, active jobs or runnable queue. Process behavior is implemented but not yet demonstrated.

`specs.validate` immediately returns a preparation operation; `operations.get` polls it. Only one preparation worker is admitted at once, with at most 64 operation records retained for ten minutes. Spec text is carried as a string, preserving existing spec integer encoding. Preparation snapshots input contents and compiles scripts outside the command actor. Schema v3 persists `validation_tokens(token,caller,expires,request,input_hash)`; unique `(caller,input_hash)` retains the same token for identical frozen content/build/profile, so CLI revalidation can repeat the exact submission body. Revalidation renews its ten-minute expiry. Expired copied payloads are cleared at startup/every minute, preserving the small handle mapping for stable retries. An acknowledged submission checks deduplication before token expiry. New submissions check token owner/expiry/hash/profile/current identity/worker capacity. Job name length is limited to 256 bytes for the managed path.

`jobs.list` returns pages of 1–500 jobs at a fixed transition revision, ordered by opaque run ID; changing filters/workspace/revision invalidates the cursor. Caller identity is the OS-authenticated local owner, never the supplied client name. Service mutations preserve explicit expected revisions and idempotency keys; active control flags follow current durable intent so a retried old cancel cannot cancel a newly resumed running job. Resume is temporarily busy until the previous executor has finished draining.

Example workflow (use an existing local card DB, or `--db`/`--cache` on service start):

```bash
cargo run --offline -p kiln-mtg -- service start --workspace /path/to/project --worker-budget 4 --json
cargo run --offline -p kiln-mtg -- sim submit /path/to/spec.yaml \
  --workspace /path/to/project --request-id experiment-001 --workers 2 --json
cargo run --offline -p kiln-mtg -- jobs status RUN_UUID --workspace /path/to/project --json
cargo run --offline -p kiln-mtg -- jobs pause RUN_UUID --workspace /path/to/project \
  --expected-revision 7 --request-id pause-001 --json
cargo run --offline -p kiln-mtg -- jobs resume RUN_UUID --workspace /path/to/project \
  --expected-revision 9 --request-id resume-001 --json
cargo run --offline -p kiln-mtg -- mcp setup --managed --workdir /path/to/project
cargo run --offline -p kiln-mtg -- service stop --workspace /path/to/project --json
```

Revision values above are illustrative; use the revision returned by the latest status. Start is explicit in this slice. CLI start detaches the same installed `kiln` executable with argument arrays and redirected stdio, waits up to ten seconds for discovery/handshake and records diagnostics in private `.kiln/service.log`. Competing starts resolve through the owner lock. No shell interpolation or imported executable path is used. DB paths are resolved before detaching; loading bundled card definitions still uses existing repository resource discovery, so installed packaging outside a checkout remains a separate W12 requirement.

Managed MCP setup prints exact absolute command/argument arrays and workspace-bound JSON config. `mcp serve --managed --workdir PATH` connects to an already running service before serving stdio, without loading a DB or creating its own jobs/pools. The managed tool accepts strict workspace Request DTOs, handles its connection handshake automatically and excludes hello/service.stop from agent calls. It exposes the actual initial subset, not the legacy import/inspect/live toolset. `--managed` and `--live` conflict. Managed mode defaults to the current directory; direct mode keeps the existing repository `work/` default. The agent supplies its own reasoning/account; Kiln neither authenticates to a model nor measures the terminal agent's subscription quota. AI control of individual play choices remains the later session task.

Build/static checks passed: `cargo build --offline -p kiln-mtg`, `cargo check --offline --workspace`, `cargo clippy --offline --workspace -- -D warnings`, formatting and diff whitespace checks; generated protocol schemas/TS refreshed and exporter `--check` passed. No new tests were added or run for this slice. The existing v1 migration fixture was adjusted to remove the v3 token table when constructing a v1 database. Actual service startup/submission, two-client concurrency, MCP disconnect survival, racing starts, abrupt exit recovery, malformed/truncated frames, peer/workspace/major rejection, token expiry/refresh/dedup and paging/control races still require behavioral validation. Earlier W03 test results do not cover these edits.

W05 remains incomplete: automatic client autostart/reconnect and subscription snapshots/cursors/backpressure are absent; current clients poll. The initial operation API supports preparation polling, not operation cancellation. Per-client/seat projections, paged artifact queries, report retry through the service and log/chart APIs are W06/later; raw host bundles are never sent through this transport. GUI/platform measurements remain pending. API policies remain rejected, with no paid fallback.

### Ongoing W05 reliability / W06 query work (2026-11-03)

This section supersedes the earlier initial-slice limitations where stated. `kiln-client::ServiceLauncher` accepts a trusted installed executable/argument array, never executable paths from discovery/imported artifacts. CLI `sim submit` and managed MCP startup can launch the known Kiln service when local transport is unavailable; peer/workspace/protocol failures do not trigger a replacement. Launcher children are reaped separately and stdio goes to a private launch log. Explicit service start remains available. Read/durable job requests reconnect with bounded backoff and resend their exact body; preparation, handshake, stop and subscriptions are not blindly replayed. Reconnect never launches a replacement service after an intentional stop.

`events.subscribe/unsubscribe` now provides independent **workspace-owner job** snapshots/notifications over dedicated connections. Snapshot registration and subsequent transition queries prevent a snapshot-to-registration gap; reconnect takes a fresh snapshot instead of replaying stale user commands. Cursors bind workspace, owner, topic and service epoch. Progress is coalesced to 4 Hz, with actor lifecycle changes allowed immediately. Each observer has at most 1,024 queued notifications / 4 MiB; overflow yields `CURSOR_EXPIRED` and closes only that observer. Incremental frame assembly preserves partial reads while enforcing byte/deadline limits. `kiln-client::Subscription` polls/reconnects without owning jobs; dropping it releases its connection. Managed MCP continues using short polling calls rather than exposing a persistent stream through a single tool invocation.

W06 source: `runtime::queries::QueryIndex`, `workspace::queries` DTOs, service background analysis/index workers. `.kiln/index.sqlite` schema v3 is rebuildable, owner-only derived data; original bundles/registry remain authoritative. `games.list` pages exact summary rows in numeric game-index/config-ID order; `logs.page` pages interleaved original decision/engine projections, with structured category/kind/turn filters and literal text search. Page sizes are 1–500; cursors bind filters, viewer and index revision/commit. Seeds, counts, offsets and revisions remain decimal strings. Compact retention exposes decisions and `events: not_stored`; it does not regenerate a policy. Engine log text initially preserves structured event debug descriptions/IDs; a complete card-name/causal presentation index remains pending.

Derived indexing is asynchronous and separate from game publication. Two background index workers, bounded coalesced run IDs and persisted evidence-rowid checkpoints avoid rescanning old artifacts every batch. Catch-up fetches at most 128 evidence keys at once, verifies original checksums/ledger hash, streams decision lines and event segments, and commits each game's derived rows atomically. A crash before advancing the checkpoint rechecks the same immutable key. Indexing failure does not alter committed evidence or simulation counters. `indexes.ensure` returns building/ready/failed status and supports explicit retry. Query reads use two separate workers, bounded pages and SQLite execution deadlines so large searches do not occupy the control actor. The index may lag the run: game pages return optional exact indexed/committed counts and completeness, charts are labelled preliminary, and already-indexed logs remain readable. A committed game whose logs are not yet indexed returns a readiness error. Partial index totals are never labelled final.

Only `AnalysisViewer::WorkspaceOwner` is implemented. No seat/public DTO, remote connection or raw host payload export is exposed. Search/count happens only in this owner index; future seat projections must use separate authorized query/index paths and must not reuse owner text. Cached queries assume immutable published artifacts; continuous file-bit-rot auditing remains distinct from verification at indexing and execution recovery.

This work remains in progress. Compilation/lint checks are being performed; no new tests are added/run. W04/W05 behavior checks, subscription ordering/overflow, index crash/catch-up/count equivalence, search/cursor authorization and query-memory/latency measurements remain unexecuted. Engine `Game.events`/capture memory is still unbounded per game; bounded read paging does not complete the long-game memory gate. Report projections, outcome/turn chart queries and original-choice seek operations have now been added; provisional live game logs, bounded engine history, remaining chart/report sections and production UI are still pending.

### W06 reports/replays and W00b prototype checkpoint (2026-11-03)

- `reports.get` projects saved report summaries, Wilson intervals, turn distributions, mulligans, opening-hand features and paired comparisons into exact workspace DTOs. Zero-sample estimates/intervals are null. Missing metric sections remain absent, not synthetic zeroes. Configuration pages bind viewer/filter/job revision. The initial reader bounds the source report at 32 MiB and advertises only its implemented sections; per-card/interaction/mana/policy paging is not exposed yet.
- `charts.query` currently advertises only `outcome_counts` and `win_turn_histogram`. Rust/SQLite aggregates full indexed committed rows, caps the response at 500 bins and returns exact matching `games.list` filters. Histogram turns use the winning deck's **own** turns, distinct from global turn filters; an explicit `winner_own_turn` filter preserves drilldown equality. Failed attempts stay outside statistical observations. Opening hands have no win-turn estimate, and disabled game-shape metrics return not-recorded. Final/preliminary state and exact sample counts accompany the chart. Other chart IDs remain unavailable.
- `replays.seek` starts a typed asynchronous operation, polled through `operations.get`. It verifies immutable bundle checksums/identities, executes saved choices/concessions through `Replay::walk`, validates the final state hash and returns the requested original boundary. No policy is constructed. The initial path replays from setup per seek, with no disk snapshots/game-state cache; the p95 seek target is unmeasured. One seek runs at a time. Up to eight completed projected results are retained, expiring after ten minutes; board results cap at 4,096 objects / 4 MiB. Larger boards need zone paging. These are owner-analysis DTOs, not session/seat views. Signed life is exact `I64` decimal text.
- CLI now includes `jobs watch`, `jobs index`, `jobs report`, `jobs games`, `jobs logs` and `jobs chart`; managed MCP forwards the corresponding typed requests. Watch refreshes an independent snapshot after disconnect/overflow; it does not restart a service or stop jobs. Replay seek remains available through the typed/MCP protocol while its GUI awaits W07.
- W00b measurement prototype source is under `ui/src/lab`, with separate Tauri (`ui/native-bench`) and egui (`ui/egui-bench`) hosts. It covers the required million-row game list, 100k logs, 24 chart series and 1k board objects. This is fixture-only tooling, not W07 production UI. Observations explicitly keep RSS/native startup/throughput/accessibility unknown and the gate incomplete until measured. See `ui/README.md` for sources, controls and commands.
- Dependency access is blocked by DNS: npm installation failed both sandboxed and escalated, the offline npm cache lacks the Svelte plugin, and egui fetch failed both sandboxed and escalated. UI sources/hosts are **unbuilt and unmeasured**; npm/standalone native lockfiles are not resolved. This blocks the toolkit gate, not continued headless backend implementation. The root Rust build/check/Clippy path remains offline-capable. No UI performance or screen-reader success is claimed.

The current backend additions compile and pass workspace Clippy; generated schemas/TS have been refreshed throughout. No functional/process/authorization tests have been added/run for these chunks. The next independent backend chunk is event/history memory and capture streaming; W07 remains gated on actual W00b evidence, with no framework acceptance inferred from prototype source.

### W06 event-history foundation checkpoint (2026-11-03)

`kiln-engine::history` now defines a fallible `EventArchive`, absolute logged cursors, streaming history visits and acknowledgement-checked prefix release. The engine owns no storage writer. The host must persist every required consumer before release; unacknowledged/out-of-order/incomplete archive reads fail explicitly. Full-buffer APIs remain available for ordinary games. Explicitly archived games must use archive-aware consumers: old full-buffer description/cause/event APIs fail loudly rather than returning a misleading suffix. Search determinization detaches the real archive and uses a local probe log.

`runtime::artifacts::EventSpool` is a host-owned private scratch SQLite archive. It commits a sequential batch before publishing its exclusive high-water mark, checks row checksums on streaming reads, bounds individual rows and SQLite caches, and closes the DB before removing its owned temporary directory. Interrupted scratch is not a committed game and must never affect statistics. It is not the canonical bundle writer.

`FactsAccumulator` now provides one event-by-event implementation for card, mana and interaction facts; the legacy `extract` wrapper uses it. Fallible archive consumers can feed rows and discard a failed partial accumulation. Its historical object map still requires bounded/archive-backed lookup; this change alone is not the memory gate.

Event buffers use `Arc<Vec<Event>>` with copy-on-write appends. `Game::clone` can share immutable history; determinization replaces the shared buffer with an empty probe log instead of cloning then clearing the whole history. Public buffered slices and state hashing remain structurally unchanged. This removes an identified redundant copy; no throughput percentage is claimed and functional equivalence checks are still pending.

**Activation status at this checkpoint:** managed `play_captured` was still buffered. The subsequent streamed-capture checkpoint below replaces that execution detail. No production path calls prefix release yet. Before enabling it, finish streamed decisions/replay/event bundle writing, archive-backed names/causes and fact-object retention, migrate every history consumer and demonstrate unchanged choices/hashes/reports. Provisional live flush and low-disk admission remain separate tasks. Do not mark Q56 resolved or claim bounded long-game/replay memory from these foundations.

Latest static checks passed: root workspace/all-target compilation (without executing tests), all-target Clippy, formatting, generated schema/type regeneration checks, Node syntax check of generated declarations and diff whitespace checks. The headless CLI binary builds offline. The optional GUI measurement projects remain unbuilt because registry DNS is unavailable. All W04–W06 functional/process/privacy/performance acceptance remains pending.

### W06 original log streaming checkpoint (2026-11-03)

Prerequisites/source inventory: accepted W00 architecture, W03 immutable bundle format, existing `Experiment::play_inner`, `CaptureTrace`, original `Recorder`, `ArtifactStore::prepare` and executor batch cancellation/publication boundaries. Changed `kiln-sim/src/experiment/{capture,play}.rs` and `kiln-runtime/src/{executor,artifacts/{mod,write,stream}}.rs`. This implements the original-capture sink seam and incremental canonical log writing; it does not complete Q56.

- `CaptureSink` receives setup events, then each accepted decision and its resulting original engine events. It is synchronous/fallible and owns no engine or policy. `play_captured_to` distinguishes explicit cancellation (`None`) from capture I/O failure (`Err`). A failed write aborts the attempt; it does not create a statistical capped game or ask a policy again. Legacy buffered callers retain their API and path.
- Managed workers now use `ArtifactStore::capture` and `play_captured_to`. Decisions stream into a level-1 zstd JSONL writer. Detailed event rows stream into independent segments capped at 1,024 rows / 1 MiB decoded, with a 1 MiB single-row limit. Turn/step context survives draining the output. Compact retention still captures original decisions and uses identical engine logging flags. Streamed execution avoids the additional `CaptureTrace.events` vector and optional duplicate raw-event copy.
- Scratch lives in a private owned temporary directory under `.kiln`, has no commit marker and is removed on normal cancellation/error. Finished encoders/files/directories are synced before logs move into the existing private partial bundle. Finalization checks contiguous event/choice boundaries, exact counts and a canonical decision digest against the captured decisions/replay. Original record/replay identity validation, checksummed inventory, atomic publication and separate registry adoption remain in place. Crash-left scratch/partials remain non-statistical evidence. The buffered bundle writer rejects missing detailed events.
- Capture storage failure follows the existing recoverable managed-job failure path. Cancellation still discards the uncommitted batch. Failed setup/rejected-choice attempts retain the existing explicit failure classification; neither becomes a statistical observation. No model API integration or billing route was introduced.

**Remaining memory work:** engine event history, original replay choices/annotations, decision metadata, historical fact-object maps, segment index/decoded offsets and reader-side replay validation still grow with game length. This chunk bounds the current event *payload* staging buffer, not total per-game memory. Prefix release is still inactive. Streamed replay/decision validation, disk-backed index metadata, archive-aware descriptions/causes/facts, disk reserve admission and selected-live-game timed flush remain required before the memory/live-log gates. Streaming I/O is included in real elapsed time, so wall-clock cap boundaries remain timing dependent; no identical wall-clock-capped trajectory or speed improvement is claimed.

Evidence: offline workspace/all-target compilation and Clippy with warnings denied pass; no tests were added or run for this chunk. Before acceptance, verify buffered/streamed original bundle equivalence, detailed/compact replay hashes, cancellation and injected capture-write failure at each boundary, scratch recovery, caps and actual memory/throughput. W00b native GUI sources remain unbuilt/unmeasured because dependency registry DNS is unavailable. Next unblocked work: archive-aware consumers and streamed replay/index retention, while preserving original choices and viewer boundaries.

### W06 archive consumers and metric scratch checkpoint (2026-11-03)

Source inventory: engine `history.rs`, `describe.rs`, `view.rs` and event variants; runtime `EventSpool`; simulation fact accumulator and streamed play completion. Changed those history/description/spool/fact/capture/play modules and added `runtime/artifacts/fact_objects.rs`. This advances Q56 consumer migration; prefix release remains inactive.

- `EventArchive` has fallible historical object-definition and nearby-cause lookups. Default implementations stream and check contiguous coverage with constant auxiliary memory; runtime SQLite indexes avoid rescanning the entire archived prefix for each lookup. Object mentions and causal rows are inserted in the same transaction as the original scratch event before acknowledgement advances. Indexed reads verify the selected original row's checksum/type/association. These ephemeral indexes are derived scratch, not a new authoritative artifact or a tamper-proof metadata system.
- `Game::historical_definition_at` and `historical_cause_before` combine retained absolute ranges with the archive. `visit_described_history` streams owner-analysis descriptions and propagates storage errors before emitting the affected row. Description text and the existing nearby-cause heuristic share implementations with legacy buffered methods. The heuristic is not proof of rules causality. Buffered APIs retain their behavior and still guard explicit archival; new owner-history APIs do not grant seat/public access. Existing authorized description logic was preserved, not certified as a complete friend-session information boundary.
- `ObjectFactStore` separates fact counters from historical object retention. The default `MemoryObjectFacts` preserves library extraction. `extract_history_with_objects` reads original retained/archived events once and discards the accumulator on failure. Managed streamed capture supplies `DiskObjectFacts`: a private disposable SQLite map with a 2 MiB page-cache setting, latest association semantics and checked row payloads. Card, interaction and mana counters still use one accumulator implementation. This replaces the managed historical object BTreeMap; card summary maps remain bounded by the pinned pool, not historical object generations.
- Metric scratch uses one disposable transaction with journaling/sync disabled. It is never a durable acknowledgement, never recovered and never used as original evidence. Original event/capture durability rules remain separate. Its connection closes before owned directory removal. Scratch write/read failure aborts the attempt before publication; no partial metric result is reported.

Static evidence: offline workspace/all-target compilation and Clippy with warnings denied pass. No tests were added or run. Required follow-up validation includes buffered versus disk-backed metric equivalence (zone changes, casts, counters, targets, tokens, commanders, opening hands), descriptions/causes across archive boundaries and corrupt/missing rows, archive-handle clone lifetime, player visibility, injected storage failure, and actual RSS/throughput under long games. Full per-game memory remains unbounded by engine history, decisions/replay and segment metadata; no performance or Q56 completion claim is made. Next unblocked work is original replay/decision retention, followed by safe prefix-release integration and the remaining live/disk-budget tasks.

### W06 streamed original replay/decision retention checkpoint (2026-11-03)

Source inventory: engine `Recorder::{apply,annotate,finish}`, `Replay` v1 serialization and `Replay::walk`; simulation original decision capture and completion; runtime streamed bundle finalization, replay reader and query-index JSONL reader. Changed engine `replay.rs`, simulation `capture.rs`/`play.rs`, runtime artifact `stream.rs`/`write.rs`/`read.rs`/`mod.rs` and query reader; added `artifacts/decision_rows.rs` and `stream_replay.rs`.

- `ReplayMetadata` captures only the bounded setup/identity/final-hash/result envelope. Buffered `Recorder::finish` uses the same envelope helper and retains its public replay shape. Managed streamed play no longer allocates `Recorder` or retains `CaptureTrace.decisions`. Accepted original decision rows, including reasons, go directly to the capture sink; an independent incremental SHA-256 receipt binds them to that execution. The event cursor tracks accepted choice count separately from the drained vectors.
- `CaptureSink::finish_replay` runs after original play/fact extraction. Runtime closes/syncs the decision encoder, then scans bounded JSONL rows to write `replay.json` with unchanged `kiln-replay/1` keys/number encodings and original `(decision_id, option)` pairs. A second bounded scan emits original annotations only when present. Empty concessions/annotations retain legacy omission rules. Batch simulations never concede; this writer is not a substitute for the W10 session concession journal. No policy, provider or engine replay is invoked to create this evidence.
- Finalization validates row format, exact choice offsets/count, player/controller bounds, event ranges and canonical digest. Annotations are checked against the same digest on their second pass. Streamed bundle preparation requires its sealed execution receipt, matching replay metadata, profile/engine/pool/setup/seed, failure classification, counts and digest before atomic publication. Only explicit setup failures can omit replay. Buffered bundle validation remains separate; empty streamed buffers are not treated as missing original evidence.
- `ArtifactStore::visit_decisions` provides bounded validated reads; `decisions()` remains a collecting compatibility wrapper. Capture finalization and derived indexing share the same reader, with a 1 MiB row limit and required LF termination. Writers already emit LF. The reader stops after failure; consumers must discard partial derived work on an error. Existing replay seek still collects the replay/decision corpus and needs a bounded walker.

Evidence: offline workspace/all-target compilation and warnings-denied Clippy pass, with formatting/diff checks and headless CLI build recorded for this checkpoint. No tests were added or run. Required behavioral acceptance still includes exact buffered/streamed replay serialization and reconstruction hashes, single-option/policy-reason handling, caps/opening hands/setup/rejected-choice failures, empty and malformed decision files, annotation pass failure, cancellation and publication recovery. Total original-play memory still grows with engine history and segment index/inventory metadata; read-side replay validation/seek remains buffered. Prefix release is not activated. No full memory, throughput or GUI gate is passed. Next unblocked work: bounded original replay walking/segment metadata and safe archive-prefix integration, then disk-reserve/live-flush work.

### W04/W06 storage-reserve admission checkpoint (2026-11-03)

Read the logs/report storage budget, executor batch admission/cancel boundary, workspace ownership and registry state transitions. Added `runtime/storage.rs`; changed workspace initialization, executor admission and internal registry pause action, plus the cached Unix `nix` filesystem feature. Workspace wire requests, frozen execution profiles, billing routes and original artifact formats are unchanged.

The managed executor checks writable filesystem bytes before admitting each nonempty worker batch. Default reserve is 1 GiB (1,073,741,824 bytes). Below reserve, it transitions running → pause-requested → paused without starting that batch; the persisted job reason records measured bytes and required reserve. Unknown/unreadable capacity also pauses admission with an explicit unknown reason. It does not report unknown space as zero. Existing committed games remain authoritative. Revision races re-evaluate pause/cancel intent; an acknowledged cancel is not overwritten by a storage pause. Freeing space does not automatically resume work.

Workspace owners may create `.kiln/storage.json` before opening/restarting the service:

```json
{"format":"kiln-storage-policy/1","reserve_bytes":"1073741824"}
```

The optional configuration is strict, regular-file-only, limited to 4,096 bytes and loaded once while acquiring workspace ownership. No file means the default above. `reserve_bytes` uses the same canonical `U64` decimal text rules; `"0"` explicitly disables admission checks. Stop/drain the service before editing, then restart and explicitly resume paused jobs. This is host safety policy rather than a game input; it never downgrades retention, deletes evidence or changes statistical counts. There is no GUI settings editor for it yet.

Unix capacity uses `statvfs` unprivileged writable blocks × fragment size with checked conversion. Non-Unix capacity discovery is not implemented: admission pauses as unknown with the default policy; a future Windows adapter is required for shipping that platform. An explicit zero reserve bypasses the check but cannot make writes reliable. No portability/performance claim is inferred from the macOS build.

Limits: a check is not a reservation against other jobs/apps; an in-flight game, finalization, index/report work or another process can still consume remaining space. Per-game estimates from compatible prior runs are not implemented and must remain unknown in future views. Selected-game timed flush and mid-game low-space handling remain pending; actual failed writes retain the existing recoverable failure behavior and never become statistical caps. Required acceptance includes below/exactly-at/above reserve, unknown filesystem capacity, config errors/zero reserve/restart, concurrent cancel/pause, explicit resume, and shared-disk consumption under multiple jobs. No tests were added or run. Offline workspace/all-target compilation and warnings-denied Clippy pass; build/format/whitespace checks are recorded for this checkpoint. This does not pass Q54/Q56 or GUI gates.

### W06 replay-input streaming checkpoint (2026-11-03)

Read the exact legacy `Replay` serde layout/`walk` concession semantics and current artifact replay checks. Added `runtime/artifacts/replay_input.rs`; changed `artifacts/read.rs` and module registration. Original replay files, job/protocol DTOs and library `Replay::walk` remain unchanged.

The managed artifact seek/reconstruction path no longer deserializes `Replay.choices`, concessions, annotations or all `DecisionLog` rows into vectors. A serde seed accepts arbitrary replay-object field order, rejects duplicate known fields and streams choice/concession tuples into private disposable SQLite scratch (2 MiB page-cache setting, one unsynced disposable transaction). It validates exact expected choice count; concessions retain their original sequence within each offset. Annotation strings are type/offset checked and discarded rather than retained. Unknown fields retain legacy ignore semantics. A lexical reader bounds encoded strings at 1 MiB and scalar tokens at 128 bytes before serde receives them, including strings in ignored fields. This bounds parser string scratch; setup/deck metadata still uses its typed in-memory representation and is not a certified hostile-input memory boundary.

Replay walking streams one SQLite choice and one bounded original decision row at a time. The common no-concession path avoids per-choice concession queries. It checks each decision ID/option, original row offsets/seats/event boundaries, applies saved choices without a Policy, and validates final state hash, result, event count and recorded turn. Concessions apply before the selected choice and after the final choice, preserving the legacy ordering. Only after the full replay validates does seek return the requested original boundary. Invalid concession seats/offsets, annotation offsets, missing/extra rows and mismatched result/post-choice boundaries now fail explicitly rather than being ignored. Scratch is never evidence, never recovered and closes its connection before owned cleanup.

Evidence: offline workspace/all-target compilation and warnings-denied Clippy pass; build/format/whitespace checks recorded below. No tests were added or run. Required acceptance includes all object-field orders, duplicate/unknown fields, malformed/oversized string/scalar cases, high IDs/counts, multiple/unsorted/final concessions, annotations, missing/extra decisions, exact selected boundaries/final hashes, storage failure and cleanup, cancellation and legacy canonical fixtures. The seek still replays from setup, retains engine event history, and may clone the selected Game; there is no replay checkpoint cache or proved latency/RSS improvement. Segment index/inventory metadata and setup/board state also remain in memory. Per-operation cancellation and safe history-prefix activation remain pending. Do not mark the full memory/replay performance gates complete from removal of these input vectors.

### W06 opt-in archive checkpoint integration (2026-11-03)

Consumer audit: managed play reads original events through capture and metric extraction; the optional duplicate raw-event copy runs only for buffered callers. Built-in search/sense probes first determinize and detach the real archive before inspecting their local event deltas. Playbook sandboxes clone the Game and retain archive handles; their registered script surface does not directly expose raw history. Raw Game description/cause/event APIs retain explicit guards; projected view history now has fallible absolute-range access. This is a static source inventory, not behavioral proof.

Added `CaptureSink::checkpoint` after setup/accepted-choice capture; default behavior retains history. `CaptureTrace` now consumes absolute retained suffix ranges and refuses a cursor that was released before capture acknowledgement. Decision boundaries use `logged_event_count`, so archival does not reset choice/event IDs. `PlayerView::visit_events` streams projected descriptions with absolute `u64` cursors and fallible archive reads. Buffered `events_since` keeps its existing implementation; explicitly archived games use the same description rules over historical names. Its collecting legacy signature cannot return storage errors and fails explicitly if archival is unavailable; new archive callers should use the fallible visitor. No raw Event payload or friend-session transport was added to this view API, and existing description visibility is not certified as a complete session privacy boundary.

`ArtifactStore::capture_with_archived_history(retention)` is an **explicit library opt-in**, used with `Experiment::play_captured_to` and `prepare_streamed` just like the normal capture writer. At a boundary with at least 4,096 retained events it checks delivered counts, flushes/syncs canonical event/decision output, commits the raw scratch spool, and only then calls acknowledgement-checked `archive_events_through`. It compares state hashes before/after release and aborts on any change. Failed archival/flush/acknowledgement poisons the attempt; there is no dropped-log or capped-result fallback. Fact extraction reads the archive plus retained suffix using disk-backed historical associations. Compact mode still archives private raw scratch for active consumers but publishes no detailed event segments.

Archive storage has an independent private TempDir beside capture scratch. Its last Arc owner removes it; a cloned Game can keep history alive after capture scratch is removed. This avoids nesting the archive under a directory whose earlier cleanup would invalidate surviving Game clones. Scratch is never adopted into statistical evidence or resumed after a process crash.

**Default activation remains off:** `ManagedExecutor` still selects `ArtifactStore::capture`, not the opt-in method. Equivalence/privacy/retention gates are not passed and no CLI/profile/GUI flag advertises archival. The opt-in path makes acceptance work concrete without silently switching ordinary jobs. The 4,096-row threshold is a boundary trigger, not a hard maximum: one atomic engine resolution/setup can emit more rows before a checkpoint. Segment index/inventory, setup and live board state can still grow; full per-game RSS is not bounded by this change. Disk admission reserve, active archives and canonical detailed logs can temporarily duplicate disk use.

Changed engine `describe.rs`/`view.rs`, simulation `capture.rs`/`play.rs`, and runtime artifact `spool.rs`/`stream.rs`/`write.rs`. Offline workspace/all-target compilation and warnings-denied Clippy pass; build/format/whitespace checks recorded for this checkpoint. No tests were added or run. Required acceptance before default activation: identical fixed-seed choices/replay hashes/metrics in detailed and compact modes, all policy/probe/playbook paths, projected history across release boundaries, clone/drop/archive lifetime, burst resolutions, injected read/write/ack failures, cancellation and actual RSS/disk/throughput. Continue with streamed index/inventory metadata and live log/readiness work while these gates remain unproven.

### W06 streamed event-index metadata checkpoint (2026-11-03)

Read `EventIndex`/`EventSegment` strict schemas, both bundle writers and artifact verification/event readers. Added `artifacts/event_index.rs` and shared `json_limits.rs`; changed capture finalization, buffered/streamed bundle assembly, artifact verification and replay-input parser imports. Artifact v1 formats/protocol DTOs are unchanged.

Managed capture no longer retains an EventIndex segment vector or every segment's decoded offsets. Each completed payload segment appends one metadata row to private scratch; the current offsets allocation is reused. Finalization validates those rows and streams the unchanged `events.index.json` object with exact counts/order, then syncs it before publication. Only the current segment metadata/payload remains resident during capture. Compact mode writes the same empty index shape. Scratch metadata is not added to the canonical bundle inventory.

Artifact verification and detailed event visitors now parse index segments incrementally. A bounded segment decoder refuses more than 1,024 offsets before allocating a larger vector; shared lexical limits constrain encoded strings/scalars. Canonical segment filenames, contiguous sequence/counts, offset order/bounds, retention totals and inventory membership are checked. Root/segment strict unknown-field and duplicate-known-field behavior is retained. Callback errors propagate without publishing partial derived results; callers must discard already visited work on a final validation error, including a late format error when object fields are reordered.

Bundle assembly iterates canonical segment filenames without a second complete filename vector. Filesystem inventory verification iterates directory entries and checks them against the manifest plus exact file count, avoiding duplicate full filename sets. It still rejects missing/unknown files, unexpected directories, symlinks and special files. The authoritative manifest's checksum dictionary itself remains an in-memory BTreeMap; complete run scanning/reconciliation also has corpus-sized structures. Those need further work before the long-game/million-game gates can pass.

Evidence: offline workspace/all-target compilation and warnings-denied Clippy pass; build/format/whitespace checks recorded for this checkpoint. No tests were added or run. Required acceptance: exact buffered/streamed index bytes with unchanged segment boundaries, zero/one/many segments, 1,024/1,025 offsets, malformed/reordered/duplicate/unknown fields, count/filename/offset/checksum mismatches, callback failures, missing/extra files, archive-trigger flushes, crash cleanup and actual RSS/throughput. Default history archival and GUI gates remain unpassed. Next unblocked tasks include corpus-sized recovery/manifest retention and selected-live-game logging/readiness.

### W04/W06 streamed recovery and resume checkpoint (2026-11-04)

Read original bundle path validation/scanning, full and incremental registry adoption, executor task enumeration and report construction. Changed `artifacts/read.rs`, `registry.rs` and `executor.rs`. Frozen inputs, artifact/wire formats, billing and original simulation decisions are unchanged.

- `ArtifactStore::visit_run` verifies one published bundle at a time using filesystem iterators, without sorted directory/corpus vectors. It keeps existing partial-directory/path/key/manifest/checksum validation. Its order is unspecified; consumers must discard partial derived work on failure and hold the per-run publication lock when a stable snapshot is required. `scan_run` remains a sorted collecting compatibility wrapper, still used by the legacy report path.
- Full reconciliation holds that publication lock while streaming originals into a SQLite TEMP table with FILE temp storage and a 2 MiB temp page-cache setting. Staging uses a deferred transaction that touches TEMP storage, not a main-registry writer transaction during filesystem checksum work. Each row is checked against frozen run identity/profile/configuration/index/seed. TEMP data is scratch, never original evidence or a statistical observation.
- After the scan, one main Immediate transaction checks every existing ledger key/path/hash against the staged snapshot, rejects conflicts/missing evidence, inserts previously published orphan originals exactly once, verifies exact committed/planned counts and records the durable revision. SQL joins/counts replace the complete observed/failed/completed key maps. Final audit/adoption can still be a large transaction; no control-latency or million-game gate is claimed. TEMP scratch is dropped after success or removed with its connection after error/crash.
- Incremental adoption keeps worker-batch-sized inputs and uses the same frozen-input validator. Unresolved failures are checked against committed successes in the ledger, rather than only successes present in that batch. Failed attempts remain outside simulation statistics. Full recovery reports all observed failure attempts separately.
- Resume no longer scans all originals again into a `done` BTreeSet. Lazy tasks use cached indexed ledger membership lookups; current batches remain bounded by worker slots. Pause/cancel intent is polled at least every 128 inspected candidates while skipping completed games, so an empty skipped batch cannot incorrectly finish after an observed stop request. This uses point lookups, not a measured optimum for large already-completed prefixes.
- Reconciliation I/O and selected transient SQLite resource/availability errors are explicitly retryable failures. Corrupt artifacts, invalid metadata/counters and non-transient database errors remain non-retryable. An explicit retry always re-audits original evidence before execution; it cannot bypass a still-missing/corrupt file. No automatic rerun/model request was introduced.

Static evidence: offline workspace/all-target compilation and warnings-denied Clippy pass; build/format/whitespace checks recorded for this checkpoint. No tests were added or run. Required acceptance: orphan adoption before/after crash, no double counts, missing/changed ledgers, exact frozen-seed/config checks, distinct failure attempts with committed successes, staging failure and rollback, concurrent control/other-job writes, stop while skipping large prefixes, TEMP disk exhaustion, restart cleanup and actual RSS/lock time/throughput. Recovery scanning is not yet cooperatively cancellable; publication locking/checksum work can be long. Reports still use full bundle/record/JSONL collections, and the per-bundle manifest dictionary/default engine history remain resident. Next work: report projection memory and remaining GUI/live-log readiness tasks. UI dependency installation was rechecked on 2026-11-04: npm registry DNS still fails both sandboxed and escalated, so the desktop sources remain unbuilt/unmeasured.

### W04/W06 report projection staging checkpoint (2026-11-04)

Read executor report construction/publication, authoritative evidence paging, frozen-input validation and legacy report read/build/write paths. Added `runtime/report_projection.rs`; changed executor report staging/copy helpers and shared visibility of the frozen-evidence validator. The legacy statistics builder, report schemas, statistical methods and billing routes are unchanged.

Managed report preparation no longer calls `scan_run` to retain all bundles, build a second complete record-reference vector and construct a complete JSONL byte vector around the legacy builder. It pages at most 128 committed ledger entries, verifies each original bundle/hash/frozen configuration/seed, and stages one serialized record at a time in private disposable SQLite. Failed attempts and unadopted publications cannot enter the projection. Exact staged count must equal both committed and planned game counts; duplicate configuration/index keys fail the report rather than being silently replaced.

Ordering uses binary configuration text and zero-padded 20-digit index text to preserve configuration/unsigned-index order without JavaScript numbers or an in-memory sort. Each scratch row hashes its configuration, index and serialized payload; output checks the hash, strictly increasing order and exact emitted count. `games.jsonl` streams through a buffered private file. Scratch uses a 2 MiB page-cache setting, one disposable transaction and disabled journaling/sync; it is never original evidence, never recovered and closes before the parent stage is removed. Completed projection output is synced before publication.

Report publication now copies staged outputs through bounded I/O into private `.derived-*` files, syncs and renames them, instead of `fs::read` of whole JSONL/CSV/report files. Existing replacement/directory-sync behavior and independent report status remain. A staging/copy/validation failure leaves original game evidence and simulation counts untouched and marks report generation failed. Report status becomes ready only after required outputs publish; publication is still individual files, not a new atomic generation-directory contract.

Limits: `kiln-sim::experiment::report::write_report` still reads all observations and its existing statistics/bootstrap/configuration/CSV renderers retain corpus-sized structures. The largest individual GameRecord/bundle manifest and already resident inputs/current report can also be large. This chunk removes redundant surrounding copies; it does not complete report memory or throughput gates, and no speed/RSS figure is claimed. Full original checksums are still verified while staging, so large detailed-log corpora require substantial I/O.

Evidence: offline workspace/all-target compilation and warnings-denied Clippy pass; build/format/whitespace checks recorded for this checkpoint. No tests were added or run. Required acceptance: exact old/new JSONL/report bytes and statistics for all modes, Unicode configuration order and max index, duplicate/missing/extra ledger rows, bad original/scratch hashes and counts, failed attempts/orphan exclusion, report-copy failure/restart, output symlink replacement, and actual peak RSS/disk/time on large runs. Next work: legacy record reading/CSV rendering and statistics retention, followed by remaining live-log/report-query/UI capabilities.

### W06 legacy report I/O checkpoint (2026-11-04)

Read the legacy record-reader crash rules, report writer and actual CSV columns. Changed `kiln-sim/src/experiment/store.rs` and `report.rs`; no statistical formulas/schema fields were changed.

`store::visit_records` reads JSONL one line at a time in file order. It preserves the legacy missing-file-as-empty behavior, blank-line handling and ignored malformed final line (with or without LF); a malformed earlier line, including one followed by blank lines, remains an error. It stops at the observed final malformed row rather than reading subsequent appends. UTF-8/read errors propagate. Visitors receive unsorted, potentially duplicate records and must discard partial derived work on a later error. `read_records` is the compatibility wrapper: it still collects, stably sorts by configuration/index and removes duplicate keys with the existing semantics. This removes the separate complete source-file String; it does not bound the retained record vector or largest line.

Pretty report JSON now serializes directly to a buffered writer with its existing final LF. Serialization/write failures propagate instead of the previous empty-string fallback. CSV also streams to a buffered csv writer using the existing 13 column names/order, numeric text, outcome labels, pipe-joined seat/mulligan values and LF record endings. **CSV escaping correction:** fields containing commas, double quotes or line breaks are now quoted/escaped as CSV instead of corrupting row/column boundaries. Ordinary unescaped rows retain the intended prior representation; escaped data needs parsed-value equivalence, not byte equality with the old invalid output. The CSV column schema is unchanged. The direct legacy writer retains direct-file publication; managed report staging supplies its existing private-build/rename boundary.

Evidence: offline workspace/all-target compilation and warnings-denied Clippy pass; build/format/whitespace checks recorded for this checkpoint. No tests were added or run. Required acceptance: LF/CRLF/no-final-LF input, missing/empty/blank files, malformed last versus middle rows, UTF-8 and read failure, duplicate ordering, exact ordinary JSON/CSV bytes, CSV round-trips for commas/quotes/newlines/Unicode and max integer fields, write/serialization failure and actual RSS/time. The full observation vector, per-configuration/statistical/bootstrap structures and Markdown/report model remain resident. Next work: corpus-independent statistical aggregation/storage and remaining live-log/query/GUI capabilities.

### W06 report counters and adaptive distributions checkpoint (2026-11-04)

Read every configuration-summary sample filter, per-card cast-turn accumulation, nearest-rank quantiles, mean and seeded bootstrap implementation. Changed `experiment/report.rs` and `stats.rs`. Report schemas, seed derivation, 1,000-resample percentile-bootstrap definition, cap/draw/not-played inclusion rules and output rounding are intended to remain unchanged; equivalence is not yet behaviorally demonstrated.

Configuration summaries no longer retain separate played/mine/by-seat/won record-reference vectors, per-seat mulligan tuples/conditional-win vectors, or timed-record lists. Replayable borrowed iterators and counters compute the same deck/seat denominators, finishing positions, win types, per-mulligan sample/win counts and timing sums. The full input observation vector and per-configuration record-reference grouping still exist; this is not yet a disk-backed statistical source.

Distribution observations now use integer frequencies while there are at most 1,024 distinct values. Turns, rounds, win/loss turns, decision counts and per-card first-cast turns share this implementation. On the 1,025th distinct value, storage switches to a value vector rather than retaining a tree per distinct observation. Thus common small domains avoid one entry per game/card-cast, while high-cardinality input explicitly retains the old corpus-sized vector behavior. Frequencies and scalar counts are `u64`; cumulative totals and rank mappings preserve integer observations. Means use an exact `u128` total when all nonnegative floating partial sums fit the exact-integer range (≤2^53); larger totals retain ascending per-observation floating additions instead of regrouping them.

For a frequency distribution, each bootstrap uses the same label-derived seed, `below(n)` draws and ascending sorted-population index mapping as the former expanded vector. It accumulates sampled bin counts and selects the same nearest-rank median, retaining only bounded bins/counters plus 1,000 medians. A single-value population returns its necessarily identical interval directly. High-cardinality/value-vector bootstrap keeps the original draw sequence and uses nth-element selection rather than sorting the entire sampled vector to obtain its median. Paired-mean bootstrap is unchanged. No alternate estimator, normal approximation, resample count, quota or model call was introduced.

Evidence: offline workspace/all-target compilation and warnings-denied Clippy pass; build/format/whitespace checks recorded for this checkpoint. No tests were added or run. Required acceptance before statistical/performance signoff: exact old/new report bytes and bootstrap endpoints across fixed seeds and all modes; empty/singleton/constant/tied/unsorted populations; 1,024/1,025 distinct values; max-u32 values and mean totals around/above 2^53; caps/draws/not-played, deck/seat denominators, repeated seat labels, conditional mulligan wins, missing timing data, per-card first-cast distributions and actual peak RSS/time. Bootstrap CPU still scales with 1,000 × observations for nonconstant populations; high-cardinality fallback and raw records are not bounded. Defaults, full memory, GUI and report statistical acceptance remain unpassed. Next work: a fallible replayable record source and paired/report aggregation retention, alongside remaining live-log/query/UI capabilities.

### W05/W06 provisional selected-game logs checkpoint (2026-11-04)

Read original capture ordering, segment finalization/publication, batch cancellation/adoption, service actor/connection queues and job subscriptions before adding this slice. Changed `runtime::live_logs`, `Workspace`, `StreamingCapture`, artifact preparation, `ManagedExecutor`, workspace event DTOs/export, service observers/capabilities, `client::LogSubscription` and the managed CLI. Generated workspace schemas/TypeScript include the new snapshot and separate live-log notification schema. Legacy artifact/report/replay schemas are unchanged. This checkpoint supersedes earlier statements that all provisional live logs are absent; timed disk flushing remains absent.

`Workspace::live_logs()` is a trusted owner-analysis library boundary. Managed execution registers one attempt before its original setup/decisions/events. Streaming capture allocates its UUID at creation and preserves it in the final bundle, checks the preview game key against the original record, and copies each canonical JSONL row after its capture write succeeds. No policy or replay is run to obtain a preview. A selected observer registers atomically with current next-decision/event offsets and receives future rows only. No observer means no JSONL preview copy or retained row tail. Compact capture sends decisions and no detailed event rows.

`events.subscribe` now accepts `topic: "game_logs"`, `game: {run_id, config_id, game_index}`, and `cursor: null`; capability `events.subscribe:game_logs` advertises support. Game keys must belong to the frozen run. The distinct `kind: "game_logs"` snapshot includes subscription/epoch IDs, sequence zero, the game key and optional active attempt with retention/next offsets. A null attempt can mean queued, between attempts, already completed or stopped; it does not mean committed history is missing. Streams intentionally do not replay earlier provisional rows. Non-null cursors expire; durable `logs.page` queries retain their own cursors. The existing jobs topic/response stays compatible; its optional `game` field must be absent/null.

Rows include original attempt ID, decision/event category, canonical `jsonl` and `committed: false`. Notifications have strictly consecutive subscription-local sequences and game/epoch scope. `began` and `ended` delimit attempts. Only after atomic registry adoption does the executor send `committed` with the exact bundle hash, or `failed` for classified failure evidence outside successful statistics. A duplicate publication points to the saved original with `superseded`; cancellation, storage/execution error, early return or unwinding drops the shared attempt guard and emits `abandoned`. Process death instead disconnects the stream. Consumers discard provisional rows after abandonment, invalidation or reconnect and fetch committed history separately; orphan recovery is not a live commit acknowledgement.

At most 32 runtime observers exist. Runtime and encoded transport each reserve 512 messages/2 MiB, for a total queued-payload cap of 1,024 messages/4 MiB per live observer, plus bounded encoding/object overhead. Raw row bytes are shared across observers; per-observer accounting charges their full size. Queue sends never wait for space or socket writes. Short mutex sections serialize registration/row ordering; this is not a lock-free performance claim. The service forwards at most 32 updates per selected observer per actor pass; an observer that cannot keep up expires with `CURSOR_EXPIRED`, without poisoning capture or cancelling execution. Socket close/unsubscribe removes the preview; there is no observer-owned simulation lifetime.

`Client::into_log_subscription(&GameKey)` consumes a dedicated connection. It checks epoch/game scope, exact notification and original-row offsets, row format/retention, attempt lifecycle and terminal status fields. Any polling error invalidates that client until `reconnect()` replaces its snapshot; reconnect never launches a service or resubmits a job. CLI: `kiln jobs watch-logs RUN --workspace PATH --config-id CONFIG --game-index 0 --json`. Output records are `snapshot`, `log` and, on error, `invalidated` with `discard_provisional:true`. It exits after the observed attempt ends; errors require explicit reattachment. Watching after completion does not replay saved rows; use `jobs logs` instead. Managed MCP remains request/poll only and does not expose a long-lived notification stream.

These payloads include hidden owner data and have no seat/public privacy claim. Previews are neither durable acknowledgements nor report inputs. They bypass waiting for a sealed event segment, but do **not** implement the required ≤250 ms pending-segment disk flush or demonstrate a delivery-latency bound. Default engine history remains buffered and the desktop measurement gate remains blocked by dependencies. Closing the workspace expires surviving library observers; dropping a subscriber only removes that observer.

Evidence: `cargo build --offline -p kiln-mtg`, `cargo clippy --offline --workspace --all-targets -- -D warnings`, `cargo fmt --all --check`, schema generation with `--check`, Node syntax check of generated workspace declarations, and `git diff --check` passed. No tests were added or run for this slice. Acceptance still required: subscribe before/mid/after a game, setup failures, compact/detailed capture, exact saved-row/attempt identity, snapshot/first-row race, slow/nonreading clients, both queue/byte limits, oversize escaped frames, disconnect/unsubscribe/owner close, cancellation/pause, storage/finalization/adoption failure, partial-batch publication, duplicate originals, crash/recovery, no added policy calls, no statistics from provisional rows, and measured RSS/throughput/control latency. Static/build checks do not establish these behavioral gates. Next unblocked work: timed selected-segment flushing, remaining query/report sections and memory retention; desktop integration stays gated on W00b.

### W06 selected pending-write timer checkpoint (2026-11-04)

This supersedes the preceding checkpoint's timed-flush absence. Read `StreamingCapture`, original event-index finalization, private bundle assembly, attempt lifetime and workspace shutdown before changing `artifacts/live_flush.rs`, capture storage, live selection tracking and `Workspace`. One lazy `kiln-log-flush` thread belongs to each workspace that has started a detailed managed capture. Registration is weak and pruned as attempts disappear; an idle timer sleeps and is joined before workspace ownership releases. It never borrows an engine, policy, registry, service actor or observer queue.

Original capture and the timer share the existing ≤1 MiB pending event buffer rather than maintaining a second event history. Active owner log observers set an atomic selection flag; unsubscribe/drop/expiry/attempt end/owner close clear it when appropriate. The timer skips unselected/compact/empty/clean/closed captures. A 25 ms tick flushes selected dirty buffers after 200 ms by compressing level 1 to `.live.events.partial`, file-syncing and renaming it to `.live.events.jsonl.zst` in the private capture root. A later event starts the next dirty interval. No file is written simply because a policy call remains busy after a successful flush. This is a ≤250 ms scheduling target with headroom, not measured deadline evidence; OS I/O, thread scheduling and multiple selected captures can exceed it.

The pending copy is **scratch, not a committed segment**, has no report/recovery authority, and is excluded from all final moves/inventory. Canonical event segments still cut only at their original row/byte thresholds and finalization. Thus selected viewing does not itself change the final artifact layout for the same original rows. Timer I/O is serialized with this capture's buffer/canonical cutting/finalization, outside the observer and scheduler locks. The original producer can wait for its selected filesystem write; no lock-free/zero-throughput-cost claim is made. Compression transient storage is bounded by one segment. Scratch directory ownership is shared while a timer pass is in flight, preventing deletion under an active write.

Any pending-copy error is stored as a sticky I/O failure. Subsequent decision/event/checkpoint/replay-finalization/bundle-finalization checks return it, abandoning the attempt rather than producing a statistical cap or complete bundle. Finalization flushes canonical rows, checks failure and closes the target before moving artifacts. Cancellation/drop leave only private scratch and clear the attempt; process-death partials are not recovered as evidence. No additional policy call occurs. Wall-clock caps remain timing dependent; viewing overhead is not claimed to preserve wall-clock-capped trajectories.

Acceptance pending: timer fires while a policy is blocked and no new rows arrive; attach/detach/multiple viewers/overflow/mid-game selection; exact canonical bytes with and without selection; concurrent row/segment/finalization/close; cancellation/unwind cleanup; disk/create/encode/sync/rename errors; compact capture; long-lived weak registration pruning; selected/unselected RSS and throughput; actual dirty-to-file-sync p95/tail with many selected games and slow disks. No tests were added or run. Offline workspace/all-target compilation and warnings-denied Clippy passed at this checkpoint; final combined build/schema/format checks are recorded below. Q54/Q56, deterministic behavior and native desktop gates remain unpassed.

### W06 paged card and deck report statistics checkpoint (2026-11-04)

Read saved report structs, report identity validation, rate/distribution projections, query workers, reconnect-safe requests, managed MCP and CLI. Changed workspace report DTOs/requests/results, `runtime::reports` and `reports/decks.rs`, service query routing/capabilities, client read retry classification, managed tool instructions and CLI. Existing report/replay/spec/bundle schemas and estimators are unchanged. New read-only methods are `reports.cards` and `reports.decks`; managed MCP forwards them through the typed workspace tool without loading its own engine or making model calls.

Both methods require run/configuration IDs and `viewer: workspace_owner`, with optional exact deck filter, cursor and page size 1–500. Cards additionally accepts literal card-name search using Unicode lowercasing. Filters are limited to 256 UTF-8 bytes. Configuration IDs must belong to the frozen spec. Separate strict cursor shapes bind workspace/run/job revision/viewer/configuration/filters and use deck/card tuple or deck-only boundaries. Cursors are capped at 4 KiB; JSON result size leaves 4 KiB headroom under the transport frame cap, including escaped request-ID overhead. Oversize responses ask the caller to narrow filters/page size; no silently truncated rows or invalid next cursor are returned.

Card pages use `kind: per_card`, deck/name order, total `matching_cards`, source confounding note and the original seen/cast/dead, GIH/opening-hand/cast-win, IWD/q-value and first-cast distribution fields. Source rows are sorted by references before projecting only the page; duplicate configuration/deck/card keys are corruption. Rate denominators/numerators are exact `U64` decimal strings and zero-sample estimates/intervals are null. Optional source statistics remain optional; no new intervals, resampling, causal claims or chart drilldowns are inferred.

Deck pages use `kind: per_deck`, exact deck order and total `matching_decks`. They combine saved policy recipes/component counters/share/errors, interaction averages and mana averages/missed-land-drop rates. Policy counters use decimal-string `U64`; average denominators are not invented when the source does not store them. Global recorded flags identify present policy/interaction/mana sections; missing per-deck objects remain null. Duplicate policy keys are corruption. Separate `availability` states are pending, failed, not applicable, not recorded and available. An available zero-match result retains recorded flags and differs from absent metrics. Opening-hands configurations are not applicable for these game-metric sections.

CLI examples: `kiln jobs cards RUN --workspace PATH --config-id CONFIG --deck DECK --search NAME --page-size 100 --json` and `kiln jobs deck-stats RUN --workspace PATH --config-id CONFIG --json`; both support `--cursor`. The service runs them in the existing two-query-worker budget, independently of index catch-up/failure. Reconnect retries only the exact read request. The shared saved-report loader checks regular directories/files, a 32 MiB input bound and frozen report identity. That complete source parse, frozen-input decode and per-card reference sorting remain resident; paging does **not** solve report source memory or provide query cancellation. No new chart IDs or card-fact game-index filters are advertised.

Acceptance pending: all modes, missing/disabled metric sections, pending/building/failed/ready reports, zero denominators, max-u64 counters, exact projection values/notes, sorted stable pages without gaps, cross-method/config/viewer/filter/revision cursor rejection, Unicode/empty/no-match search, duplicate/corrupt/oversize reports, escaped response IDs, both-worker contention, transport reconnect and actual latency/RSS. No tests were added or run. Compilation/Clippy evidence is static only. Next work: cancellable view operations, saved-report retry and remaining corpus-sized statistics; desktop integration remains gated by W00b dependencies.

### W05/W06 explicit report retry checkpoint (2026-11-04)

Read durable mutation hashing/acknowledgements, report transitions/startup recovery, executor run locks, frozen preparation/report staging and service drain/admission. Added `reports.retry` using `JobMutationParams`, a report-building managed digest, `ManagedExecutor::retry_report`, a service completion/worker path, reconnect-safe request handling and `jobs retry-report`. This supersedes earlier statements that report retry is available only through synchronous execution. Saved originals, outcomes and legacy artifact schemas are unchanged.

The owner sends run ID, expected revision and durable idempotency key. A previously acknowledged exact body/key returns its original saved job before busy/drain/state/build checks and never starts another builder. New attempts require a complete job with a pending/failed report and the matching installed engine/data identity. An active executor, another retry builder or draining service rejects admission before a mutation. Stale revisions fail explicitly. Durable `report_status: building` is acknowledged before scheduling; a subsequent thread-creation failure marks the current report failed while preserving the original acknowledgement. Poll `jobs.get` for fresh state; command acknowledgements can be older than later progress.

One explicit retry thread runs at a time, reserves no simulation slots and takes the same `.execution.lock` as a run. The report-only entry point cannot enter the game's task loop. It prepares frozen metadata/recipes (including playbook compilation), checks identity, audits original bundles, and invokes the existing saved-record staging/report path. It does not select a policy, apply choices or regenerate a game. Initial preparation still requires matching engine/card data and may fail; retry across arbitrary engine builds is not advertised. Normal first-time report generation inside executor completion remains separate and is not globally serialized by this retry cap.

Worker errors/panics move a still-complete/building report to failed; original corruption found during audit retains the existing artifact-recovery failure semantics. Report status is visible through existing job notifications and report queries. Service stop refuses new retries and drains an admitted one. Startup changes complete/building reports to complete/failed with a new revision, without scheduling any work. Old duplicate keys still return the old acknowledgement after restart; a user choosing another attempt uses a fresh key and observed revision. A ready report is not force-rebuilt. Query cancellation and report-generation cancellation remain pending.

CLI: `kiln jobs retry-report RUN --workspace PATH --expected-revision REV --request-id KEY --json`. Managed MCP forwards `reports.retry` through its existing typed tool; it makes no provider request. Evidence is compilation/lint only until the combined record below. Required acceptance: failed/pending/ready/non-complete state handling; unchanged original bytes/counts and zero new policy calls; exact report equivalence; duplicate/lost reply during build/ready/drain/restart; different-method/key conflict; stale revision; busy builder/run-lock collision; identity/preparation/audit/write/publication/thread/panic failure; shutdown drain; process death before/after durable admission/derived publication; explicit fresh-key retry. No tests were added or run. W04/W05/W06 behavioral completion is still pending.

### Combined static/build record for timed writes and report extensions (2026-11-04)

After the selected pending-write timer, paged card/deck statistics and explicit report-retry changes, `cargo build --offline -p kiln-mtg`, `cargo clippy --offline --workspace --all-targets -- -D warnings`, `cargo fmt --all --check`, `cargo run --offline -p kiln-protocol --example export_workspace -- --check`, `node --check ui/src/lib/protocol/workspace.ts` and `git diff --check` passed. Generated schemas and declarations are current. No tests were added or run, and no functional simulation/service run, model request, latency/RSS measurement or desktop build was performed for these changes. These checks establish compilation/lint/schema consistency only. All behavioral, statistical, privacy and performance acceptance cases above remain pending.

Next independent implementation work includes operation/query cancellation and remaining corpus-sized report/history storage. W07 production desktop and later play/friend interfaces remain incomplete; W00b native dependencies/measurement are still blocked. Terminal subscription agents remain external; Kiln has no automatic API billing fallback.

### W05/W06 replay-seek cancellation checkpoint (2026-11-04)

Read operation DTO/result disambiguation, replay worker admission/retention/drain, original verification/checksums, replay-input spill/decision iteration, historical reconstruction and board projection. Changed `workspace::{mod,service}`, runtime `cancel.rs`, `replays.rs`, artifact `{mod,read,decision_rows,event_index,replay_input}.rs`, service dispatch/completion/capabilities, client safe-retry classification, managed MCP instructions and CLI. Legacy library seek/verification/query methods keep their signatures and delegate to controlled variants with cancellation disabled. Original game/replay/report schemas and game rules are unchanged.

`operations.cancel` takes the same strict `{operation_id}` shape as `operations.get`; capability `operations.cancel:replay_seek` scopes its initial support. Its result has mandatory `kind: cancel_request`, operation ID, current status and `cancel_requested`. The result variant precedes optional-field operation results so an acknowledgement cannot deserialize as a validation result. A running seek sets an atomic flag and remains running until the worker exits. Repeated cancellation is idempotent in effect, with a current acknowledgement rather than a durable saved response. Terminal operations return `cancel_requested:false`. Preparation operations return invalid transition; unknown/expired/old-epoch IDs return not found. There is no simulation/job mutation.

Cancellation checks run during 64 KiB checksum reads, inventory entries, buffered manifest/record/event-index/replay input reads, concessions, between original choices, and around owner board projection. Readers return a non-Interrupted I/O failure to avoid standard retry loops; controlled entry points normalize a signalled flag to `OPERATION_CANCELLED`. Partial input/scratch/engine/snapshot values drop on return. Successful seeks still verify the full original and final hash, not only the requested prefix. No policy is constructed or selected to reconstruct a view.

Each replay operation owns its cancellation flag. The actor rejects a late successful result when cancellation was accepted before its completion processing; final state is failed with `error.code: OPERATION_CANCELLED` and no board. The existing single worker count releases only on actual exit. Service stop requests cancellation, then drains. Completed replay/preparation result retention now starts at completion, so long work does not expire its result immediately on finishing; the existing ten-minute/size/count limits remain. CLI: `kiln jobs cancel-operation OPERATION --workspace PATH --json`. Managed MCP forwards the typed method. Disconnecting the request that created an asynchronous seek still does not cancel it.

Limitations: current filesystem/SQLite calls, setup/engine application, pool hashing, bounded board conversion and serialization cannot be preempted in their middle. No latency guarantee or seek cache/memory gate is passed. Report-builder/preparation cancellation remain pending. Required acceptance: before/during checksum/input/setup/concession/choice/projection/encoding; accepted cancel racing with completion; repeat/terminal/unknown/expired/cross-epoch IDs; worker-slot retention/release; service stop; zero additional policy calls; unchanged originals/job counts; full verification on uncancelled success; no partial board retained; cleanup and actual tail latency/RSS. No tests were added or run.

### W06 synchronous view-query cancellation checkpoint (2026-11-04)

Read connection reply waits/EOF handling, SQLite deadlines, report-source reads/projection loops and client reconnect/frame assembly before changing `client::{local,unix}`, service `{unix,observers}` and runtime `{queries,reports,reports/decks,cancel}`. Capability `queries.cancel_on_disconnect` advertises owner read-query cancellation; no synchronous request/result schema changed.

Each service connection now owns a separate query flag. While waiting for a worker reply it probes peer EOF nonblockingly every 50 ms using peek, without consuming pipelined bytes or changing socket mode. EOF/error/timeout/connection drop signals that query flag. Both directions must stay open until the response; write half-close means the dedicated view is abandoned. Enqueued durable job commands, asynchronous seeks, background indexing and report generation do not observe this flag and retain their explicit lifecycle. The actor remains free while workers run.

Controlled game/log/chart methods combine the flag with the existing eight-second SQLite progress deadline and 500 ms query busy timeout, then clear the progress handler and normalize explicit cancellation separately from deadline errors. Controlled report/ card/deck methods check before source work, during file reads and projection loops and after results. Card-reference sorting and the bounded whole-report JSON parse remain non-preemptible internally, with checks around them. Closing the caller does not mutate statistics or make partial pages available; query worker counts release after actual return. Existing library methods remain uncancelled wrappers.

`Client::query_cancellable(self, &Request, &AtomicBool)` consumes a dedicated connection. It accepts only games/logs/charts/report read methods, requires the advertised capability, preserves partial frames with 50 ms socket polling and the existing ten-second framing/response bounds, and closes on a signalled flag. It never reconnects or replays that obsolete read. Mutation, seek creation and index-preparation methods are rejected before sending. Ordinary client durable retries remain unchanged. A future renderer holds an `Arc<AtomicBool>` per view and guards view-generation identity before applying a result completed before cancellation; no desktop integration is claimed here.

Limitations: initial index open/migration/lock waits can still take their existing timeout; an active filesystem/SQL call, frozen-input decoding, bounded report JSON parse/sort or serialization may delay release. This does not stream the 32 MiB source report or solve corpus-sized statistics. The EOF probe is implemented for macOS/Linux, with an explicit unsupported fallback on other Unix targets; native/other-platform behavior remains unverified. Required acceptance: cancellation before send/queued/in SQL/in source read/in projection; partial response framing and late result; peer EOF/reset/half-close/timeout; no automatic reconnect after cancel; subsequent queries after handler cleanup; slot release under contention; no job/index/report-builder/async cancellation from transport loss; normal request correlation/retries; actual control/query latency and RSS. No tests were added or run.

### W05 startup control-recovery memory checkpoint (2026-11-04)

Read `Registry::recover_interrupted`, job persistence/order/revisions and all startup callers. It previously loaded every raw job JSON string, then every decoded job, before applying recovery. Changed `registry.rs`, service startup and standalone workspace run/resume startup. The existing collecting `recover_interrupted() -> Vec<Job>` API remains; new `recover_interrupted_discard() -> ()` is used by hosts that do not consume the list.

Recovery scans every job in stable primary-key order using keyset pages, not offsets, with at most 128 raw rows and a 1 MiB raw-page budget. The first row is allowed even when oversized so scanning always advances. One fetched lookahead/decoded job can exceed that budget; this is a bounded number of rows, not a new maximum job-size promise. First-page SQL has no lower bound, ensuring invalid empty/null keys are not silently skipped; later pages seek strictly after the last processed key. The read cursor drops before updates on the same connection. Job IDs never change. Every stored JSON row is still parsed, and a decoded run ID that differs from its registry key is explicit corruption rather than an update to a different row.

One immediate transaction preserves all-or-nothing recovery. Running/pause-requested/cancelling jobs become interrupted with the same reason/revision behavior; complete/building reports keep completed game state and become failed reports. Queued/terminal jobs remain unchanged. No model, game, report, policy or worker is started. Late corruption/I/O/database/revision failure rolls back prior pages. The service/standalone path retains no changed-job vector; compatibility callers deliberately retain returned changes in the old order. Startup still scans all jobs and holds its transaction until completion, before serving clients; its CPU, lock time, cancellation and peak RSS acceptance are unmeasured.

Required acceptance: empty/single/multi-page registries; 127/128/129 boundaries; raw text just below/at/above 1 MiB; one oversized row and lookahead; mixed states/report states; exact revision/order/count equivalence between collecting/discard paths; unchanged IDs/queued/terminal rows; malformed JSON/empty/null/mismatched keys; late failure/rollback; repeated startup no-op; large histories and concurrent ownership refusal. No tests were added or run. This improves startup allocation scope, not the default engine history or statistical memory gates.

### Combined static/build record for cancellation and startup paging (2026-11-04)

After replay cancellation, dedicated read-query cancellation and paged startup recovery, `cargo build --offline -p kiln-mtg`, `cargo clippy --offline --workspace --all-targets -- -D warnings`, `cargo fmt --all --check`, workspace schema generation/check, `node --check ui/src/lib/protocol/workspace.ts` and `git diff --check` passed. No tests were added or run. No functional service/replay/cancellation scenario, fault injection, throughput/RSS/deadline measurement or native GUI build was performed. The checks establish compilation/lint/generated-artifact consistency only; the behavioral, privacy, statistical and performance gates remain pending.

Next unblocked implementation areas include report-generation/preparation cancellation and remaining corpus-sized report/history/inventory structures. W07 desktop, playable sessions and friend matches remain incomplete; the native measurement gate still lacks dependencies and measurements. No provider requests or automatic API billing fallback were introduced.

### W05/W06 retry and partial-index corrections (2026-11-03)

Static review identified and corrected a managed-resume deduplication ordering issue: acknowledged retries are now resolved before active-worker/drain admission checks. Managed mutation hashes cover the actual wire method/parameters, excluding service-injected engine identity, so a service rebuild does not change the body of a retry. Legacy service hash records remain recognizable using the original returned job identity. Acknowledged submissions can also recover their prior response while the service is draining; new work is still refused.

Index schema v3 stores indexed-game counts transactionally with game rows/revisions. Control/readiness checks are O(1) metadata lookups instead of scanning all indexed games. New registry connections at the current schema verify workspace identity without taking a migration write lease. Game pages now expose optional indexed/committed/completeness fields; chart finality requires the index to match durable counts. This allows inspection during large ongoing runs rather than waiting for complete catch-up. Log reads and replay seek check the authoritative committed key/hash; orphan publication remains unavailable until artifact recovery adopts it. A derived index ahead of a restored registry reports recovery required rather than presenting those rows as current committed observations.

No additional behavioral tests were run; compile/lint/schema checks remain the available evidence. Required follow-up scenarios include retry during drain/resume, retry across service rebuild using legacy records, partial-index pages/chart denominators, backup/restore index skew and original-ledger replay gating.

## Proposed repository map

| Area | Proposed files or existing seams |
|---|---|
| Wire DTOs | `crates/kiln-protocol/src/workspace/{mod,jobs,events,queries,reports,replays,service,scalars}.rs`; schemas under `schemas/workspace/` |
| Runtime | `crates/kiln-runtime/src/{lib,workspace,executor,live_logs,scheduler,storage,registry,queries,reports,replays}.rs`, `artifacts/` and `reports/`; future sessions module |
| Service | `crates/kiln-service/src/{lib,unix,observers}.rs`; Windows transport pending |
| Typed client | `crates/kiln-client/src/{lib,unix,local,launch,subscriptions,log_subscriptions}.rs` |
| Sim extraction | `kiln-sim/src/experiment/{store,play,inspect,report,stats}.rs`; keep domain behavior shared |
| Existing frontends | `kiln-mcp/src/lib.rs`, `kiln-mtg/src/{main,mcp,sim,game,judge}.rs` |
| Original trace/events | `kiln-engine/src/{replay,events,describe,view,engine,decision}.rs` |
| Desktop | `crates/kiln-desktop/`, `ui/src/` as specified in screen contract |
| Future validation | Protocol/transport/registry tests near those crates; screen interaction fixtures in `ui/`; no real provider default |

These paths are an ownership map, not a demand to create empty modules. Create files only when their task needs them. Keep desktop optional so a headless build does not install UI tooling. No change to card data distribution: fixture content is synthetic, real assets remain fetched locally.

## Tasks, dependencies and completion evidence

### W00b frontend dependency checkpoint (2026-11-04)

The user resolved and installed the frontend dependencies. `ui/package.json` now
pins exact versions and `ui/package-lock.json` records the installation; use
`npm ci --prefix ui` to reproduce it. `npm run check --prefix ui` passed with zero
errors and one board scroll-region accessibility warning; `npm run build --prefix ui`
passed (125 modules, approximately 62 kB JavaScript before gzip). This supersedes
earlier statements that the frontend dependencies were unresolved or the frontend
was unbuilt. The board warning still needs accessibility review.

The native Tauri dependency remains unavailable in this environment: offline
checking found no cached `tauri`, and online checking encountered crates.io DNS
failures inside and outside the sandbox. Native hosts, native lockfiles and
measurements remain outstanding. See `ui/README.md` for host fetch/run commands.
W00b remains pending; frontend compilation establishes no native performance,
screen-reader or framework acceptance result. No tests were added or run.

### W00b fixture navigation and observation correction (2026-11-04)

- Fixed `VirtualTable.svelte` positioning to subtract the 10,000-row window base;
  later windows previously positioned rows far outside the local scroll range.
  Endpoint jumps now wait for the new DOM scroll height and reject stale jump
  completion. Exact seed generation and bounded mounted rows are retained.
- Replaced the board's focusable passive region with a virtual grid that has
  actual arrow/page/Home/End selection behavior, row/column positions, a mounted
  active descendant and visible selection. Controller changes reset selection;
  selection is a fixture interaction only, with no engine/game action.
- Capture now changes the active table/chart/board workload instead of switching
  chart/board tabs. Scripted endpoint captures choose the opposite endpoint from
  the current selection, including after keyboard navigation or controller filters.
- `kiln-ui-measurement/2` identifies workload/action per sample and summarizes
  only matching groups (minimum 20 samples; total retention 4,096). Keyboard
  navigation is separate from scripted jumps. Pending sample identity is captured
  before awaiting frame scheduling; a later case or instrumented action discards
  stale completion. Hidden-document Svelte samples and observations taking over
  two seconds are excluded. This exclusion biases tails; no latency gate is passed.
- Updated egui source to retain pending workload/action identity, use two requested
  follow-up frames, mutate chart/board capture workloads, account for table row
  spacing in jumps, reserve declared row heights and avoid table key handling
  while a text widget wants keyboard input. Board jump offsets are applied only
  when requested, preserving subsequent manual scrolling. Native changes have
  formatting evidence only and remain uncompiled due missing dependencies.

Evidence: frontend Svelte/TypeScript check passed with zero errors/warnings;
production Vite build passed (125 modules, approximately 66 kB JavaScript before
gzip). Rust formatting passed for the egui workspace. No tests, browser/native
interaction runs, screen-reader checks or performance measurements were run.
The earlier board compiler warning is resolved; accessibility acceptance remains
pending. Native Cargo fetch still fails crates.io DNS inside and outside the
sandbox. `ui/README.md` records manual measurement steps and remaining candidate
limitations. W00b and W07 remain pending; prototype compilation is not production
UI completion or a native framework decision.

### W05 preparation cancellation phase (2026-11-04)

`operations.cancel:spec_preparation` extends existing operation cancellation to
spec preparation, using a worker-owned atomic flag. Controlled input reads and
preparation boundaries stop obsolete work; late completion is checked on the
service thread before token pinning. Running cancellation retains the one-worker
admission slot until actual completion, and terminal cancellation does not revoke
an already issued token. Service stop signals preparation cancellation. Preparation
uses a fallible named thread builder; spawn failure records a terminal error and
releases admission. Existing uncancelled library entry points are retained.
No policy choice or provider request is made. Current parsing/compilation/hash/OS
calls remain non-preemptible; referenced input size is not yet bounded.

Evidence: offline workspace/all-target compilation passed; no tests were added or
run. Required acceptance remains cancel before admission/read/compile/completion,
repeat cancellation, completed-token behavior, completion/cancel ordering, thread
spawn failure, service drain, and measured control latency. Native dependencies
still fail crates.io DNS; this phase does not complete W00b/W07.

### W05 bounded preparation admission phase (2026-11-04)

New `runtime::preparation::InputBudget` limits newly prepared encoded spec JSON
to 8 MiB, each referenced UTF-8 file to 8 MiB, and combined encoded spec/file
content to 32 MiB. Counting serialization avoids an extra JSON buffer. Bounded
reads detect growth beyond metadata; repeated category paths are read once.
Nonregular inputs are rejected, with nonblocking Unix open so FIFO input does
not stall before metadata inspection. Existing frozen jobs retain their prior
contract; these checks apply to new preparations only. This bounds input content,
not aggregate RSS or parser/compiler call latency. Limits and typed errors are
recorded in the runtime contract.

Evidence: offline workspace/all-target compilation passed; no tests were added or
run. Acceptance pending exact byte limits, encoding expansion, repeated/cross-kind
paths, invalid UTF-8, file replacement/growth, FIFO/device/directory inputs, abort
mid-read, no partial token, and actual preparation memory/latency.

### W04/W06 cooperative recovery and report drain phases (2026-11-04)

Controlled artifact traversal and registry reconciliation poll cancellation during
publication-lock waits, directory/file validation and SQLite audit work. The
controlled registry wrapper clears its progress callback and treats cancellation
as discarded scratch work, not evidence corruption/job failure. Original writes
remain atomic; completed reconciliation is not undone by a late cancellation.
`RunControl` now has a preparation/recovery halt flag shared by pause/cancel.
Managed cancellation in these phases resolves the requested stopped state; pause
still drains already-started simulations, whose decisions see only cancellation.

Controlled report entry points preserve legacy uncancelled wrappers. They check
saved-record loading, configuration boundaries, JSON/CSV/text writes and atomic
projection copies. `retry_report_controlled` also controls preparation/audit.
Service stop signals explicit retry workers and the report phase of active jobs,
retaining admission until exit. Complete original games remain complete; interrupted
reports become failed for explicit retry. Individual projection files remain atomic,
not the whole output set. Named temporary files now remove ordinary failed copies.
No public report-cancel RPC was added. Current config/bootstrap/sort/Markdown or
compiler/OS/registry calls still limit responsiveness; corpus-sized report memory
remains. Compatibility output/statistical semantics are intended unchanged, with
behavioral equivalence pending.

Evidence: offline workspace/all-target compilation and warnings-denied Clippy
passed. No tests or runtime/performance scenarios were added/run. Acceptance
required: cancellation at lock/traversal/hash/scratch/commit boundaries, rollback
and progress-handler cleanup, concurrent control/publication, pause-versus-cancel
semantics, stop during report preparation/calculation/serialization/publication,
exact report equivalence with cancellation disabled, staged-file failures, ready
report races, retry after restart, worker admission and actual latency/RSS.

### W06 indexed win-rate and scheduling phases (2026-11-04)

Implemented capability-gated `deck_win_rate`/`seat_win_rate` chart IDs with exact
indexed counts and the existing Rust Wilson/four-decimal rounding functions.
Shared game filters add exact participating-deck and positive one-based seat
selection, included in cursor identity and exposed by the CLI/MCP. Rate points
carry wins, denominator, nullable estimate/interval and an exact denominator-game
filter; zero-n points have no drilldown. Deck observations deduplicate duplicate
seats per game; seat observations retain the seat identity. Synthetic opponents,
caps and unplayed observations are excluded as specified; draws/losses remain.
One frozen configuration and the recorded metric gate are required. Limits,
read-query cancellation and revision pinning apply. Chart completeness now stays
preliminary during index lag even after job completion. Schemas/TS regenerated.

Added one workspace-wide FIFO report-construction lease shared by automatic
reports/retries, with cancellable waiting. This limits concurrent full-corpus
statistical allocations, not a single report's corpus growth. Simulation pools
are released first. Waiting job threads/prepared experiments remain resident; a later dispatcher
phase separates simulation admission while retaining the total-thread bound; CPU isolation is not established.

Evidence: offline workspace/all-target compilation and warnings-denied Clippy
passed at this phase; generated frontend types passed Svelte/TypeScript checking.
No tests/runtime cases were added/run. Acceptance required all modes, no records,
all caps, draws/losses, duplicate decks/seats, metric gating, exact report parity,
one-based filters, source and interval rounding, drilldown totals, cursor/revision
conflicts, lagged indexes, 500-point/response limits, cancellation and measured
SQLite memory/latency. Report admission requires contention/FIFO/cancellation,
panic cleanup, automatic/retry concurrency and actual RSS/throughput evidence.

### W05/W06 inner cancellation and bounded transport phases (2026-11-04)

Indexing cancellation now reaches original checksums, compressed choice reads,
event index/segment decode and row insertion; interrupted whole-game transactions
roll back and prior index rows remain committed. Catch-up-head replay is idempotent
after commit/cancel races. Service drain suppresses expected cancellation as an
index failure. Indexed choices validate player/controller bounds. Controlled
experiment preparation now checks between decks/variants, scripts/compilation,
pool construction and card/configuration mapping. Legacy entry points remain
uncancelled. A current validator/compiler/pool or SQL/OS call can still delay exit.

The shared local encoder bounds bytes while serializing, before writing a frame.
Notification queue and replay-retention bounds use the encoder too. Oversize
responses receive a structured resource-limit failure with the original request
ID. Oversize local requests send no partial bytes and are not transport-retried.
Already committed mutations are not rolled back by a reply-size failure; exact
keys must be retained. Source DTO memory and allocator overhead remain separate.

No tests/process/runtime scenarios were added/run. Acceptance pending interruption
at every decode/insert/commit/head boundary, exact uncancelled indexed row order,
malformed actor IDs, read and lock errors, restart catch-up, multiple-script/deck
cancellation, exact frame-boundary/escaping cases, no partial oversize frame,
notification overflow, structured response fallback, normal transport failures,
mutation acknowledgement recovery and actual latency/RSS.

### W06 final saved-report chart phase (2026-11-04)

Implemented `mulligans`, `opening_features`, `paired_delta` and
`loss_destinations` chart capabilities through the report worker path. They use
saved rates/intervals/counts, pin job/report revision, and avoid log-index opening,
catch-up and index-error dependencies. Source state maps to building/failed/ready
availability; unsupported game filters are rejected. Deck-series selection is
explicit. Mulligans label saved kept sizes and include caps as legacy statistics
do; opening features have no win interpretation; paired deltas retain paired
bootstrap and exact exclusions; loss destinations retain losing-seat conditional
counts and explicitly are not duel win rates. Source fields/units/interpretation
are specified in the logs/reports and runtime contracts. No game drilldown is
invented for unindexed feature/mulligan/pair/loss-seat membership. Maximum 500
points, read cancellation and response/source bounds remain. Added an optional
loss-destination count map to configuration report DTOs and optional point-level
paired exclusions; schemas/declarations must be regenerated after these additions.

Behavioral acceptance remains pending: all modes/metric gates/statuses, missing
kept-size metadata, zero denominators/usable pairs, source/rounding/interval parity,
A/B missing/capped pairs and base selection, repeated decks/seats, conditional
heatmap totals, revision changes, unsupported filters, large series limits,
corrupt counts/duplicates, index failure independence, cancellation and actual
memory/latency. No tests or runtime/performance runs were added/run in this phase.

### W05/W06 report admission, diagnostics and resource phases (2026-11-04)

Automatic report workers now transfer from simulation admission to retained
finishing controls after dropping simulation pools/leases. Another queued job can
start while reports serialize, with total active/finishing job threads capped at
32. A full advisory queue conservatively retains old admission. Finishing workers
participate in stop, idle protection and retry exclusion. Prepared experiments
and waiting threads remain resident; CPU isolation/throughput are not established.

Simulation/index/query/replay/connection thread creation now uses fallible named
builders alongside preparation/report retry. Failures release captured admission
and produce recoverable job failure, failed index/operation or typed query error,
without an OS thread-start panic killing the service. Report panic/start errors
now leave automatic report state failed rather than indefinitely building.

Added optional durable `report_error` to jobs/report pages/charts. It preserves
error code/retryability and at most 8 KiB valid UTF-8 message, clears on building/
ready, and records interruption/cancellation separately from complete original
games. Existing jobs/old acknowledgements remain readable; explicit retry is
required. Ready source configuration/count inconsistencies are rejected in the
new chart projection paths. Unavailable modes/metrics avoid full report parsing.
Query-index caches are configured to 2 MiB main/temp with file-backed temporary
work; these are not hard RSS/disk quotas. Disk-full/SQLite out-of-memory errors
map to resource limit. Generated contracts must reflect the additive diagnostics.

Evidence at this phase: workspace/all-target compilation and warnings-denied
Clippy passed before the final diagnostic/schema additions; final combined record
below supersedes these partial checks. No tests or runtime/failure/performance
runs were added/run. Acceptance pending advisory order/full-queue behavior, mixed
simulation/report contention, stop/idle/retry races, thread-spawn failure for every
worker, permit cleanup, durable error recovery/UTF-8 limits, old-job decoding,
exact idempotent acknowledgement behavior, SQLite resource failures and actual
memory/throughput/control latency.

### W05/W06 explicit report cancellation phase (2026-11-04)

Implemented `reports.cancel` and `kiln jobs cancel-report` using revision/key-checked
durable intent. A building report stays building with additive
`report_cancel_requested` until cleanup. Ready publication checks that intent
atomically; accepted cancellation wins over a late ready attempt, while an already
ready/failed complete report is a no-op acknowledgement. Pending reports reject
cancellation. Worker cleanup records OPERATION_CANCELLED and clears intent without
changing completed games. Explicit retry clears old errors/intent; restart retains
a cancelled-report outcome. Original idempotency acknowledgements are returned
without signalling another later report generation on an old request replay.
Service adapters, client safe retry, MCP guidance and schema sources are updated.
No new report-status enum value or hidden simulation/provider action is introduced.

Evidence: offline workspace/all-target compilation and warnings-denied Clippy
passed before the final prior-ack guard adjustment; final combined record follows.
No tests or runtime scenarios were added/run. Acceptance required cancellation
while queued/preparing/auditing/calculating/publishing, Ready/cancel transaction
races, repeat keys after explicit retry, old-job decoding, separate run controls,
terminal/pending handling, process crash and cleanup/admission latency. A current
bootstrap/configuration/OS call can still delay exit; this phase does not pass a
cancellation latency gate.

### W06 controlled statistical bootstrap phase (2026-11-04)

Added controlled median and paired-mean bootstrap entry points and controlled
frequency-distribution summaries. They check cancellation per resample and every
128 draws. Managed game-shape/decision/per-card first-cast and A/B calculations
propagate typed calculation failure to report cancellation, without publishing
partial estimates. Uncancelled public wrappers retain their signatures. Seed
mapping, number/order of random draws, percentile selection and rounding are
intended unchanged; actual equivalence is not inferred from compilation.

Remaining delay includes sorting/select-nth, nonbootstrap aggregation/label scans,
above-2^53 frequency-mean fallback, current parser/compiler/Markdown and OS/SQLite
calls. Entire record and paired-data vectors remain resident. No memory or
cancellation latency gate is passed. No tests were added/run; acceptance requires
exact uncancelled report/bootstrap comparisons across zero/one/many/high-cardinality
inputs, seeds, ties and numeric ranges, cancellation in each inner calculation,
no partial ready report, durable cancel-versus-ready behavior, legacy wrapper
compatibility, and measured control latency/overhead/RSS.

### W06 partitioned managed report and card-retention phases (2026-11-04)

Added shared report assembly/artifact/CSV helpers and `PartitionedReport`. Managed
projection scratch is committed privately, then verified/read one configuration
at a time. Exact frozen names, counts, row hashes and keys are checked; private
scratch is never accepted as original evidence or resumed after a crash. A/B base
outcome/winner rows have independent checksums and disk lookup. Variant records
are dropped before bootstrapping the ordered differences through the same summary
function used by the legacy builder. Missing base scratch is an error, not a new
pair exclusion. Result ordering, opening-hand order and fastest-win hint ranking
are intended unchanged. CSV streams all verified original rows through the same
formatter; JSON/Markdown share their writer. No sample is truncated.

Shared `PerCardAccumulator` folds facts as records arrive, preserving tracked-deck
selection, first matching seat, cap exclusions, presence of zero-sample decks,
minimum-sample rules, seeded cast distributions and per-deck BH q-values. Lookup
visits actual unique deck labels rather than all configured variants per record.
The calculation copy drops its card-fact vector after folding; original SQLite
rows, bundles and JSONL/CSV remain intact. Legacy per-card reporting shares the
same fold/finalizer. One compact configuration record vector, current scratch row,
result structures, bootstrap distributions and ordered paired differences still
grow; legacy standalone reporting still retains all raw records. Q56 remains open.

Evidence: workspace/all-target compilation and warnings-denied Clippy passed for
the partitioned path and first accumulator integration; the later lookup/pruning
refinement requires the combined final checks below. No tests/runtime/RSS/throughput
runs were added/run. Required acceptance: managed/legacy report JSON/Markdown/CSV
byte/value equality in all modes; ordering/ties/Unicode; zero/one/many configs and
pairs; capped/missing paired counterparts; tracked/absent/repeated decks and facts;
no-fact games, minimum samples, q-values, seeded distributions, numeric limits;
scratch hash/key/count corruption and missing base rows; cancellation, injected
I/O failure and crash cleanup; actual memory/throughput and report-read size limits.

### W06 report reserve-check phase (2026-11-04)

Report staging, ordered JSONL, final JSON/Markdown/CSV and publication copies now
check the workspace disk reserve at cooperative checkpoints. Output formatting
uses a workspace-independent checkpoint hook shared with the legacy artifact
writer; the managed owner translates reserve failure to a typed resource limit.
Copy readers check every ~8 MiB; JSON/text output every ~1 MiB/flush; staging at
ledger pages and ordered-output byte checkpoints; CSV every 128 rows. Unknown
availability stops derived work with explicit report-retry guidance. Reserve zero
remains an explicit disable. Complete games/original artifacts stay intact.
These checks do not reserve space, bound current SQLite spills/large writes or
prevent competing apps from exhausting disk. Current calls/flushes can still fail;
report failure/ordinary scratch cleanup remains required. No disk/latency gate is
passed. No tests/failure-injection/performance runs were added/run. Acceptance
requires low/unknown/disabled reserve in every stage, concurrent volume use,
large rows/writes, ENOSPC/sync/rename failures, no ready partial report, correct
resource diagnostic, retry from originals and actual checkpoint overhead.

### W04/W06 operational timing and history phases (2026-11-04)

Registry schema 4 adds append-only progress entries (run/sequence index, immutable
entry UUID, revision/state, wide active-time/count strings). New jobs initialize
known zero active time; old jobs remain unknown. Admitted simulation execution
uses a monotonic clock; batch count/time commits are atomic, and a clean stopped
phase records a final point before reports. Queue/preparation/pause/report time
is excluded. Crash/unclean active failure and reconciled orphan work invalidate
unknown cumulative tails rather than backfilling or summing parallel CPU timings.
Previously recorded points remain historical observations. This is operational
provenance only; no deterministic report/input format or statistical sample changes.

`jobs.progress` returns bounded immutable pages with current job metadata and a
pinned upper sequence/entry UUID. Cursors bind workspace/run/viewer, reject stale
restored identity and validate boundary/order/canonical counters. The job can
advance independently of the pinned samples. Service/client/MCP/CLI forwarding
and cancellable read admission are implemented without log-index dependency.
Future GUI uses this source for run-progress traces; no graph UI or throughput
estimate/measurement has been added. Zero-duration intervals and unknown tails
must not produce invented rates. No raw replay or seat/public access is added.

Evidence: workspace/all-target compilation and warnings-denied Clippy passed for
the initial end-to-end timing/history source; final boundary/refinement checks and
schema/frontend generation are recorded in the combined checkpoint below. No
tests, migrations against actual workspaces, timing/process cases or benchmarks
were run. Acceptance requires schema 0–4 migration/backup/restore, count/time
atomicity, monotonicity, pause/cancel/resume/failed tail/recovery, zero-ms intervals,
legacy unknown timing, pagination under concurrent progress, restored/reused entry
sequences, malformed/out-of-scope cursors, old acknowledgement decoding,
cancellation/deadlines, exact source totals and actual I/O/RSS/control overhead.

### W02 schema-migration input-retention phase (2026-11-04)

The old schema-1 planned-count migration no longer collects every job/input pair
before updating. Migration and startup control recovery now share a raw keyset
pager: at most 128 rows/~1 MiB text, with one oversized first row/lookahead allowed.
The cursor drops before metadata updates; IDs remain stable; migration decodes one
frozen snapshot at a time. First-page scanning has no lower bound, so malformed
empty/null keys are not silently skipped. Stored job identity must match its row
key. Existing original acknowledgements are not rewritten. Schema migration
remains one atomic transaction; full scan/write-lock duration and one large input
remain unbounded. No migration/RSS/crash scenarios were added/run; acceptance
requires schema 0–4 paths, large/oversized inputs, page boundaries, malformed keys,
planned-count correction, unchanged acknowledgements, late rollback and measured
startup memory/lock time. This does not pass a migration performance gate.

### W05 job-list isolation and analysis-drain phase (2026-11-05)

`jobs.list` now uses the existing two-worker analysis admission budget and an
independent registry connection, keeping filtered workspace scans off the command
dispatcher. `Registry::list_controlled` keeps the original local entry point and
adds cancellation before work/per decoded job, an eight-second SQLite instruction
deadline, and a 500 ms busy timeout. The SQLite progress callback is removed on
completion; the normal five-second registry busy timeout is restored after list
and progress reads, including failure/cancellation. Page sizes remain 1–500; cursors are capped at 4 KiB and redundant
state-filter entries at 32. Revision-bound pagination and existing JSON encodings
are unchanged. `Client::query_cancellable` accepts this read method; cancelling a
list does not change job intent.

Service drain rejects new analysis reads, including requests from already
connected clients, and signals previously admitted reads through weak per-client
cancellation handles. Handles are coalesced by connection and expired handles are
pruned before admission; the service retains no unbounded per-query history.
Existing worker counts continue to hold admission and block shutdown until workers
actually exit. Current synchronous parsing/serialization/OS calls remain latency
bounds. This is cooperative drain, without a hard shutdown-time guarantee.

Compilation/lint evidence is recorded in the combined record below. No tests were
added or run. Acceptance remains large filtered scans alongside pause/cancel,
concurrent lists and other reads, cursor revision changes, disconnect/cancel races,
worker spawn failure, timeout/lock exhaustion, and shutdown with queued/active reads.
This does not complete W05 behavioral acceptance or W00b/W07.

### W06 saved-report structure and paging phase (2026-11-05)

Owner report reads now validate the saved report version/mode, exact frozen
configuration/deck membership, duplicate/missing rows, per-configuration planned
counts and job-wide committed/planned totals before projecting any page. A/B
summaries validate variant/base membership, uniqueness/completeness, pair counts
and basic win-denominator consistency. Zero-game simulation reports may omit
configuration rows, preserving the historical writer behavior; zero-hand reports
retain one row per deck. Membership uses ordered sets. Malformed report JSON and
structural mismatches return `artifact_corrupt`; no derived result is silently
repaired and no original is changed. This is structural checking, not numerical
recalculation, file authentication or evidence of statistical equivalence.

`reports.get` rejects an out-of-run configuration even before report readiness,
checks revision/viewer/scope cursors before opening the saved report, and bounds
incoming/outgoing cursor text at 4 KiB. A stale or invalid cursor can no longer be
silently ignored by a pending report response. Opening-hands card/deck reads
return `not_applicable` without parsing the entire saved report. The existing
32 MiB whole-report source limit remains; report parsing/projection is not a
fully streamed query architecture.

Compilation/lint evidence is recorded below. No tests were added or run.
Acceptance remains valid/zero-game datasets in each mode; altered JSON/version/
mode/count/configuration/pair summaries; stale/malformed/oversized cursors on
pending/failed/ready reports; no file read for mode-unavailable sections;
unchanged valid DTOs and originals; measured large-report latency/memory.

### W06 opening-hand report streaming phase (2026-11-05)

Managed opening-hand report generation now folds each verified saved record into
`OpeningHandAccumulator` instead of retaining a configuration's hand records.
The accumulator keeps exact hand/mulligan/feature counts, precomputes case-folded
configured feature membership and retains only one current case-folded hand.
Duplicate cards/features still mean presence, not extra observations. Existing
Wilson/r4 functions, deck ordering, first-record seating convention, zero-count
categories and hand-size rules are shared with the legacy report builder.
Zero-hand output still includes each configured deck and its feature keys.

`PartitionedReport::push_opening` accepts each streamed deck summary; runtime
checks each deck's planned count and completed run totals. Original SQL scratch,
JSONL and streamed CSV remain full-fidelity. No hand/card original is dropped.
Cancellation checks cover record, hand/feature and output-category boundaries;
current set/string/JSON/OS work remains synchronous. Memory still grows with
configured features, observed mulligan categories and final report output, but
opening-hand counting retains no vector proportional to the number of hands.
Other simulation modes still retain one compact configuration and A/B differences.

No tests were added or run. Combined compilation/lint evidence is recorded below;
exact output equivalence, Unicode/case/duplicate membership, empty features/hands,
mulligan/seating semantics, cancellation and actual RSS/throughput remain pending.
This does not pass Q56 or enable W07.

### W06 report reply-size counting phase (2026-11-05)

Saved card/deck page preflight now uses a capped counting JSON writer rather than
allocating an additional serialized page. It stops at the transport payload
budget (8 MiB minus 4 KiB envelope headroom), polls cancellation during writes and
returns the existing typed resource-limit guidance. Summary/configuration pages
use the same check, including large single-configuration sections. The final
service encoder remains authoritative for the whole response envelope and still
handles oversized replies without sending a partial JSON frame.

This removes a temporary encoded-page allocation; the decoded source report and
projected DTO remain resident, and checking plus transport encoding still each
visit the page. No hard RSS or latency claim follows. No tests were added/run;
acceptance remains exact cap/escaping/multibyte boundaries, interruption while
counting, serialization failure, envelope overhead and oversized source sections.

### W06 bounded card-page selection phase (2026-11-05)

`reports.cards` now scans saved card rows into an ordered map of at most
`page_size + 1` candidates, preserving lexicographic deck/card ordering and exact
full-filter match counts. Cursor exclusion happens before candidate selection;
a larger key cannot displace a required smaller key. Duplicate deck names and
card names are still rejected even outside the requested filter/page. The
per-deck duplicate-name set is discarded before the next deck; the query no
longer retains and globally sorts references for every card across all decks.
Search casing, rate projections, null behavior and cursor encodings are unchanged.
The full source report and largest deck's name set still remain resident.

No tests were added/run. Compilation/lint/build evidence is recorded below;
acceptance remains page concatenation against full sorted data, exact counts,
filtered/cursor boundaries, source exposure ordering, duplicate keys outside the
page/filter, cancelled scans and actual allocation/latency measurements.

### Combined static/build record for backend continuation (2026-11-05)

After the preparation/recovery/report cancellation, indexed rates and saved-summary
charts, report scheduling/diagnostics/resources, partitioned statistics/card folds,
operational timing/history, migration paging, job-list isolation/service drain,
saved-report structure/cursors, streamed opening counting, reply-size counting and
bounded card-page selection changes above, these checks passed against the combined source:

- `cargo build --offline -p kiln-mtg`
- `cargo clippy --offline --workspace --all-targets -- -D warnings`
- `cargo fmt --all --check`
- `cargo run --offline -p kiln-protocol --example export_workspace -- --check`
- `node --check ui/src/lib/protocol/workspace.ts`
- `npm run check --prefix ui` — zero errors and warnings
- `npm run build --prefix ui` — 125 modules; 66.01 kB JS (25.36 kB gzip), 9.60 kB CSS
- `git diff --check`

No tests were added or run. No service/simulation/restart/cancellation scenario,
fault injection, provider call, output-equivalence comparison, numerical analysis,
RSS/throughput/deadline measurement or native GUI execution was performed for
these phases. The checks establish compilation/lint/generated-artifact consistency
and frontend fixture builds only. Earlier foundation test records do not validate
these changes. W04/W05/W06 acceptance and all privacy/statistical/performance gates
remain pending. Native Tauri/eframe dependencies remain unavailable; W00b still
blocks W07 production UI. Portable exports, Windows transport and playable/friend
sessions remain unimplemented. The memory map above identifies remaining growth.

### W02/W06 frozen-input export phase (2026-11-05)

Implemented `runtime::input_export::{export,export_controlled}` and
`kiln workspace export-inputs RUN --workspace PATH --output NEW_DIRECTORY --json`.
This local owner command needs the service stopped, but no card DB/engine/policy.
It exports frozen registry content with portable nested policy/deck references,
source spec/provenance, exact digests/byte counts, separate source/portable hashes
and an explicit manifest completion marker. Portable outputs use a relative
default. Full runtime/output/publication limits are specified in the runtime
contract. No new dependency or protocol method is introduced. Existing paths are
never replaced; ordinary cleanup removes only this invocation's created names.
Reserve checks target the destination filesystem; stream writes poll cancellation.

No tests or CLI executions were added/run. Compilation/lint evidence will follow
this phase. Acceptance remains relocation with file/text decks and all nested
policy recipes, duplicate content/path aliases, exact maximum integer seeds,
changed/deleted source files, source/profile hash mismatches, all job states,
existing/symlink/missing-parent destinations, disk reserve/full/unknown failures,
unsupported hard links, cancellation/commit races, abrupt-exit publication and
unchanged original/job bytes. This is not saved-game scoped export, async service
export, import/restore or W07 completion. Automatic per-run metadata remains open.

### W02/W06 input-export verification phase (2026-11-05)

Added `input_export::{verify,verify_controlled}` and
`kiln workspace verify-inputs DIRECTORY --json`, with no workspace/card DB/policy.
Checks include exact inventory/digests, safe generated binding names, source
normalization/hash/profile, reconstructed frozen input hash and exact portable
rewrite/hash. Bounded readers reject nonregular/symlink files, with Unix
O_NOFOLLOW/O_NONBLOCK open flags. Export and verification share byte/expanded-text
limits; the exporter fails before final publication if its generated bundle
exceeds those limits. Full semantics and authenticity limitations are in the
runtime contract. No new dependency, import or original-job mutation is added.

Offline workspace/all-target Clippy with warnings denied passes. No tests, CLI
executions or exported-spec runs were added/run. Acceptance remains relocated
valid inputs; altered/missing/extra/symlink/FIFO files; malformed manifest/version;
path traversal; source/portable/profile/identity changes; digest/count mismatch;
limit boundary/growth/alias expansion; cancellation and unchanged originals.

Native dependency fetches were retried in and outside the sandbox this phase.
Both Tauri and eframe still fail DNS for index.crates.io; W00b/W07 remain blocked
on actual dependency availability/measurement, while backend work continues.

### W06 packed paired-outcome phase (2026-11-05)

Added `report::PairedOutcomeAccumulator`: four boolean pair combinations encode
in two bits per usable ordered pair, with exact win counters. Both managed and
standalone A/B builders use it. Public slice-based paired APIs remain compatible;
a shared indexed implementation keeps original observation positions, bootstrap
RNG/draw/resample order, integer summation, quantiles and r4 calculations. This
reduces pair payload storage from four bytes to a quarter byte, rounded to full
bytes, with vector capacity/metadata overhead. It does not bound pair storage or
change cap exclusions. Managed variant records still drop before bootstrapping.

No tests were added/run. Compilation/lint evidence will follow this phase;
acceptance remains all four outcomes, counts around byte boundaries, empty/all-
excluded/single/power-of-two/large sample sets, exact fixed-seed old/new report
bytes, cancellation and actual RSS/throughput. Statistical equivalence is not
established by compilation. Q56/W04/W06 acceptance remain open.

### W06 policy-provenance folding phase (2026-11-05)

Shared `PolicyAccumulator` consumes each original record's first matching seat
per deck, folds exact counter totals and preserves the first five distinct
seat-prefixed runtime errors. Recipe/base/default lookup, present-deck order,
cap inclusion and share/r4 calculations retain their source rules. Counters now
reject overflow. Managed report calculation records discard their policy maps
and error vectors after folding; original SQL/JSONL/CSV/bundles remain untouched.
`PartitionedReport::push_configuration_with_summaries` accepts these precomputed
results alongside optional cards; existing methods remain available. The legacy
builder uses the same policy accumulator. Counter-key cardinality, retained
message sizes and other configuration fields can still grow.

Offline workspace/all-target Clippy with warnings denied passes. No tests or
runtime/report comparisons were added/run. Acceptance remains seeded report
byte equivalence, mixed/absent counters, all-cap records, variant/default recipes,
repeated labels, distinct-error ordering/seat-prefix matching, overflow, cancelled
fold/finalize and actual memory/throughput. Compilation does not pass Q56 or the
statistical/behavioral gates.

### W02/W05 streaming identity-hash phase (2026-11-05)

Added private `runtime::json_hash`: compact serde JSON streams to SHA-256 through
a fixed 16 KiB buffer. Frozen snapshot/submission and registry submit/validated-
submit/action/managed-action digests use it, preserving tuple shapes, serializer
settings, SHA-256 and hex output. Both canonical and historical managed-mutation
digest paths were updated. `SubmitJob::input_hash_controlled` supports cancelled
export/verification hashing; uncancelled public behavior remains available.
No database version or wire/legacy schema changes. Input parsing/validation and
other encoded metadata copies remain separate memory costs.

No tests were added/run. Compilation/lint evidence follows; historical fixed
hash comparisons, every mutation/duplicate/retry route, large escaped/Unicode/
wide-integer input, interrupted buffer/final flush and measured memory/throughput
remain required. Compilation alone does not establish stored-key compatibility.

### W02/W05 job-list restore identity phase (2026-11-05)

Registry schema 5 adds unique transition identities. Historical rows receive
random 128-bit tokens in the migration transaction; new transitions use fresh
UUID-derived tokens. The column/index are installed before schema-1 migration
can call the transition writer. Job-list cursors bind the current transition
identity alongside numeric revision, workspace and filters, preventing sequence
reuse after restoring and branching from an older registry. Old/malformed/large
cursors expire for resnapshot. Frozen input/job schemas and old mutation replies
are unchanged. The existing v1 fixture's downgrade setup now removes later schema
4/5 additions so it represents v1; no tests were added or run.

Compilation/lint evidence follows. Required acceptance remains v0/v1/v2/v3/v4
migration, large history/collision/failure rollback, schema-1 count correction
ordering, old cursor expiry, unchanged paging, same-sequence restored branches,
concurrent state changes, SQLite lock/deadline behavior and backup/reopen.
No migration/process execution or timing measurement was performed.

### W02/W04 managed-run identity projection phase (2026-11-05)

Added `run_metadata::RunMetadata` (`kiln-managed-run/1`). The executor publishes
`workspace-run.json` after checking prepared/frozen identity and before admission,
and refreshes it within report construction/retry. It records frozen run/profile/
build/data identity plus distinct submitted/prepared-execution hashes and registry
input authority. Existing synced temporary-file replacement handles publication;
normal failure cleanup and cooperative cancellation use the shared paths. No
state/counts or authorization logic move from SQLite into this projection.
Historical runs are not eagerly rewritten. The standalone input-export manifest
is separately versioned; automatic per-run copied input files and parent lineage
remain open. Metadata I/O can fail an attempt/report without altering originals.

No tests were added/run. Compilation/lint evidence follows; acceptance remains
all modes/file/text/script inputs, source/prepared hash distinction, resume/retry/
ready legacy runs, forged/missing/symlink metadata, disk/full/write/sync failures,
cancellation/publication races, unchanged job/original authority, abrupt-exit
cleanup and startup/throughput measurements.

### W02/W06 input-export destination separation (2026-11-05)

Export rejects destinations inside the source workspace's reserved `.kiln` and
`runs` directories before staging/publication. Unix checks include protected
ancestor device/inode identity, covering filesystem case/symlink aliases; metadata
errors fail closed except absent roots. New reserved-name roots are rejected as
well. This prevents an owner-selected destination from adding files to original
bundle inventories or registry/service metadata. Nonmanaged project/export paths
remain allowed. No tests were added/run; path/case/alias/missing-root/permission/
concurrency behavior remains acceptance work. Compilation/lint evidence follows.

### W02/W04 frozen-input preparation guard phase (2026-11-05)

Added `InputSnapshot::check_job_controlled` to recompute the frozen input/profile
hash and compare engine/data identity and planned counts against the saved job.
Execution, both resume preparation routes, report retry and input export use it
before preparing or publishing metadata. A mismatch returns `artifact_corrupt`
without a policy call/new game. Buffered hash cancellation is preserved. This
closes a path where edited but valid frozen JSON could prepare under unchanged
build/data identity while carrying the old job hash. The registry is still
owner-trusted storage; this is consistency checking, not tamper-proof provenance.
Read-only projections retain their own validation rules.

No tests were added/run. Compilation/lint evidence follows; acceptance remains
valid old/new snapshot/profile hashes, every modified spec/input/profile/count/
identity field, migrated opening-hand counts, duplicate acknowledgements,
resume/report failure semantics, cancellation and no changed original evidence.

### W05 service-error retention phase (2026-11-05)

Unix service error construction, forwarded runtime command errors and final
protocol failures cap message text at 8 KiB of valid UTF-8 with an explicit suffix.
Typed code/retryability/field/revision metadata is preserved. Preparation/replay
operation records no longer retain giant error messages; original simulation
logs and report source data remain untouched. Upstream formatting may still
allocate a full transient error. No tests were added/run; exact byte/UTF-8 bounds,
small-message identity, retained operation errors, typed metadata and unchanged
originals remain acceptance work. Compilation/lint evidence follows.

### W06 byte-aware game/log paging phase (2026-11-05)

Indexed game/log page reads now stop at a 4 MiB stored-JSON/sort-key budget in
addition to the requested row bound. A borrowed SQLite lookahead is not copied;
a tiny sentinel preserves the existing cursor builder. Smaller byte-limited
pages retain exact full-filter matching counts and continue after the last
returned row, with no skipped observation. A single oversized row errors;
malformed oversized index keys and incoming cursors are bounded. Cancellation
checks cover copying and row decoding. No original/schema/filter/order changes.
Decoded DTOs, SQLite/source rows and final response buffers remain additional
memory costs. Row counts are maxima; clients must follow next_cursor.

No tests were added/run. Compilation/lint evidence follows. Required acceptance:
page concatenation at byte/count boundaries, exact last/empty pages, all filters,
large escaped/Unicode decision text, single oversize/key corruption, cursor reuse,
unchanged matching_total and ordering, cancellation and actual memory/latency.

### W02/W05 byte-aware job-list phase (2026-11-05)

Moved raw byte/count-bounded selection into private `sqlite_page` and reused it
for `jobs.list`. Stored job JSON/key bytes are capped at 4 MiB before DTO decoding;
short pages use the existing restore-aware cursor. Each decoded job ID must match
its stored ordering key. Legacy oversized reasons/acknowledgements are not silently
rewritten. Subscription snapshots still provide a cursor for remaining jobs.
Single oversized rows return resource_limit; invalid stored text/key is corruption.
No wire/database format change beyond the separately recorded v5 migration.

No tests were added/run. Compilation/lint evidence follows; acceptance remains
mixed small/large old jobs, byte/count/last-page boundaries, all state filters,
exact page concatenation, unchanged snapshots/mutations, restore cursors,
cancellation and measured memory/latency. Whole decoded DTOs, current SQLite row
and transport buffers remain additional costs.

### Combined static/build record for portable inputs and memory work (2026-11-05)

After frozen-input export/verification and destination separation, packed paired
outcomes, policy folding, streaming hashes, registry-v5 transition identities,
managed-run metadata, frozen-input preparation guards, bounded service messages
and byte-aware job/game/log pages, these checks passed on the combined source:

- `cargo build --offline -p kiln-mtg`
- `cargo clippy --offline --workspace --all-targets -- -D warnings`
- `cargo fmt --all --check`
- `cargo run --offline -p kiln-protocol --example export_workspace -- --check`
- `node --check ui/src/lib/protocol/workspace.ts`
- `npm run check --prefix ui` — zero errors and warnings
- `npm run build --prefix ui` — 125 modules, 66.01 kB JS / 25.36 kB gzip, 9.60 kB CSS
- `git diff --check`

No tests were added or run. The existing v1 fixture setup was adjusted for the
new schema, but not executed. No export/verification CLI scenario, relocated-spec
simulation, service/migration/backup/restore/restart/fault scenario, statistical or
hash equivalence comparison, numerical/performance/RSS measurement, provider
request or native desktop execution was performed. This is compilation/lint/
generated-artifact consistency and frontend fixture-build evidence only.

Both native Cargo fetches still fail index.crates.io DNS inside and outside the
sandbox. W00b toolkit measurement and W07 production desktop remain incomplete.
W04/W05/W06 behavioral/privacy/statistical/performance acceptance, full engine/
configuration memory bounds, Windows transport, async scoped artifact export,
playable sessions, friends and packaging remain open. No subscription tokens,
account scraping or paid API fallback were introduced. The next unblocked work
can continue backend query/report memory and transport/domain APIs; native GUI
work still requires its recorded dependency/measurement gate.

### W02 existing-workspace and identity-file phase (2026-11-05)

Added `Workspace::open_existing` and used it for local input export/resume; a
mistyped missing source no longer initializes an unrelated workspace identity.
Init/new-run behavior remains available. `.kiln` must be a regular directory;
concurrent creation is rechecked without following a raced symlink. Config reads
are capped at 4 KiB and detect growth. Unix config/lock opens use nonblocking/
no-follow flags and locks must be regular files (new lock mode 0600). Existing
OS init/lifetime ownership and canonical root aliases remain the authority.
No new dependency/schema or control operation is introduced.

No tests were added/run. Compilation/lint evidence follows; acceptance remains
existing/new/missing roots/configs, racing starts, stale lock files/process death,
symlink/FIFO/device/directory inputs, config size/growth/invalid version, permission
failures, canonical aliases and unchanged workspace identity/registry data.
This is an owner-trusted filesystem boundary, without hostile concurrent parent
replacement guarantees.

### Authorized local regression and equivalence verification (2026-11-05)

The user explicitly authorized Rust tests and deterministic local checks. This
supersedes the earlier no-test constraint for this verification work; earlier
static-only checkpoint records remain historical records.

- `env -u KILN_BLESS cargo test --offline --workspace`: **208 passed**, zero
  failures, three ignored entries. Two ignored entries are subprocess helpers
  exercised by parent crash tests; one is the preexisting diagnostic
  `trace_puzzle`. No golden fixtures were blessed. A sandboxed attempt stopped
  at localhost mock HTTP binding; the successful run was repeated with socket
  permission. Mock-provider tests use canned localhost responses, no provider.
- Eight new focused checks in `kiln-runtime/tests/workbench.rs` and
  `kiln-sim/tests/workbench_report.rs` pass: streamed hash byte equivalence,
  frozen-input guard/cancellation, portable export/verification and corruption,
  restore-branch job cursor expiry, byte-budget job paging without omissions,
  existing-workspace noninitialization, all four managed report modes versus
  the legacy builder, packed paired outcomes versus an independent old
  bootstrap reference, and policy folding semantics (some checks share tests).
- The first report-comparison attempt exposed an incomplete synthetic test
  fixture: it lacked Island for goldfish opponents. The test now extends its
  private mini corpus with Island. Product setup behavior and shared fixtures
  were not changed to accommodate the test.
- Actual detached service/CLI verification with the cached local card DB and
  passive policies completed eight games, returned the original acknowledgement
  for a repeated request, exposed paged game rows and checkpoint history, and
  returned null win estimates for an all-capped sample. This is deterministic
  service evidence, not a native GUI measurement or subscription login check.

`tools/workbench-smoke/check.py` now provides a repeatable local-only lifecycle
check with per-command evidence and a new isolated workspace. Its first run
found a real immediate-restart race: discovery removal precedes final workspace
lock release. The hidden service entry now retries **only WorkspaceBusy** every
50 ms for at most eight seconds; other initialization errors still fail
immediately. The launching command retains its ten-second connection deadline.
A long-lived unrelated workspace owner is never displaced. The final fresh smoke run passed all checks: 123 original log rows for game
zero, complete game/log paging, independent readers, chart counts, null
all-capped win estimates, pause/drain, a changed service epoch, resume after
deleting the private source deck, cancellation, and relocation verification.
Evidence is retained under `/private/tmp/kiln-smoke-20261105-c` (temporary, not
release artifacts). Its `summary.json` pins executable SHA-256
`f7decdcece88670257abd2e8939441742605d5467c47f1f7869a82fce545b863`.
The second attempt passed lifecycle checks but its harness failed to recognize
the exclusive CLI's busy message during export; that harness retry is fixed.
All verification services were stopped or had already reached idle shutdown.

These results do not complete the W04/W05/W06 performance, concurrency, remote
privacy, Windows transport, production GUI, packaging or native W00b gates.

### W06 decision-kind fold and W04 scheduler verification (2026-11-05)

`DecisionKindAccumulator` folds one configuration's decision map while saved
records stream from the ordering database. Managed calculation copies then
release each per-game map; SQL/JSONL originals are unchanged. Capped games
contribute, absent maps contribute nothing, keys retain lexical order, and
checked addition rejects overflow instead of wrapping. Configuration mismatch
and cooperative cancellation fail explicitly. Cardinality still grows with
distinct kind keys; this is not a hard memory bound for the whole report.

`ConfigurationSummaries` now carries optional precomputed cards, policies and
decision-kind counts into `PartitionedReport::push_configuration_with_folds`.
Existing entry points retain record-based fallback. `None` means compute from
records; an explicitly empty map means a recorded empty fold. Supplying a fold
for a disabled metric or game folds to opening-hands mode is rejected. The
legacy builder also uses the checked accumulator, preserving valid counts.

Focused decision tests cover caps, missing maps, u64 overflow, wrong
configuration and cancellation. The all-four-mode managed/legacy equality test
passes with decision metrics enabled. New scheduler tests exercise strict FIFO
with an unsatisfied large head, head cancellation allowing a smaller waiter,
80 concurrent whole-job lease admissions within a four-slot budget, invalid
slot counts and cancellation before admission. No performance target or
starvation-duration guarantee is inferred from those tests.

### W03/W06 opt-in event-archive regression evidence (2026-11-05)

New `kiln-runtime/tests/history.rs` checks run matching buffered/archived games
with the same offered choices. They cross multiple prefix boundaries and
compare engine hashes, results, pending decisions, owner/seat descriptions,
historical object definitions and causal lookup. Determinized probes detach
from host history and match buffered probes. Clones keep archive storage alive.
Unacknowledged release, wrong ranges, a replacement archive handle, and an
out-of-sequence append fail explicitly. Both checks pass.

The long capture regression uses four synthetic passive decks, a 400-turn
limit, metrics enabled and both detailed/compact retention. It observes actual
release beyond 4,096 rows, then compares the full original record, decision
rows, detailed event rows and saved-choice replay hash with buffered capture.
It passes. The first two-player fixture ended before the archive threshold;
the corrected four-player fixture asserts that a real release occurs. The
production threshold was not lowered for this test.

This is behavioral evidence for the opt-in archive interface. It does not
measure release-build RSS/throughput or certify every event's historical
visibility transition. Default managed capture remains buffered until those
remaining gates pass. No raw archive payload is a seat-safe API.

### W05/W06 owner replay CLI phase (2026-11-05)

`kiln jobs replay RUN --workspace PATH --config-id CONFIG --game-index N
--choice-offset OFFSET --json` starts the existing service replay operation.
Offset zero means setup; N means after N accepted original choices. The command
returns an operation envelope immediately. Poll `kiln jobs operation OPERATION
--workspace PATH --json`; cancel obsolete work with the existing
`jobs cancel-operation` command. Operation IDs belong to the current service
epoch, expire, and are not durable job IDs. Errors/limits retain the service's
existing structured semantics. This adapter never constructs a policy.

The result is workspace-owner analysis and includes private hands. It must not
be exposed to friend seats or public observers. CLI u64 arguments parse exactly;
transported offsets/counts remain decimal strings and board state hashes are
hexadecimal strings. A saved legacy replay's numeric `final_hash` must be
formatted as 16 lowercase hex digits for comparison.

### W04/W05 recovery, private startup files and CLI errors (2026-11-06)

The report-failure regression deliberately creates an unusable report.json
projection destination. Actual simulation still commits all four games and
finishes Complete with a Failed report and structured diagnostic. Removing the
injected destination and retrying rebuilds Ready while every simulation slot
is occupied. Original commit markers/inventories remain unchanged. A nested
second executor fails the same-run lock. The regression passes.

Startup now shares `kiln-client::local::{ensure_private_directory,
private_append_log}` between the explicit CLI and trusted autolauncher. A
metadata symlink is rejected before any target chmod; new directories start
0700. Diagnostic files open append-only at 0600 with O_NOFOLLOW/O_NONBLOCK and
file-descriptor ownership/type checks. Existing shared files and aliases are
rejected without truncating diagnostics. Bounded owner-only discovery reads
use the same final-component protection: descriptor <=64 KiB, workspace
identity <=4 KiB, regular files, no silent growth beyond the cap. Identity
format/UUID are parsed strictly. Legacy identity file modes remain readable
inside the private metadata directory. Three client checks pass. This is not
an openat defense against a malicious same-owner parent swap.

For managed `workspace`, `service`, `jobs` and `sim submit` with `--json`,
operation errors now end stderr with a compact JSON envelope containing
`protocol` and the full typed `error`. Exit code is 2; stdout has no fabricated
success. Preserve code/retryable/field_path/current_revision, including max-u64
as a decimal string. Untyped local errors map conservatively to Internal,
except typed I/O NotFound/PermissionDenied; unknown text is not guessed to be
RevisionConflict. Messages are UTF8-truncated to 8 KiB with a visible marker.
Startup deadline failures carry ServiceStartFailed. Clap argument/parse errors
still use Clap diagnostics; progress may precede the final JSON stderr line.
Human mode and direct legacy command diagnostics retain their prior behavior.
Two CLI checks pass for opt-in routing, typed wrapper/context preservation,
wide revisions, bounded Unicode and fallback codes.

Expanded local smoke evidence under `/private/tmp/kiln-smoke-20261106-f`
passes all eight groups: racing autostarts return one epoch, detached completion,
deduplication, structured stale-revision errors, exhaustive/independent paging,
chart/progress semantics, original-choice setup/final seeks matching the saved
hash, actual managed MCP observation followed by adapter termination, and
pause/restart/frozen-input resume/cancel/export relocation. It records executable
SHA-256 `c3f53dde433026455c736107a8d44cf9208d42f194767aeb7fd3240d3f8aaee4`.
A full regression checkpoint before the final bounded identity-read/JSON-error
additions passed 217 tests, zero failures, three ignored entries as described
above; those last additions also pass focused tests/Clippy. Svelte check remains
zero errors/warnings and the fixture build remains 125 modules, 66.01 kB JS
(25.36 kB gzip), 9.60 kB CSS. These are build sizes, not native measurements.

### W06 release history measurement and page-boundary checks (2026-11-06)

The new Rust `history_profile` example and Python `history_profile.py` runner
measure separate synthetic engine/archive processes. One warmup plus five
interleaved measured processes per mode/size, optimized release, fixed seeds,
4 x 5,000-card synthetic decks, no providers or downloaded data. Raw samples
and scope are recorded in [[History Archive Measurements]] and
`docs/11 Research/benchmarks/2026-11-06-history-boundary.json`.

At 14,062 / 70,062 / 140,062 events, buffered median peak RSS is 5.30 / 8.84 /
11.64 MiB and archived median RSS is 8.78 / 9.08 / 9.28 MiB. Largest-case
median elapsed time is 1,458.4 ms buffered versus 1,679.4 ms archived, about
15% slower. All final hashes match. Retained archived engine rows peak at
4,099 for this fixture. These measurements show fixed spool cost and a growing
buffered vector; they do not establish whole-game memory or a managed
capture/observer/GUI budget. Normal managed capture remains buffered. Profile
actual capture, final metric extraction and storage costs before considering
a default switch; do not remove durability to improve throughput.

The common SQLite page selector now checks cancellation before querying and
after the last row, including empty pages. Two unit checks verify UTF8 pages
shortened by byte budget continue with no missing/duplicate keys; an exact
4 MiB row fits, lookahead is a tiny sentinel, an individual oversize next row
fails explicitly, malformed blob/UTF8/key rows fail ArtifactCorrupt, and an
already-cancelled empty query returns OperationCancelled. The selector does not
skip a bad row or silently cap its contents. These checks pass with workspace
Clippy/all-targets and format checks.

### W05/W06 observer overflow and final local checks (2026-11-06)

Six new unit checks cover both producer and transport observer stages:

- Transport sink byte/message limits reject excess frames without blocking,
  roll back accounting on a full/disconnected channel, and never enqueue
  after close/expiry. Oversized UTF8 notifications expire only that sink.
- An unread job observer expires while a drained observer receives all three
  registry submissions in ascending independent sequence. Wrong-connection
  unsubscribe fails; own unsubscribe clears its attachment.
- Job subscription cursors reject old epochs, wrong viewer scope and >4 KiB
  values before parsing; a second subscription on one connection fails with
  ResourceLimit. A matching cursor yields a fresh snapshot as contracted.
- Runtime provisional logs preserve registration offsets and exact future row
  bytes, isolate unrelated games, and emit one Abandoned end only when the
  last attempt handle drops.
- A slow live reader overflows the 512-message stage while another reader
  receives each row. Expiry requires resnapshot; no historical backlog is
  fabricated. Producer offsets continue without subscribers and selected
  flushing clears when the last reader leaves.
- The live stage enforces its 2 MiB byte budget and 32-observer registration
  limit, frees dropped slots, rejects duplicate active captures, and explicitly
  expires viewers on owner closure.

All six checks pass. The production change adds a closed/expired fast rejection
in the transport sink and the 4 KiB subscription-cursor admission cap. These
are bounded queue/semantic checks, not measured socket-observer latency,
attached-GUI throughput, or remote hidden-information certification.

The preceding full source regression checkpoint passed **222 tests**, zero
failures, three preexisting ignored entries. No golden fixtures were blessed.
The final full rerun, including the observer additions, strengthened non-capped
report fixture and losing-launcher correction, passed **228 tests**, zero
failures, three ignored entries. Durable per-suite counts are in
`docs/11 Research/benchmarks/2026-11-06-workspace-tests.json`. Workspace Clippy/all-targets, format/diff checks, generated protocol
checks, Svelte check and fixture production build also pass at their recorded
checkpoints. All verification uses local passive/synthetic inputs or canned
localhost provider mocks, with no real provider calls.

### W05 racing-launcher correction and W00b dependency retry (2026-11-06)

A repeated full smoke check exposed a second startup race: after two starts
connected to the winning service, a losing hidden child could still wait for
ownership. If the winner was stopped during that wait, the child could start
an unintended third service epoch. This was an actual intermittent defect,
not a harness-only failure. The temporary extra owner was explicitly stopped.

`service start` now compares its exact spawned child PID with the authenticated
winning descriptor's PID. If another child won, it stops and reaps only its own
losing child before returning the winner. It never terminates the winning
service or an arbitrary PID from discovery. The short lock-overlap retry still
handles intentional stop/restart. The smoke harness now requires exactly two
ready epochs (initial start and explicit restart) and successful exclusive
export after the final stop. Run `h` passed all eight groups with this check;
the second fresh repeat (`i`) also passed all eight groups, with exactly two
ready epochs. Both successful summaries are preserved in
`docs/11 Research/benchmarks/2026-11-06-workbench-smoke.json`, pinning binary
SHA-256 `e9be8a0392044465c816ea52fcbe41cdbdff49d3048a29bd80d2ad98c0a96708`.
No service discovery descriptors remain in any verification workspace.

The managed/legacy report fixture now lets pod/A-B games finish rather than
cap, asserts an actual winner, and asserts four included A/B pairs. Goldfish
still covers all-capped behavior and opening-hands covers hand-only reports.
Complete report equality passes with card/decision/mana/interaction metrics.
This strengthens the earlier four-mode check without weakening original,
publication or statistical assertions.

A fresh native dependency attempt, both sandboxed and with network approval,
still fails DNS for `index.crates.io` while fetching Tauri. No native benchmark
was compiled/run, toolkit measurement gate W00b remains open, and production
W07 desktop work is not marked complete from frontend or backend evidence.

### W00 — Architecture (W00a) and desktop measurement (W00b) gates (M14 14.0)

Inputs: research, screen layouts, ADR-0016. Record architecture acceptance/scope update and baseline toolkit decision. When implementation is authorized, prototype only the log/table/chart/board fixture needed to compare toolkit candidates. Record hardware, OS/webview, build profile, dependency versions, warm/cold state, sample sizes and measurements. Do not claim success from a screenshot or development-mode timing. Exit: one chosen toolkit and explicit supported-platform list, or a documented failed requirement. No other task chooses its own framework.

W00a is complete. W00b remains a prerequisite for W07, not for backend-only W01–W06; those contracts do not depend on a measured webview choice.

### W01 — Typed protocol (depends W00a)

Read runtime contract and current strict `kiln-protocol` types. Define the envelopes, errors, capabilities, job DTOs, typed queries and wide-integer transport convention. Export schemas/TypeScript and protocol fixtures. Preserve all existing v1 schema snapshots unless a deliberate version change is recorded. Exit evidence: max-u64 round trip without JS loss; unknown request key rejected; unknown optional response tolerated; major mismatch rejected. No engine process is needed yet.

### W02 — Workspace and durable job registry (depends W01)

Implement workspace identity/locking and registry transactions. Start with a deterministic fake executor; no engine or UI. Implement exact job transition table, mutation deduplication and input snapshots. Exit evidence: duplicate concurrent submissions produce one ID; crash after committed submit returns original response on retry; state transitions reject invalid revisions; different workspaces cannot accidentally share jobs. No GUI-owned state maps.

### W03 — Original traces and durable game bundles (depends W01)

Read logs contract plus `Recorder`, `Experiment::play`, `store::write_replays`, `inspect`. Capture all original choices and annotations during managed execution; commit bundles using the publication sequence. Reuse legacy `GameRecord` and validate via `Replay::walk`. Add metadata for engine/setup failures instead of silently treating them as ordinary caps. Exit evidence: recorded external/API fixture replays with a policy that would fail if invoked; crash at each publication boundary reconciles once; mismatched pool/build blocks replay. Real model calls are unnecessary.

### W04 — Managed executor and scheduler (depends W02, W03)

Extract orchestration from MCP and route `Experiment` through resource leases. Keep direct CLI behavior available. Add cooperative pause/cancel and original-result commit. Exit evidence: sum of active worker slots respects the global limit; paused games drain; cancelled partial attempts do not count; restart schedules only uncommitted keys; final reports match legacy fixtures for equivalent deterministic inputs. Do not introduce per-run hidden all-core pools. API support remains gated until blocking-call/cost/recovery behavior is implemented.

### W05 — Service/client transports and CLI/MCP bridge (depends W04)

Implement independent service lifetime, authenticated local endpoints, bounded framing, hello and epoch/cursor handling. Add the proposed managed CLI paths and MCP switch; setup prints exact absolute workspace commands. Exit evidence: two terminals + GUI-style observer share one job; kill the MCP adapter and jobs continue; racing autostarts yield one service; wrong workspace/major fails; no log text on stdio protocol. This is the first backend vertical slice. UI and external agents use the same semantics.

### W06 — Indexed logs, queries and projected views (depends W03, W05)

Implement per-game event segments, indexes, server paging, filtered DTOs and replay-boundary seeks. Address event-vector/history consumers before passing the long-game memory gate; do not drain events ad hoc. Use a simulated slow subscriber and two independent viewers. Exit evidence: one viewer does not advance the other's cursor; buffer overflow resnapshots without slowing the run; hidden data cannot be found via search/count/export; game-list memory stays bounded as corpus size grows. Missing legacy traces produce an honest unavailable state.

### W07 — Desktop shell and direct experiment workflow (depends W05, W00b)

Build the screen contract using synthetic service fixtures first, then the typed client. Implement workspace readiness, deck import/coverage, spec validation, submit, run list and status. Include empty/loading/error/disconnect states before calling a screen complete. Exit evidence: keyboard-only import→validation→run; YAML semantic round trip; double-click run creates one job; changed files do not alter submitted snapshots; closing GUI does not stop run. No placeholder in-app chat for external agents.

### W08 — Reports, charts and log/replay UI (depends W06, W07)

Implement the exact chart mapping and denominators from logs/reports spec. Add original-choice replay, boundary labels, log filters, card inspector and scoped export. Exit evidence: charts/tables/export match source counts; n=0 and all-capped datasets display no false estimate; A/B exclusions are correct; clicking a chart filters the intended games; stale responses do not overwrite new filters; replay never calls a model. Bootstrap work cannot run at progress-notification frequency.

### W09 — Judge, policy and developer surfaces (depends W06, W07)

Expose existing judge/scenario/playbook/coverage functions as domain commands. Implement single-owner judge sessions and branch identity, validation errors, artifact references and the US-8 observation import/comparison workflow. Multi-controller match ownership remains W10. Exit evidence: scenario branch leaves original replay immutable; limited explanation depth is accurately labelled; coverage readiness reflects actual engine support; policy edits create new versions; imported observations retain source/denominator and no interval is invented without counts. US-7 offers library/binding documentation and portable exports, not a requirement to finish M12 bindings within M14.

### W10 — Multiple controllers and local play (depends W06, W08)

Read play-session contract and actual `DecisionKind` variants. Implement actor/journal/assignment semantics before human widgets. Then deliver generic legal option list and specialized controls. Exit evidence: all current decision variants usable; simultaneous stale commands apply once; handoff revokes old controller; crash recovers prepared choice without reasking model; goldfish/human-vs-AI and hot-seat concealment work. Full observer and hidden-information tests precede any remote exposure.

### W11 — Friend matches (depends W10 and resolved Q55)

Implement seat-scoped transport and lobby per play spec, using the chosen network/authentication deployment. Do not expose workspace job/admin operations. Exit evidence: reconnect survives lost replies, wrong-seat commands fail, public spectators cannot receive private identifiers/choices/replays, host abort is not a game win, invitation expiry/revocation works. Internet friends additionally require actual cross-network connection evidence; a localhost demo does not complete this task.

### W12 — Optional embedded agent/API integration and packaging

Depends W05/W10 as appropriate; not needed for external subscription users to run Rust simulations. Recheck official provider authentication/distribution docs. Implement supported official adapters separately; keep billing evidence source/time, approvals, context limits and provider errors visible. Never scrape tokens or use terminal text as a reliable structured accounting feed. API budgets and uncertain-request recovery must work before enabling paid pilots. Provider validation uses mocks by default; any live usage must be explicitly authorized and bounded.

Package portable binaries and separate card-data setup. Exit evidence: launch from a directory outside the repository; no repo-root assumptions; working engine/data discovery; signed/update workflow defined for distribution; platform accessibility/performance gate recorded. Desktop updater must not replace the engine used by an active job; defer update until drain or retain its pinned executable safely.

## Release slices and traceability

| Release | Required tasks | User outcomes |
|---|---|---|
| Backend preview | W00–W05 | Managed jobs shared across terminal clients; durable original evidence |
| Simulation workbench | W06–W09 | US-1 pod, US-2 goldfish, US-3 A/B, US-4 hands, US-5 judge, US-8 measured validity; detailed logs/graphs |
| Local play | W10 | Human goldfish, AI matches, visual external-agent spot checks (US-6) |
| Friends | W11 | Private network matches and reconnect |
| Optional embedding/distribution | W12 | Additional agent UX and installed packages |

US-6 external live MCP remains usable while its visual controller evolves. US-7 library consumers remain supported by existing contracts/docs; M12 owns Python/WASM delivery. M13 owns pilot quality and win-line work; a functional GUI must still report its limitations. Broader formats require their own M12 capabilities/scenarios; a format dropdown is not implementation.

## Mandatory implementation handoff format

For each future task, an implementation agent should record: task ID; prerequisites verified; source symbols read; changed paths; which contract clauses it implements; evidence from the task's acceptance cases; known limitations; and the next unblocked task. Update checklist status only for observed completion. Avoid broad unrelated refactors. A newly found conflict becomes a documented issue/decision before changing wire semantics, statistics or game rules.

Suggested bounded task prompt:

> Implement W01 only after checking W00's recorded decision. Read the runtime contract and existing strict protocol types. Preserve legacy v1 encodings. Add workspace DTOs and schema/type export with wide-integer handling. Demonstrate the W01 acceptance cases and report any contract conflict. Do not add a GUI, invoke providers or implement later tasks.

## Future validation matrix

This is a test plan for later implementation, not tests added/run during documentation work.

| ID | Case | Expected evidence |
|---|---|---|
| A01 | GUI/CLI/MCP equivalent request | Same frozen inputs, counts and result hashes |
| A02 | Duplicate submit, lost reply | One job; same response on key retry |
| A03 | Crash before/after artifact publication | No missing committed evidence and no double-count |
| A04 | Legacy strict schemas | Existing fixtures still parse unchanged |
| A05 | Max integer seed/decision ID | Exact value reaches Rust and returns to UI |
| A06 | Slow/disconnected observer | Bounded memory, no execution backpressure, explicit resnapshot |
| A07 | Subscription silent/limited agent | Wait state; no API call or guessed quota |
| A08 | Hidden-card search/export/options | No private names, IDs, hit counts or seeds in unauthorized payloads |
| A09 | Offline historical API replay | Original choices/hashes, zero provider calls |
| A10 | Statistical edge cases | n=0/all caps/draws/missing pairs/NotPlayed correctly displayed |
| A11 | Stale seat/assignment/revision | One mutation; clear refresh/handoff result |
| A12 | Keyboard, zoom, reduced motion | Complete core tasks without dragging, art or pointer hover |
| A13 | Large logs/search under load | Record p95 latency, RSS, disk/game, throughput versus baseline |
| A14 | Fresh installed machine | Works outside checkout; data fetched/configured separately |

For A13, use fixed seeds/decks/policies, same release build, worker count and log mode. Compare attached and unattached GUI over at least five measured runs after warmup; report median and range, not only the fastest run. Report per-game memory separately from corpus-index memory. Performance thresholds from the overview remain provisional until measured; failure means optimize or explicitly revise the budget with evidence.

## Explicit decision gates

- **Q53 / W00:** toolkit and architecture acceptance; baseline recommendation is Tauri/Svelte. No repeated framework debates in later tasks.
- **Q54 / W03–W06:** measured logging/storage budgets; detailed events remain the functional default until evidence supports an explicit reviewed change.
- **Q55 / W11:** relay/TLS/pairing deployment. Local friend-session semantics are specified; internet hosting needs this separate decision.
- **Q56 / W03–W06:** event sink/history retention and original-choice capture must meet determinism/memory requirements. This is required refactoring, not permission to discard logs.
- **Q57 / W10:** restricted execution environment for fair external-agent seat pilots. Until isolation exists, label unrestricted analysis and make no fairness claim.

All other initial defaults are in the contracts. New code should not choose a different retry, billing, retention, privacy or statistical policy silently.
