# Managed service smoke check

Run after building `kiln`, with an existing local card database and a Commander
deck supported by that database. Python 3 uses only its standard library.

```sh
cargo build --offline -p kiln-mtg
python3 -I tools/workbench-smoke/check.py \
  --kiln target/debug/kiln \
  --db data/cache/carddb-2026-10-20-b1903564.bin \
  --deck tests/fixtures/decks/kinnan-verified.txt \
  --output /private/tmp/kiln-smoke-NEW
```

The output directory must be new and its parent must exist. The script starts
an independent local service, uses passive policies, and makes no provider or
download requests. It needs permission to bind/connect local Unix sockets.
It copies the input deck before use and removes only that private copy during
the frozen-input resume check. It does not delete the output workspace.

Checks:

- Racing service starts share one owner; losing launch children are reaped;
  reconnect and duplicate acknowledgement. The normal start/restart scenario
  must produce exactly two service epochs, with no owner after final shutdown.
- Structured stale-revision CLI errors preserve the exact current revision.
- Detached job completion with detailed original event/decision logs.
- Exhaustive game/log paging and independent reader positions.
- Outcome chart counts, all-capped null win estimates, progress checkpoints.
- Original-choice board seeks at setup/final boundaries; final hash agrees
  with saved replay evidence and no new statistical observations appear.
- Real managed MCP stdio initialization/status call, then adapter termination
  while the independent service job continues to commit games.
- Pause/drain, service stop/restart, resume after deleting the source deck,
  and cancellation before all planned games commit.
- Exclusive portable input export, relocation, integrity verification, and
  managed-run identity projection.

Every command saves its arguments, exit code, stdout and stderr. Successful
runs also save `summary.json`, including the executable SHA-256. Failure leaves
the evidence intact and attempts to stop the service in `finally`. Inspect
`.kiln/service.log` if startup fails. After a timeout, check service status and
request cooperative shutdown before removing anything manually.

This is a small deterministic lifecycle check. It does not establish desktop
performance, memory limits, Windows support, remote privacy, API accounting,
or statistical quality of passive-policy simulations. The independent Rust
regression/equivalence suites cover additional crash and report cases.

## Synthetic archive measurements

Build `cargo build --offline --release -p kiln-runtime --example history_profile`,
then run `python3 -I tools/workbench-smoke/history_profile.py --binary
target/release/examples/history_profile --output /private/tmp/kiln-history-NEW`.
This separate harness uses no card database or providers. It measures individual
release child processes through Unix wait4, interleaves buffered/archived modes,
requires five measured samples after warmup, and checks final hash equality.
Read the scope and recorded results in
[History Archive Measurements](../../docs/11%20Research/History%20Archive%20Measurements.md)
before interpreting these as application performance.

## Actual Svelte / native-bridge workflow

Build the debug engine, frontend and release desktop host, then:

```sh
npm ci --prefix tools/workbench-smoke
node tools/workbench-smoke/dom.cjs /private/tmp/kiln-dom-NEW
```

This mounts compiled production Svelte components in JSDOM and exercises the
shared Rust desktop bridge and real independent service. It covers draft restore,
max-u64 seeds, deliberately dropped submission/play replies and persisted retry
receipts, 54-game server pagination and refresh cursor preservation, quiet automatic
refresh with delayed/error/stale replies, chart expansion preservation, original
replay/logs and cancellation after a late seek acknowledgement, deck reuse, owner
play with delayed private reply isolation, human/pilot handoff,
judge/card/policy/reference/data tooling and workspace generation isolation.
It saves HTML snapshots, a command trace, binary identities and a JSON summary.
It never claims pixels, accessibility or native latency. Native/browser graphical
verification is the separate `desktop.cjs` Playwright workflow; macOS bootstrap
registration currently prevents that tool-session launch.

The output must be new. The harness keeps evidence and requests cooperative
shutdown in its finalizer. It does not use provider accounts or network models.

## Experiment editor round trips

`node tools/workbench-smoke/experiment-document.cjs /private/tmp/kiln-editor-NEW`
checks the production document helper without a service or provider. It covers
exact u64 values, unchanged bytes, edited YAML comments, advanced field/default
preservation, per-deck pilots, source kinds/IDs, named variants and conversion
errors that retain the raw document. The full DOM workflow additionally checks
raw/form edits, document-backed draft restoration, validation races and late
submission acknowledgements against the actual Rust service.

## Recorded replay playback

