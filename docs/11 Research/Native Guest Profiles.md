---
type: design
status: implemented-partial
updated: 2026-11-10
---

# Native Guest Profiles

## Implemented storage boundary

`kiln-friends` now has a `profiles` feature with `profiles.rs` and
`profiles/session.rs`. The native actor must own one `ProfileSession<S>` for the
entire guest connection. S is the OS credential adapter in production; deterministic
fixtures use a memory store. This is the storage controller for the upcoming
native guest actor/bridge/UI, not a claim that those screens are already shipped.
No local card database, simulation workspace or provider account is needed here.

The registry directory is selected by native app configuration, never a renderer
path. It must live on this machine's local filesystem. Files:

- `friend-profiles.sqlite` with WAL and synchronous FULL, confirmed by read-back;
- one nonsecret UUID `.lock` file per profile, held exclusively using std File;
- SQLite's WAL/shared-memory sidecars.

New directories/files request 0700/0600 on Unix. Existing arbitrary directories
are not chmodded. No raw token, private key, invitation, move payload or private
board is written here. At most 128 profiles are admitted. SQLite busy timeout is
50 ms. Registry body size is capped at 4 KiB when read. Schema version is checked;
unsupported/damaged records fail closed rather than being reset.

Each checksummed JSON row has a logical profile UUID, revision, session UUID,
public numeric address/root SHA-256, current/staged/retired **credential IDs**, and
Active/Forgetting state. Independent SQL id/revision columns must match the JSON.
Updates compare the exact old revision and increment it, with an i64 bound.
Checksums detect accidental corruption; they do not authenticate a hostile local
user. OS profile leases coordinate cooperating app processes, not hostile code.

