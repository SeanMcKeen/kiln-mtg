---
type: research
status: implemented-partial
updated: 2026-11-09
---

# Secure LAN Transport

## Implemented boundary

`kiln-friends` is the native client and TLS configuration crate. The workspace
service owns one explicit numeric-IP TLS/WebSocket listener per hosted session,
up to four listeners. It never exposes the Unix workspace owner protocol on TCP.
The Svelte Play screen now exposes a host panel: reserve remote human seats,
local readiness, explicit Start, concrete bind address, listener status/stop,
full fingerprint/public connection JSON, and explicitly revealed invitations.
Guest connection/play screens and durable native credential storage remain next.
No real provider is used by this transport; subscription agents stay on the
existing owner MCP/terminal path. Hosted remote seats are human or saved Rust
pilots, and external-agent assignments are rejected by lobby configuration.

## Research decisions and exact implementation

Use [Rustls explicit root stores](https://docs.rs/rustls/latest/rustls/struct.RootCertStore.html),
[Tokio Rustls](https://docs.rs/tokio-rustls/latest/tokio_rustls/), and
[Tokio Tungstenite](https://docs.rs/tokio-tungstenite/latest/tokio_tungstenite/).
Resolved Cargo.lock versions are rustls 0.23.46, tokio-rustls 0.26.6,
tokio-tungstenite 0.30.0, rcgen 0.14.10. Ring supplies the crypto provider;
TLS 1.3 is the only enabled version and early data is disabled. Normal chain,
expiry, signature and IP SAN verification remain enabled. The client trusts
only the explicitly approved private root, never platform roots, an auto-fetched
certificate, a custom permissive verifier, or an HTTP downgrade.

Host certificates use [rcgen CertificateParams](https://docs.rs/rcgen/latest/rcgen/struct.CertificateParams.html).
A generated private root signs an IP-specific server leaf. The current identity
is deliberately ephemeral: every fresh listener gets a new root and fingerprint;
no private key is written to a workspace or general file. The public connection
JSON says `ephemeral_identity: true`. Root lifetime is five 365-day years and
leaf lifetime 30 days, backdated five minutes for modest clock differences.
That does not make a stopped listener's root reusable. Future persisted-key work
must validate CA constraints and the private/public key match: rcgen's
[Issuer::from_ca_cert_der](https://docs.rs/rcgen/0.14.10/rcgen/struct.Issuer.html)
explicitly does not validate CA status by itself.

Fingerprint is lower-case SHA-256 of the complete root DER. Comparing that hash
with DER from the same untrusted JSON only establishes internal consistency.
The user must compare the **full** fingerprint through a trusted conversation.
Changing address/root requires explicit approval again; there is no automatic
trust-on-first-use or root replacement. No machine trust settings are changed.

[RFC 6455](https://www.rfc-editor.org/rfc/rfc6455.html) defines the upgrade and
framing protocol. Only `/kiln-friends`, no query string, ALPN `http/1.1`, and
subprotocol `kiln-friends.v1` are accepted. Any Origin header is rejected: the
current endpoint is for native Rust clients. Browsers cannot use the owner
bridge as an arbitrary remote proxy. Masked client frames are required. The
resolved Tungstenite handshake parser additionally caps pre-upgrade reads at
65,536 bytes and 512 packets (inspected local 0.30.0 source).

## Bounds, scheduling and failure behavior

| Resource | Bound |
|---|---|
| Rooms | 4 per workspace service |
| Sockets / unauthenticated handshakes | 32 / 8 per room |
| TLS / WebSocket handshake | 5 seconds each |
| Hello plus credential join | 10 seconds after upgrade |
| Incoming JSON/frame | 64 KiB |
| Outgoing JSON/frame | 4 MiB; excess becomes a small ResourceLimit response |
| Read / write buffers | 8 / 16 KiB, bounded outbound backlog |
| Incoming messages including Ping/Pong | 32 per one-second window |
| Pending calls per connection | 1 data and 1 heartbeat |
| Native queue / independent control queue | 32 / 64 |
| Guest health | successful heartbeat every 30 seconds, lease 90 seconds |
| Network writes / client reply wait | 5 / 10 seconds |
| Start receipts | 1,024 per service process |

One Tokio current-thread reactor per room handles sockets. Typed guest calls
reach the existing single native game actor and use non-queuing FIFO worker
admission. Independent read-only SQLite health never loads a Game. Async Tokio
oneshot replies wake network tasks when ready; there is no per-socket busy poll.
The server can answer heartbeat while a data response waits on the actor.
The low-level native client serializes exchanges with a 10-second bound; the
future desktop connection manager must own a 30-second background health task,
independent of renderer visibility, and retain original uncertain mutation keys.

Every socket starts at string-encoded sequence 1 with Hello; each request then
increments exactly once. Request IDs and sequences correlate replies. Credentials
are bearer capabilities on the verified TLS channel, kept in native connection
state, and never occur in URLs. Only Join/Reconnect, lobby/view/options/logs,
ready, choose/concede and heartbeat exist on the strict guest enum. A request
cannot change the listener's session ID. Wrong-room join/reconnect is rejected
before consuming an invitation or loading another session. No wire value can
create a server principal or owner Request.

Owner calls are `sessions.lobby.host/view`, `sessions.host.start/stop/status`,
and `sessions.invite`; see generated schemas. Start retries with the same body
and key return the original public info. Receipts are process-local snapshots;
query Status for current truth. Stop requires the observed hosting UUID so a
stale screen cannot stop a replacement listener. Stop/drain aborts sockets and
cancels queued guest operations before execution. An already prepared native
choice is never rolled back; recover its original key after reconnect. Ending a
listener never concedes, replaces a human, ends a game, or invents a winner.
Active listeners and live members prevent owner service idle shutdown.

Secrets have redacted Debug implementations and credential buffers zeroize on
drop where owned by the secret wrapper. This is not a forensic erasure promise
for all JSON/network/renderer temporary allocations. Host invitations are revealed
only on explicit click, never persisted in browser storage, and dismissed on
navigation. Host mutation receipts contain only nonsecret parameters and retain
exact keys across uncertain acknowledgements. A lost invitation reply requires a
new invitation; the service stores token hashes and cannot reproduce its secret.

## Native immutable credential vault — 2026-11-09 follow-up

Implemented in `kiln-friends/src/vault{.rs,/macos.rs,/peer.rs}`. The `credentials`
feature compiles a macOS login Keychain adapter through security-framework 3.7.0.
This is the native storage component, not yet the desktop guest connection manager.
It does not write a plaintext credential file, unlock Keychain, change trust, or
fall back to a different store when unavailable. Other platforms/features return
an explicit Unavailable result until their native adapters are implemented.

Research: [security-framework password API](https://docs.rs/security-framework/latest/security_framework/passwords/index.html),
[ItemAddOptions](https://docs.rs/security-framework/latest/security_framework/item/struct.ItemAddOptions.html),
and [Apple Security result codes](https://developer.apple.com/documentation/security/security-framework-result-codes).
The initial ItemAddOptions/SecItemAdd request was exclusive but returned errSecParam
on the available default file Keychain. The corrected adapter binds one default
Keychain handle per store instance and uses the documented exclusive
[SecKeychain::add_generic_password](https://docs.rs/security-framework/latest/security_framework/os/macos/keychain/struct.SecKeychain.html#method.add_generic_password)
API without upsert. Xcode's `Security.framework/Headers/SecBase.h` supplies numeric interaction,
cancellation and unavailable codes absent from the Rust sys crate. Authentication
and cancellation map to Denied, interaction-required/not-allowed to Locked, all
other failures to Unavailable. Invalid-parameter errors now map to NativeRequestRejected rather than being hidden
as Unavailable. OS error descriptions and payloads are not returned.

The adapter uses a fixed Kiln service namespace and canonical non-nil random UUID
account keys, exclusive add into one bound default local file Keychain, reads on that same
Keychain, and scoped search-delete that preserves its OS error result. It does
not use SecKeychainItem::delete, whose wrapper discards deletion status. It does not claim Secure Enclave storage,
Data Protection Keychain entitlements, a ThisDeviceOnly attribute, app signing/ACL
acceptance, or behavior on another platform. Those must be tested separately.
Calls can block on OS access; execute them on a dedicated blocking worker.

`Vault::create_verified` caps records to 1–128 KiB, atomically refuses duplicates,
and issues a nonserializable/nonclonable VerifiedRecord only after matching exact
read-back. Record buffers use zeroizing ownership; Debug hides all payloads.
Failed read-back leaves the original item intact for recovery. A caller must save
the **nonsecret CredentialId before attempting creation**. On uncertainty, recover
that ID; do not generate/overwrite a new reconnect secret. Forget affects only
that account and does not revoke host membership. The generic CredentialStore
trait is native-only and must preserve atomic create semantics.

`prepare_peer` additionally requires the exact approved full root fingerprint,
valid bounded root DER and concrete numeric address/port, and canonical invitation.
It generates a reconnect selector plus 32 OS-random verifier bytes before saving
both original credentials and approved pairing in one strict versioned record.
Only read-back produces SavedPeer. Recovery validates format, unknown top-level record fields,
pairing and both credential encodings. The nested public hosting DTO retains
its response-compatible field handling; unknown metadata grants no authority. `Client::join_saved/reconnect_saved` check
that the connected Hello has the saved root and session before sending credentials.
No renderer DTO exposes SavedPeer or its tokens. Lower-level borrowed-token APIs
remain for existing native fixtures/callers under the documented save-before-Join
contract; the future desktop bridge must expose only the saved-record path.

Records are immutable. Explicit approval of a replacement listener/root creates
a **new** CredentialId and copies the original reconnect/join credentials only if
the session matches. Keep the old reference until the new reference is durably
saved. Root/address changes are never auto-approved. Original invitation material
currently remains in the OS record until explicit Forget, even after Join; it is
not rewritten in place or copied into renderer storage. Future acknowledged-state
and uncertain-move checkpoints must use versioned records plus an atomic native
profile reference; do not introduce an upsert that can erase original credentials.

Thirteen feature-enabled deterministic groups cover identifier/namespace syntax,
size/read-back bounds, duplicate refusal, status redaction, storage errors,
recoverability, strict peer records, secure reconnect uniqueness and explicit
same-session root replacement. Six generic and six peer groups also participate
in the workspace build with the host feature. A new eighth **actual loopback TLS**
group uses a test vault, proves unavailable storage creates no membership, rejects
a different saved root before Join, and reconnects the original saved membership.
These fake-store/socket tests are not real Keychain acceptance.

The explicit `vault_probe` example disables prompts only in its own process,
uses canned bytes under one new random account, checks duplicate refusal/read-back,
and deletes only that fixture when creation succeeds. The first probe reported Unavailable at atomic create, but a later numeric diagnostic
found that classification masked **errSecParam (-50)** in the initial request.
That adapter bug is fixed. The corrected no-prompt probe reports **Locked**;
exclusive add returns errSecInteractionNotAllowed (-25308), and a scoped delete
of a fresh missing account returns errSecItemNotFound (-25300), as expected.
Actual authenticated write/read-back/duplicate/delete acceptance remains open.
Historical evidence is preserved in `2026-11-09-friend-vault-keychain.json`; current
correction/probe evidence is `2026-11-10-friend-profiles-keychain.json` in benchmarks. Re-run from the real login session:

```sh
cargo run --offline -p kiln-friends --features credentials --example vault_probe
```

This Keychain gate remains open. Do not bypass it with a file or treat native
credential delivery as complete because deterministic stores pass.

## Durable native references and pending moves — 2026-11-10

The `profiles` feature now implements Registry, PublishedPeer and ProfileSession.
It stages nonsecret account IDs before OS writes, validates parent/scope/read-back,
publishes before network send, and retires old credentials only after durable
publication. Pending requests remain in immutable OS records. File leases survive
cancellation of blocking OS operations; Forget has a durable tombstone. The actual
TLS fixture now proves published Join, original pending move recovery after a lost
acknowledgement, and a published acknowledgement with exactly one native choice.
Read [[Native Guest Profiles]] for exact APIs, failure matrix, next native actor/
GUI implementation and the discovered/fixed bundled SQLite WAL-reset bug. Native
background health, guest bridge/UI and actual Keychain/cross-device acceptance
remain open; this is not a shipped guest screen.

## Next implementable slice

1. Integrate the implemented vault/SavedPeer into the native desktop manager.
   Retain explicit Locked/Denied/Unavailable handling and the real Keychain
   acceptance gate; never use a plaintext-file fallback.
2. Persist approved root/pairing plus a newly generated reconnect secret **before**
   Join is sent. Namespace by peer root and session, retain original join invitation
   until join recovery completes, and verify read-back. No token in Svelte storage.
3. Add native connection manager with background heartbeat, reconnect state,
   bounded typed request queue and workspace/window generation fences. Preserve
   original input/key across lost replies; never mint a new move key on Retry.
4. Add Join screen with explicit full-root fingerprint approval, then remote
   ready/board/options/log pages using only FriendView/Options/Logs DTOs. Prevent
   guest actions from reaching workspace owner methods. Conceal on disconnect.
5. Persist host authority through the same OS store, validating CA/key agreement;
   issue fresh address SAN leaves. Remove ephemeral warning only after tested.
6. Test two real machines on LAN, abrupt disconnect/reconnect, certificates,
   revoked/handoff seats, native accessibility/zoom, privacy and bounded load.
   Internet discovery, NAT traversal and relay are deferred by user instruction.

## Evidence scope

The real loopback TLS suite covers approved join/private projection, pre-start
board denial, readiness/start, original choice retry, logs, reconnect, wrong root
and SAN, browser/owner/oversized-message rejection, wrong-room token preservation,
sequence replay, independent heartbeat, stale Stop, listener shutdown and pin
rotation with stable membership. These are socket tests using actual Rust runtime
sessions, not cross-device or GUI graphics acceptance. Full regression and DOM
results are recorded separately in the phase benchmark evidence.


The follow-up complete workspace run passes **365 tests, zero failed, three
existing ignored**. The 13 all-feature vault groups overlap 12 workspace tests
and add one macOS status mapping group; they are not 13 more independent tests.
Root/all-feature Clippy, formatting and generated schemas pass. Evidence is in
`2026-11-09-friend-vault-{workspace-tests,features,keychain}.json` under benchmarks.
The separately packaged host GUI checkpoint retains its 88 workflow / ten service
groups; the new vault is not yet connected to a desktop guest UI or silently
included as a claim of native storage acceptance.