The DOM workflow now exercises playback speed, holding a paused boundary,
pausing a pending seek, pause/resume with an older reply outstanding, visibility
pause and stopping at the last recorded choice. Global-turn navigation uses the
real indexed decision rows; absent turns and superseded query replies retain the
current board. These are read-only replay operations; the completed job count
is checked unchanged after the workflow. The renderer harness also exercises
playback/turn navigation, but its new screenshots need a login-session rerun.

## Exact recorded-step filtering

The service smoke now checks `jobs logs --step` against unfiltered original rows,
full filtered pagination, step+turn filtering and structured changed-filter
cursor errors. The DOM workflow checks Log step with category and Replay step
with global turn, plus stale-query invalidation when the selected step changes.
Rust synthetic fixtures cover detailed and compact recordings; optional-field
encoding checks preserve legacy unfiltered callers. No provider is called.


## Internal route history

`node tools/workbench-smoke/navigation.cjs /private/tmp/NEW_DIRECTORY` bundles the
actual TypeScript router and checks strict parsing, max-u64 keys, malformed saved
pagers, Back/Forward snapshots, scroll state and tab entry behavior in JSDOM.
It makes no graphics or provider calls. `dom.cjs` additionally traverses real
run/game/session/tool routes with the production Svelte components and Rust
service, checks second-page restoration, concealed session restoration, copy/open
links, delayed replies and bounded replay-worker contention recovery.


## Displayed chart exports

`node tools/workbench-smoke/chart-export.cjs /private/tmp/NEW_DIRECTORY` checks
JSON/CSV exactness and SVG XML/metadata/escaping without graphics or provider
calls. It emits sample SVG/CSV artifacts and a summary. `dom.cjs` additionally
captures actual Blob downloads from a real-service chart. The DOM download hook
does not exercise native save dialogs or OS download handling.


## Durable original exports

`dom.cjs` now reviews and writes owner game/run exports through the real service,
recovers uncertain replies, hashes every output inventory entry, verifies frozen
inputs/ready reports and tests real copy cancellation without new observations.
It records browser/Svelte warnings as well as errors. `check.py` exercises the
release `kiln jobs export` adapter and durable same-key/status recovery across a
real service restart. Neither uses a provider. Runtime `artifacts` fixtures cover
snapshot prefix, detailed/compact byte identity, validation, interrupted output
and the prepared-result/completion-marker recovery boundary. The latter models
the boundary through the durable database; it is not a claim of every real
SIGKILL/power-loss/storage-failure interleaving.


## Structured play presentation

`node tools/workbench-smoke/choice-presentation.cjs /private/tmp/NEW_DIRECTORY`
bundles the actual presentation helper and Svelte option component. Ten groups
check native reference identity formatting, exact numeric text, safe labels,
original-index submission, read-only inspection, convoke/payment fallback,
explicit single-option choice and pending-control behavior. It makes no provider
or graphics calls. `dom.cjs` adds real-service native group/reference filtering,
late-reply rejection, board focus, concealment and confirmed local-owner concession.
The Rust suite separately covers all 29 native decision projection variants;
synthetic projection fixtures are not full real-game UI walkthroughs.


## Durable local Play event history

The DOM workflow checks the `sessions.view:temporal_events_v1` caption, injects an
actual isolated SQLite projection failure with a matching checksum, confirms the
error while legal choice controls remain present, then restores the original head
and clicks Retry events. It checks that recovery sends no session mutation and
that concealment retains the normal private-view boundary. The finalizer still
stops only the test workspace service. No user workspace or provider is involved.

Friend lobby/connection lifecycle is currently covered by Rust tests (`cargo test
--offline -p kiln-runtime sessions::friends --lib`). The DOM workflow does not claim
a friend lobby screen, TLS, native graphics or cross-device LAN coverage.


## Local owner lobby service checks

The DOM/bridge workflow additionally invokes the real `sessions.lobby.host` and
`sessions.lobby.view` owner methods. It creates a fresh frozen Rust-policy session,
opens a lobby, confirms pre-start mutation rejection, explicitly starts it, retries
the same start key, and ends it as abandoned with no native choices. It checks the
small lobby response for absent setup fields and confirms that no listener was
started implicitly; local owner hosting capabilities remain advertised. These are owner RPC checks, not a host/join screen or network match.
For the provisional-log check, pause the fixture at a committed prefix, subscribe
to its next uncommitted game, then resume. This proves delivery without assuming
that game 100 will begin within a fixed time on every machine. Run the full Rust
regression before the DOM workflow when collecting uncontended behavioral evidence.
The test service needs local Unix socket bind/connect permission; if logs report
Operation not permitted, rerun with that permission rather than increasing a timeout.
Keep failed attempt artifacts and report load/startup acceptance separately.