Research: [SQLite WAL](https://www.sqlite.org/wal.html),
[synchronous semantics](https://www.sqlite.org/pragma.html#pragma_synchronous), and
[Rust File::try_lock](https://doc.rust-lang.org/std/fs/struct.File.html#method.try_lock).
WAL permits concurrent readers but still has one writer. FULL synchronizes each
commit, and WAL requires a local shared filesystem, not a network share. Rust's
current Unix implementation uses nonblocking exclusive flock; handle closure
releases its lock. Use independent handles, never re-lock a cloned locked File.
These platform/SQLite contracts do not substitute for actual process-kill,
filesystem/power-failure or cross-platform acceptance.

## Publication protocol

The native sequence is:

1. Create/open the registry and acquire the profile OS lease. A busy lease reports
   another window/process; do not kick it or replace its reconnect credentials.
2. Commit a staged credential ID before any OS store write. Keep the current ID.
3. Write a new immutable OS record and read it back exactly. Never upsert. A
   cancelled awaiting future leaves the staged ID discoverable.
4. Promote only a SavedPeer proof whose id, session and parent lineage match the
   staged/current references. Initial address/root must match the reviewed draft.
   Replacement roots/addresses require explicit full-pin approval in the vault.
5. Commit current=new and retired=old; only then permit Join or a pending move.
6. Delete the retired OS record, then clear the retired pointer. Failed deletion
   keeps its ID for retry. A crash after deletion is handled by idempotent missing
   deletion; no replacement key is generated. New staging waits for this cleanup.

`Registry::published` returns nonserializable PublishedPeer, borrowing the registry,
lease and SavedPeer. Rust borrowing prevents changing local publication while a
network call uses it. It refuses staged/Forgetting states and wrong current/scope.
The future desktop actor must use Client::join_published, reconnect_published and
mutate_published. The last method takes no renderer input: it sends only the exact
pending request already stored and published. Lower-level native APIs remain for
fixtures/trusted callers; do not expose them through the guest bridge.

Every blocking OS task retains an Arc of the profile lease. Cancelling its awaiting
network future does not release the lease while Keychain may still be writing.
The blocking closure touches only the vault, never the registry or network. Its
late completion therefore cannot publish credentials or apply a move. A later
actor recovers the staged account and checks lineage before proceeding.

`ProfileSession` implements this ordering, OS work through spawn_blocking, initial
prepare/recovery, retired cleanup, staged-change discard, replacement approval,
move preparation/acknowledgement/rejection and Forget. Never reimplement that
ordering in Svelte or scatter it across independent Tauri commands.

## Pending actions and recovery

Vault records now have optional parent credential ID and pending FriendMutationParams.
Older v1 records lacking these fields still decode as None. The parent cannot be
the record itself. Pending actions validate session, expected revision and bounded
key, and contain only Choose or own Concede. Saving a second action while one is
pending returns PendingMove. Changed root approval copies the exact pending key
and request together with the original reconnect credential.

A correlated native mutation response clears pending only by creating another
immutable child record. Receipt session and expected+1 revision must match. A
retryable, transport, cancellation, permission, internal or idempotency-conflict
error does not prove whether the request was accepted and never clears it.
Definite nonretryable validation/revision/stale-decision/controller/transition
rejections may clear it. Never accept receipt or rejection proof from renderer
input: it must come from the original correlated TLS exchange.

If a staged record exists after restart, recover/promote it. If it is missing,
report recovery required. An explicit user action may discard an **unpublished**
staged change when a current record exists: delete the staged OS item first, then
clear its pointer and reload current. This cannot clear a published pending move.
Initial preparation with no current record must be recovered/retried with the same
staged ID, or explicitly forgotten. Existing staged credentials are recovered
without replacing them with a newly pasted invitation.

Forget first commits Forgetting, blocking reconnect/new work even if erasure fails.
Then delete only the known current/staged/retired accounts; missing deletes succeed.
Remove the registry row only after all deletes succeed. The native networking actor
must close its socket before starting Forget. Local Forget does not revoke host
membership or concede a game; warn the user that losing reconnect credentials may
require a new host invitation/reassignment.

## SQLite WAL fix discovered during research

The existing project bundle used SQLite 3.46.0. SQLite's current
[WAL-reset bug notes](https://www.sqlite.org/wal.html#walreset) identify a rare
checkpoint/reset corruption race through 3.51.2, fixed in 3.51.3+ mainline.
The workspace now uses Rusqlite 0.41.1/libsqlite3-sys 0.39.1, bundled SQLite 3.54.1.
No corruption of a user database has been observed or claimed. Existing user
services are not stopped or restarted by verification.

The dependency migration enables cache and checked fallible unsigned conversions,
preserving existing exact integer behavior. Temp-schema pragma and backup calls
use the new names/progress API; fallible progress-handler installation/removal
now propagates errors rather than ignoring them. A runtime regression queries
sqlite_version() and checks the actual linked library includes the mainline fix.
Native profile opening additionally confirms WAL/FULL took effect. Re-run full
Rust, GUI/bridge, independent service/MCP and package checks against the updated
engine before naming a new distributable checkpoint.

## Next native actor and GUI implementation

1. Native app owns one bounded guest actor (8 queued requests) with a monotonic
   connection generation. Give it ProfileSession and Client; no owner Request or
   Game is accepted. Keep profiles directory native-only. A guest may connect from
   the welcome screen without selecting a workspace/card DB.
2. Separate network I/O from blocking Keychain. One current-thread Tokio reactor
   owns the actor; a native 30-second heartbeat task shares a mutex around Client.
   Each data exchange is bounded to 10 seconds, so foreground data cannot occupy
   the client for a full lease. Background health must run when Svelte is hidden.
3. On superseding start/workspace/window generation, cancel queued/unstarted calls,
   close old sockets, clear private snapshots and reject late results. Cancelling
   an in-flight exchange leaves its original published request pending. Keep OS
   lease guards alive until any blocking store worker finishes. Do not wait for a
   Keychain prompt on the renderer or hold its state mutex while joining a thread.
4. New Join: native draft reference first, prepare_initial, published proof,
   verified WSS connect, then join_published. Recovery uses the same profile and
   original credentials. Bounded explicit Join retry is allowed for a lost initial
   acknowledgement; a revoked membership must not be recreated automatically.
5. Expose only typed guest methods: connect/resume/status/leave, Ready, View,
   Options, Logs, Choose, own Concede, recover original pending move, explicit
   pin replacement, unsent-stage recovery and Forget. Session id derives natively;
   no arbitrary owner call, seat, API pilot or credential-store path is accepted.
6. Choose/Concede builds one native stable key, prepare_move, mutate_published,
   then acknowledge_move. On a definite nonretryable server rejection use
   reject_move. Other failures retain pending; Recover sends the original record.
7. Renderer receives profile UUID/generation, safe lobby/viewer, scoped friend
   board/options/log DTOs, pending boolean and sanitized errors. No token or vault
   bytes return to it. Clear pasted invitation input after native submission;
   never persist it or put it in URLs, trace snapshots or browser history.
8. Join UI requires public connection JSON and explicit full fingerprint approval.
   Then show connected human/spectator role, lobby readiness, host-controlled start,
   own legal options with original indices, filtered event logs, connection state,
   original-action recovery, own-seat concession confirmation and disconnect.
   Conceal all private data on disconnect, stale generation or navigation away.
9. Add native actor/Tauri/real-service DOM coverage. A deliberate development-only
   in-memory store fixture may exercise transport and UI, but production builds
   use OsCredentialStore exclusively and must report its Unavailable/Locked/Denied
   status. Never make the fixture a file fallback or enable it in packaged builds.
10. Real login-session Keychain, two-process/window lifecycle, abrupt process kill,
    full native visuals/VoiceOver/zoom/performance, privacy/load and two-machine LAN
    acceptance remain open. Internet relay remains deferred by user instruction.

## Current evidence scope

The 29 all-feature deterministic groups include 17 vault/status and 12 profile/
ordered-session groups. One macOS status group is feature-only; 28 overlap the
workspace run. They verify lease exclusion between independent handles, staged
restart recovery, CAS/checksum/schema failure, retirement after publication,
partial Forget retry, pending-action preservation, and cancellation while an OS
worker holds a lease. An actual loopback TLS test additionally drives published
Join, a published pending move, deliberately uncheckpointed acknowledgement,
reconnect/same-key recovery, and a durable acknowledgement that prevents another
unsaved move. It checks exactly one native choice.

These are not real Keychain, process-kill/power-failure, native actor/background
heartbeat, guest GUI or cross-device acceptance. The first generic Unavailable result masked an adapter errSecParam (-50); this
was diagnosed rather than treated as proof of an environment failure. The adapter
now binds one default file Keychain handle, uses its valid exclusive add API,
reads that same Keychain, and preserves scoped-delete errors. Invalid requests
report NativeRequestRejected. The corrected no-prompt probe returns Locked
(-25308); a fresh missing-account delete returns the expected -25300. Real
interactive CRUD acceptance remains open without a file fallback. Correction
and sanitized evidence: `2026-11-10-friend-profiles-keychain.json`.
Final regression and rebuilt package results are saved separately under benchmarks.


Final checkpoint: **382 full workspace tests**, zero failed, three existing ignored;
29 feature-enabled vault/profile groups (28 overlap); all eight actual TLS groups;
88 Svelte/native-bridge workflows, zero errors/warnings; ten independent service/MCP
lifecycle groups; root/all-feature Clippy, schema/format/Svelte checks; relocated
package signature/resources/IPC. The final GUI workflow additionally checks the
host status is None after owner lobby open/start/end, proving lobby commands do
not implicitly open a port. Local owner listener capabilities are advertised.

The copied pre-upgrade QA check preserved two jobs, 24 evidence rows and original
artifacts, with every source file hash unchanged. The distributable checkpoint is
`work/packages/Kiln-native-profiles.app`, including fixed bundled SQLite. It remains
the owner/simulation/local Play/LAN-host GUI, not a guest UI release. Native guest
actor, background health, typed bridge and Join/play screens remain next.
Evidence: `2026-11-10-friend-profiles-*.json` under benchmarks. The Keychain artifact
records the corrected request and current Locked no-prompt gate separately from
successful deterministic tests; interactive authenticated CRUD is not passed.