## Independent friend controls

`cargo test --offline -p kiln-runtime sessions::friends::lobby::controls --lib`
checks the read-only health path, including empty native cache and prepared intent.
`cargo test --offline -p kiln-service friend_controls --lib` exercises the real
bounded typed queue with actual runtime credentials while all CPU slots are held,
plus drain/actor drop/worker loss. Neither fixture creates a network listener or
calls a provider. The DOM workflow remains an owner GUI regression; friend TLS,
transport/UI and cross-device acceptance are separate gates.


## Typed friend data gateway

`cargo test --offline -p kiln-service friend_data --lib` checks the actual guest
call-processing function with real runtime credentials and one Sessions actor.
The fixtures cover projected DTOs and moves, exact join/mutation recovery,
startup/control loss, CPU/queue admission, drop accounting, scope/revocation and
idle/shutdown state. `cargo test --offline -p kiln-runtime sessions::friends::lobby
--lib` includes invitation preflight/activity tests and the earlier control groups.
No listener, wire client or remote GUI is created by these fixtures. The full DOM
and independent `check.py` workflows verify owner/service regression separately.


## Secure LAN and host panel

`cargo test --offline -p kiln-service friend_transport --lib` opens actual local
TLS/WebSocket sockets and uses the production Rust client plus real session,
control and actor paths. Seven groups cover root/SAN rejection, strict guest
framing, scope, privacy, readiness/choice/reconnect, independent heartbeat and
listener stop/pin rotation. Local socket permission is required. No provider is
called. This is loopback transport evidence, not two-machine LAN acceptance.

`dom.cjs` now exercises the Play host panel through the real native bridge:
reserved human seats, local readiness, blocked disconnected Start, a deliberately
lost listener reply recovered with the exact original body/key, full temporary
certificate fingerprint, stale Stop, and invitation reveal/dismiss without browser
persistence or command-trace disclosure. It stops the test listener and confirms
zero native game choices. The finalizer stops only this test workspace's service.

Guest Join/play screens, native credential storage/background health, stable host
identity and cross-device/native visual acceptance remain separate work. See
[Secure LAN Transport](../../docs/11%20Research/Secure%20LAN%20Transport.md).


## Native credential vault

`cargo test --offline -p kiln-friends --all-features` checks 13 deterministic
vault/peer/status groups without reading Keychain. Twelve also participate in the
workspace run with host support. The eighth transport group uses a test vault and
real TLS to prove save/read-back before Join, wrong-root rejection before sending
credentials, and original reconnect recovery. Fake stores do not establish native
OS storage acceptance.

The optional `cargo run --offline -p kiln-friends --features credentials --example
vault_probe` uses only one newly generated account with canned data, prints its
nonsecret ID, disables prompts only in its own process, and deletes only its own
fixture after successful creation. It does not unlock Keychain or read existing
credentials. That initial Unavailable result masked an invalid-parameter adapter request.
The corrected no-prompt probe now reports Locked; real authenticated CRUD remains
open. Invalid native requests are reported separately rather than mislabeled as
storage unavailability.
Do not replace that failure with a file or report native acceptance as passed.


## Durable native profile references and SQLite upgrade

`cargo test --offline -p kiln-friends --all-features` now runs 29 vault/profile/
status groups. The default workspace run includes 28; only the macOS error-map
fixture is additional. The actual TLS fixture drives published credentials and
pending moves, original retry after acknowledgement loss, and exact one-choice
recovery. See [Native Guest Profiles](../../docs/11%20Research/Native%20Guest%20Profiles.md)
for CAS, stage/publish/retire, file-lease cancellation and Forget contracts. These
storage tests are not a delivered guest actor or Join/play UI.

The workspace uses Rusqlite 0.41.1 with bundled SQLite 3.54.1, including the WAL-
reset corruption fix. The linked-version Rust test rejects older unfixed mainline
libraries. `sqlite_upgrade.py --kiln target/release/kiln --db DB --source
STOPPED_OLDER_QA_WORKSPACE --output NEW_DIRECTORY` requires an inactive owner and
only terminal jobs, copies that fixture before use, then compares original job
metadata/evidence/artifact hashes through the actual updated CLI/service. It
checks that every source file hash stayed unchanged and stops only its copied
service. It does not resume simulations or use providers. Use isolated QA sources;
it is not a general workspace migration utility or a power-failure test.
