---
type: design
status: proposed
tags: [interfaces, gui, protocol, runtime]
updated: 2026-11-06
---

# Workbench Runtime Contract

## Secure LAN transport and host panel — 2026-11-09

The native TLS 1.3/WebSocket listener/client and Play host panel are implemented.
Read [[Secure LAN Transport]] for exact methods, limits, pin approval, temporary
host identity, queue cancellation and the next OS-store/native Join slice. This
supersedes earlier statements that no listener exists. Guest GUI, durable OS
credential storage, stable host identity and real cross-device acceptance remain
incomplete. The local owner MCP protocol is never accepted on the LAN socket.

## Scope and dependency direction

This is the M14 local runtime contract. W01–W03 implement the initial workspace DTOs, schema/type generation, canonical workspace identity/lock, transactional registry and original bundles. W04 adds a synchronous local managed executor (`kiln workspace run/resume`), with local lifecycle/report-equivalence checks recorded in the implementation guide. The Unix service/client/CLI/MCP implementation includes trusted autostart/reconnect, job subscriptions and provisional owner-game log streams, with macOS process/restart/racing-start/MCP-disconnect evidence recorded in the implementation guide; broader performance/platform acceptance remains pending. Windows transport, seat/session topics and production desktop remain pending. See [[Workbench Implementation Guide]] for exact task status. The desktop renderer must never own `Game`, a Rayon pool, a SQLite connection or provider credentials.

| Proposed package | Owns | May depend on |
|---|---|---|
| `kiln-protocol` workspace module | Wire DTOs and schema versions | Existing protocol dependencies; no runtime/UI |
| `kiln-runtime` | Commands, registry, jobs, sessions, artifact queries | Protocol, sim, engine, data, policies |
| `kiln-service` | Process startup, local transport, caller/session binding | Runtime, protocol |
| `kiln-client` | Framing, handshake, reconnect, typed command client | Protocol; no engine |
| Existing CLI and MCP | User/tool parameter mapping, output formatting | Client for managed mode; existing direct mode retained |
| `kiln-desktop` / `ui/` | Tauri bridge / presentation | Client / generated DTO declarations |

Put no UI or OS transport types in `kiln-engine`. Desktop packaging is feature-isolated so existing headless workspace builds do not require webview SDKs. New schemas live under `crates/kiln-protocol/schemas/workspace/`; future generated TypeScript lives in `ui/src/lib/protocol/`. Do not manually duplicate DTO field definitions.

## Workspace and process lifecycle

1. Resolve the selected directory to its canonical absolute path. Require local storage for v1. Symlink aliases must discover the same workspace; filesystem identity plus the persistent workspace ID resolves platform path/case ambiguity.
2. Initialize `.kiln/workspace.json` with `format: kiln-workspace-config/1` and an opaque workspace ID under an exclusive initialization lock. Existing `runs/`, `work/runs/` are offered for import, never moved silently.
3. Service acquires an OS-held `.kiln/service.lock` for its lifetime. It publishes connection metadata atomically to `.kiln/service.json`: workspace ID, protocol version, build ID, service epoch, endpoint and PID. PID alone is not proof of ownership.
4. Unix endpoint is a short hashed filename under a private per-user runtime directory; Windows uses a named pipe restricted to the current user. Do not place a potentially overlength Unix socket under the project path. Reject other-user callers. An explicitly supplied endpoint still requires matching workspace handshake.
5. Client tries the published endpoint; if unavailable, it launches the installed service binary with an argument array, no shell interpolation. Competing launches resolve through the service lock. Only the lock owner may replace stale endpoint metadata. Try connection with bounded backoff for 10 s, then report `SERVICE_START_FAILED` with diagnostics.
6. Service runs independently of the launching GUI/MCP process; stdout/stderr are not tied to MCP stdio. Closing a window or an agent connection only unsubscribes that client. Stop after five idle minutes only when no jobs are runnable, no sessions are active, and no clients are attached; durable paused jobs may remain.
7. Installed binaries find bundled executable resources relative to installation and card data through explicit settings/OS data directories. They must work outside a source checkout. Do not load arbitrary executable paths from an imported run.

Implemented initial CLI additions: `kiln service start|status|stop --workspace PATH`, `kiln sim submit SPEC --workspace PATH`, `kiln jobs list|status|pause|cancel|resume ... --workspace PATH`, and `kiln mcp serve --managed --workdir PATH`. Service start is explicit in the initial slice; automatic startup by arbitrary clients remains pending. Existing `kiln sim run` remains synchronous/direct until an explicit migration decision. Existing MCP without `--managed` keeps current behavior. Setup gains an explicit managed/workspace option; print exact invocation and selected work directory.

## Wire format and compatibility

Local transport uses UTF-8 JSON objects delimited by LF, maximum 8 MiB per frame, with normal JSON escaping for embedded newlines. This is Kiln's internal protocol; MCP remains its own stdio protocol. Never put diagnostic text on either protocol stream. Serialize all u64/i64 IDs, counters, seeds and revisions as decimal strings in new workspace DTOs to avoid JavaScript precision loss. Bounded u32 option indices, seat indices and floats remain JSON numbers. Existing artifact encoding is not changed.

This conversion applies recursively to report/game presentation DTOs too. Do not embed legacy `GameRecord`/`Replay` JSON unchanged into a JavaScript object: its wide integer values can already be rounded during parsing. Rust reads those artifacts and projects exact workspace types. A download/export may copy original bytes without decoding them in the renderer.

First request is `hello` with supported major version, client name/build, workspace ID and requested capabilities. Reply with selected `kiln-workspace/1`, service epoch, engine build/pool/data hashes, supported modes/formats, commands, log formats and limits. Unknown major version yields `INCOMPATIBLE_PROTOCOL` and closes the connection. Capability absence disables the dependent UI. Unknown optional response fields are ignored by new workspace readers; request objects reject unknown fields. Adding mandatory fields or changing meaning requires a new major or negotiated capability. Existing `deny_unknown_fields` artifacts do not gain this policy retroactively.

Request and response examples (the run was already submitted):

```json
{"protocol":"kiln-workspace/1","request_id":"req-7","method":"jobs.get","params":{"run_id":"run-42"}}
{"protocol":"kiln-workspace/1","request_id":"req-7","result":{"run_id":"run-42","revision":"3","state":"running","committed_games":"256","planned_games":"1000","report_status":"pending"}}
```

IDs in examples are illustrative; production run/session/workspace IDs are opaque UUIDs. Exactly one of `result` or `error` is present. Errors contain `code`, safe `message`, `retryable`, optional `field_path`, and optional `current_revision`. DTO schemas define required fields; examples are not full job records.

| Error | Caller behavior |
|---|---|
| `VALIDATION_FAILED` | Focus field path; keep draft unchanged |
| `NOT_FOUND`, `PERMISSION_DENIED` | Stop retry; do not reveal existence across seat permissions |
| `REVISION_CONFLICT`, `STALE_DECISION` | Refetch current object; require new user choice |
| `IDEMPOTENCY_CONFLICT` | Same mutation key with different body; do not execute |
| `WORKSPACE_BUSY`, `RESOURCE_LIMIT` | Keep queued work; display reason and limits |
| `DISK_FULL`, `ARTIFACT_CORRUPT` | Preserve committed artifacts; show recovery action |
| `VERSION_MISMATCH`, `INCOMPATIBLE_PROTOCOL` | Read available metadata; disable incompatible execution |
| `CURSOR_EXPIRED` | Fetch new snapshot and resubscribe |
| `CONTROLLER_REQUIRED`, `AUTH_REQUIRED`, `USAGE_LIMIT` | Wait; never select a paid fallback automatically |

Ordinary reads have a 10 s default timeout. Mutations returning job IDs must not wait for simulation completion. Preparation/import/export/replay-index operations exceeding the request window return an operation ID; a lost response is resolved by retrying the same idempotency key. Timeouts do not imply cancellation.

## Command families

All mutation requests carry `idempotency_key`; updates to existing mutable resources also carry `expected_revision`. A durable deduplication record is scoped by caller identity and workspace, stores the canonical request hash and response, and survives restarts. Same key/body returns the original result; different body fails. Retain deduplication records for the lifetime of the referenced run/session. Read-only request IDs are correlation values, not mutation keys.

| Method | Parameters | Result and behavior |
|---|---|---|
| `workspace.get` | none | Identity, capability/readiness state, configured worker/log budgets |
| `decks.import` | text or approved file reference, name | Immutable deck ID/hash, parsed list, legality and coverage findings |
| `specs.validate` | spec text, source directory | Field diagnostics, normalized spec/hash, resolved deck/policy hashes, rounded games/configurations and execution cost class |
| `jobs.submit` | validation token, input hash, execution profile | Durable run ID and `queued`; reject expired/changed input snapshot |
| `jobs.list` | state filters, cursor, page size | Job summaries, stable cursor |
| `jobs.get` | run ID | State, revision, committed/planned/in-flight counts, health and provenance |
| `jobs.pause/cancel/resume` | run ID, expected revision | Updated job after requested transition; no destructive artifact deletion |
| `games.get` | Original GameKey, owner viewer | One committed indexed game; exact primary-key lookup, no paging scan |
| `games.list` | run/configuration, typed filters, sort, cursor | Bounded game records plus exact count at a fixed revision |
| `logs.page` | game key, viewer handle, filters, cursor, limit | Redacted log rows and continuation; see logs spec |
| `reports.cards` | run/config IDs, owner viewer, optional deck/name search, cursor, limit | Paged saved per-card rates/distributions, exact matching count and availability |
| `reports.decks` | run/config IDs, owner viewer, optional exact deck filter, cursor, limit | Paged policy provenance/counters, interaction and mana statistics from saved reports |
| `reports.retry` | completed run ID, expected revision, idempotency key | Durable report-building acknowledgement; poll jobs.get/report status; never schedules game execution |
| `reports.get` | run ID, configuration, report revision | Existing report plus workspace presentation metadata; no policy execution |
| `charts.query` | run/configuration, chart ID, typed filters, revision | Bins/series, sample metadata and drilldown filter; no arbitrary SQL |
| `replays.open/seek` | game key, viewer handle, choice offset | Recorded-choice reconstruction operation / bounded view at that choice |
| `artifacts.export` | artifact IDs, viewer scope, chosen destination | Export operation; runtime resolves paths, checks scope and writes |
| `events.subscribe` | topic, cursor; game key for `game_logs` | Initial snapshot and live subscription on same connection |
| `events.unsubscribe` | subscription ID | Releases observer buffers; never cancels a job |
| `operations.cancel` | operation ID | Cooperative cancellation of replay-seek or spec-preparation work; no simulation/job mutation |
| `sessions.*` | see play-session spec | Controller ownership and legal choices |

Supporting screen commands use the same envelope and revision/idempotency rules:

| Method | Parameters | Result |
|---|---|---|
| `drafts.list/get/save` | draft kind/ID, content, expected revision for save | Workspace-owned editable spec/deck/policy/scenario drafts; no mutation of submitted inputs |
| `cards.lookup` | names or stable card IDs, DB hash | Card text/characteristics/coverage from selected local DB; explicit ambiguous/not-found results |
| `policies.validate` | script snapshot, deck snapshot, engine/pool identity | Existing playbook validation result and source diagnostics; no simulation/model inference |
| `data.status/coverage` | DB identity, optional deck filter, paging | Readiness and current coverage evidence |
| `data.fetch/build` | explicit source/configuration, new DB destination | Cancellable operation ID; publish new DB only after successful build |
| `scenarios.validate/start` | scenario draft/snapshot, pool identity | Existing parser diagnostics / isolated single-owner judge session; no claim of complete reachable-state validation |
| `scenarios.explain` | session ID, event index or attempted priority action | Existing why/why-not result with source rule and supported explanation depth |
| `references.import/list` | observation rows and provenance / filters | Validated external result reference, with comparability metadata; see reports spec |
| `dev.run` | enum: `verify_cards`, `puzzles`, `blunders`, `audit`; typed settings | Operation/artifacts from existing Rust functions; no free-form shell command |

Local owner identity comes from OS peer credentials and workspace ownership. A client instance ID is useful for display/reconnect but grants no extra permission. Seat-scoped principals come from the session capability handshake; those connections cannot call workspace/admin/reference/dev commands. Operations from the table expose status/cancel through `operations.get/cancel` and subscriptions, with no effect on unrelated jobs. Schema completion for W01 must include each implemented method; future methods are absent from capabilities until implemented.

Implemented `specs.validate` starts a bounded preparation operation; `operations.get` polls for its token, input hash, submitted/execution spec hashes, identity, warnings and expiry. `operations.cancel` supports obsolete preparation operations; cancellation accepted before completion processing prevents a validation token from being pinned. Validation tokens pin copied input content for 10 minutes; submission copies/publishes that content into the run. If the draft changes, validate again. Hashes must cover deck text, playbook content, effective defaults, engine build, card pool and execution profile. The profile is a new workspace object containing `worker_slots`, `retention`, `billing_route` and optional agent/API budget; do not inject those keys into `kiln-spec/1`. Recursively detect paid `llm` policy kinds inside compose/search/playbook fallbacks. `billing_route: local_or_external` rejects those policies. An API profile references a service secret handle, never key text in a spec, report or UI payload.

Keep `submitted_spec_hash` (the user's normalized source) distinct from `execution_spec_hash` (the portable spec after replacing input paths with frozen run-local copies). Validation reports both and pins the exact copied content used to compute them. A source file edited after validation must not alter those copies; a changed draft needs a new token. The legacy manifest's spec hash matches its actual exported resolved execution spec, not a stale pre-rewrite hash.

For managed API execution, require an explicit failure policy: `pause` by default, or an explicitly selected Rust fallback that is counted and labelled in reports. Today's direct `LlmPolicy` has fallback behavior already; do not wrap it and claim pause semantics without changing/adapting that behavior. Provider/model fallback also needs visible provenance. A fallback may never change from subscription authentication to an API route.

## Job state machine

| Current state | Trigger | Next state / semantics |
|---|---|---|
| queued | Resource lease available | running |
| queued | Pause / cancel | paused / cancelled |
| running | Pause requested | pause_requested; no new chunks; finish and commit active games |
| pause_requested | Active work drains | paused |
| running or pause_requested | Cancel requested | cancelling; stop at next cooperative boundary; discard uncommitted game attempts |
| cancelling | Workers stop, durable progress saved | cancelled |
| running or pause_requested | All planned games committed | complete; report may still be building |
| paused/cancelled/interrupted | Explicit resume, identities match | queued; preserve run ID and committed games |
| any nonterminal | Unrecoverable execution/storage failure | failed with reason and recoverable flag |
| running/pause_requested/cancelling at service crash | Startup reconciliation | interrupted; never silently restart paid work |
| failed, recoverable | Explicit resume after cause fixed | queued |
| complete | Run again | New run ID, linked parent; original is immutable |

`report_status` is independently `pending|building|ready|failed`; report generation failure does not erase completed games. Resume is unavailable if the exact required engine/pool cannot be loaded. Snapshot paths must not authorize launching an unknown executable; users choose an installed compatible engine. A clean stop request to the service drains/interrupts jobs explicitly; window close is not stop.

Service serializes job commands. A repeated cancel is idempotent. When completion beats cancellation, return complete and the new revision. Disk pressure stops admission, requests pause, and writes only within remaining capacity; an actual write failure enters recoverable failed. Never promise preserving an uncommitted game after ENOSPC.

## Scheduler

Default batch worker budget is `max(1, available_parallelism - 1)`, configurable. Initially admit whole-job leases FIFO: `worker_slots` must be between 1 and the global budget, and the sum of active leases cannot exceed that budget. Per-run Rayon pools may remain during extraction, but only within a lease; a later shared-pool refactor must preserve behavior. Search work uses the same lease, not another unaccounted pool.

Reserve the remaining CPU capacity for UI/runtime/live work; when only one core exists, yield at bounded decision/chunk boundaries. Interactive work is scheduled before a new batch chunk. Pause latency is the longest in-flight game; show that fact. Cancellation latency is bounded by the longest engine/policy call between checks, so add cancellation checks to long search loops before claiming a time target. Network waiting does not hold a CPU lease. Do not solve the current synchronous LLM adapter by blocking the shared scheduler; its blocking calls need a separately bounded executor before enabling API jobs here.

The implemented scheduler lives in `runtime::scheduler`; its budget belongs to `Workspace`, not an executor instance. Jobs reserve a whole-job lease before creating their Rayon pool and release the pool before releasing the lease. Queued control is polled every 25 ms; durable job intent is also checked at admission/batch boundaries. `RunControl` bridges in-flight cooperative cancellation; the service forwards active pause/cancel flags, while interactive priority remains later work. No scheduler latency or throughput target has been measured.

## Metadata and persistence

```text
workspace/
  .kiln/workspace.json
  .kiln/service.lock
  .kiln/service.json
  .kiln/registry.sqlite       authoritative job/control/dedup metadata
  .kiln/index.sqlite          rebuildable artifact search/query index
  runs/<opaque-run-id>/
    workspace-run.json       versioned managed-run identities/profile
    inputs/                  copied spec, deck and playbook inputs
    spec.resolved.yaml        existing format, portable input references
    run.json                 legacy projection, not service control state
    games.jsonl              legacy result export
    games/                   committed authoritative bundles (logs spec)
    report.json / report.md  derived exports
```

The layout above is the target, not a claim that every file exists today. Current frozen inputs/profile/identity live in SQLite; per-run `workspace-run.json` identity publication is implemented on execution/report construction; automatic portable run-local input-file materialization remains pending. Standalone frozen-input export is implemented through the owner CLI described below. `index.sqlite` is implemented as rebuildable owner-only query data. The local executor writes legacy projections and reports after game completion. Run directories also hold execution/publication OS lock files and separate `failures/` evidence, as specified in [[Workbench Logs and Reports]].

Logical registry tables: `workspaces(id, format_version)`, `jobs(id, revision, state, reason, input_hash, profile_json, committed_count, total, report_status)`, `mutations(caller_id, key, request_hash, response_json)`, `job_transitions(run_id, revision, state, reason)`, and session tables in [[Workbench Play Sessions]]. Composite mutation key is unique. Persist state change and its deduplication response in one registry transaction. SQLite is service-owned, WAL enabled, `synchronous=FULL` for acknowledged control operations, bounded busy timeout and short transactions. Numeric storage uses checked conversions; values exceeding SQLite signed range use canonical decimal text, not lossy casts.

Implemented physical schema (`user_version=3`): `jobs(id,data,input)` stores complete typed Job and InputSnapshot JSON, with wide integers as strings; transitions/dedup/workspace identity are separate tables. This avoids lossy scalar conversions and freezes deck/script content before execution. `committed_evidence(run_id,config_id,game_index,commit_hash,relative_path)` indexes verified successful game keys; `failed_attempts` adds an attempt ID to the key and stores failed execution evidence separately. W03 migrates v1 opening-hand planned counts to one configuration per deck. Original deduplicated mutation responses remain unchanged by migration. W04 adopts sealed newly published bundles incrementally, with a full evidence audit on execution/recovery. Future query/index extraction uses an explicit `user_version` migration rather than silently changing existing databases. Registry mutations take authenticated caller identity from the future service; the Rust library is an internal trusted API, not a network authentication layer. Schema v3 adds persisted validation token mappings, copied submission content and ten-minute expiry. Identical caller/input/profile revalidation renews the same handle; expired copied payloads are pruned without changing that mapping. A committed submission retry resolves before token expiry checks. No API billing route is enabled in the implemented DTO/registry.

**Authority matters:** the registry contains control intent that cannot all be reconstructed from result files. Back it up through SQLite's supported backup API, not by copying a live DB file. `index.sqlite` can be discarded and rebuilt. Immutable game bundles are authoritative game evidence. `games.jsonl`, counts and reports are repairable projections. Artifact publication and crash reconciliation are defined in [[Workbench Logs and Reports]]; SQLite and file writes are not one transaction.

## Subscriptions, paging and recovery

`operations.cancel` supports replay-seek and spec-preparation operations, advertised by `operations.cancel:replay_seek` and `operations.cancel:spec_preparation`. A `kind: cancel_request` acknowledgement returns the operation's current status and `cancel_requested`; it does not claim that the worker has stopped. Repeated requests for a running seek are monotonic/idempotent. Already terminal seeks return their terminal status with no new cancellation request. A cancelled worker completes with `status: failed` and error `OPERATION_CANCELLED`; clients display cancellation rather than a simulation failure. A request accepted before completion processing wins over a late successful board result. The worker slot remains occupied until worker exit. Unknown/expired/old-epoch IDs return not found. The same acknowledgement/terminal rules apply to preparation: cancellation accepted before completion processing discards late success and prevents token pinning; already completed tokens are not revoked by cancelling their terminal operation. Report retry and synchronous query calls are not operation IDs. Closing a transport alone does not cancel an asynchronous operation; a view owner explicitly sends cancellation when superseding/closing its view. Service stop requests cancellation of active seeks and preparation, then waits for cleanup. Preparation remains admitted as busy until its worker actually completes; cancellation is not permission to start an overlapping compiler. Preparation thread-spawn failure becomes a terminal resource-limit operation and releases admission.

Cancellation is cooperative during original file hashing/reads, replay-input validation, concessions and saved-choice reconstruction, with checks before/after board projection. It never reruns a policy, applies a user choice to a live game, alters original bundles, changes job counts, or skips validation on a successful seek. A current OS filesystem call, scratch SQLite statement, setup/engine application or bounded serialization cannot be preempted; latency remains measured acceptance work. All partial board results are discarded on cancellation. Existing library seek methods remain available without cancellation, with controlled variants for service/view hosts.

Synchronous owner analysis advertises `queries.cancel_on_disconnect`. A view uses a dedicated connection with one outstanding request and no pipelining, keeping both directions open while awaiting its response; EOF (including write half-close) abandons that connection's pending read query. The service probes peer EOF every 50 ms while waiting for a worker, then signals that query's cancellation flag. Game/log/chart queries combine the flag with the existing eight-second SQLite progress deadline; report readers/projection loops check it as well. Queued or late results on the abandoned view are discarded. No simulation job, background index, report builder or asynchronous operation is cancelled by this connection flag.

`Client::query_cancellable` consumes a dedicated client and accepts only games/logs/charts/report read requests, plus a caller-owned atomic flag. It requires the advertised capability, polls partial reply frames with 50 ms read timeouts, closes on cancellation and never automatically reconnects/replays the obsolete request. It rejects mutation/seek/index-preparation requests before sending. Ordinary durable mutation retry behavior is unchanged. Callers still guard their UI view generation before applying a result that completed before cancellation. Existing uncancellable Rust query methods remain wrappers for library compatibility. These are cooperative checks, not a measured latency guarantee: SQLite open/lock waits, a bounded whole-report JSON parse/sort, a current filesystem call and serialization can delay release. Query cancellation does not remove the 32 MiB source-report memory limit or make reports streamed statistical sources.

Owner job snapshots/notifications and selected original-game log streams, bounded queues and reconnect helpers are implemented, with behavioral acceptance pending. Selected board snapshots and seat-scoped topics remain pending. See the implementation guide for current caps/cursors and the requirements below for the full target.

`events.subscribe` atomically registers the observer and returns a snapshot with its cursor, then delivers events after that cursor. Each message has subscription ID, service epoch, topic sequence and resource revision. Cursors bind topic, viewer, filter hash and epoch. Never reuse a cursor after changing any of those. Keep at most 1,024 queued notifications or 4 MiB per subscriber; overflow terminates the subscription with `CURSOR_EXPIRED`. Drop/recover observer delivery, never authoritative log writes. A service restart requires a fresh snapshot; durable logs have separate artifact cursors.

**Provisional log specialization (2026-11-04):** the preceding resumable cursor/resource-revision rule applies to durable job state. `game_logs` is an owner-only future-row stream, negotiated by `events.subscribe:game_logs`; it requires `game` and rejects a non-null cursor with `CURSOR_EXPIRED`. Its distinct `kind: game_logs` snapshot supplies the selected game, current attempt (if any), next decision/event offsets, subscription ID, epoch and sequence zero. Registration and snapshot offsets are atomic with original-row delivery. Notifications have strictly consecutive subscription-local sequences and game/attempt identity rather than a fabricated durable resource revision. Rows contain canonical original `jsonl` text, category and `committed: false`. `ended` is `committed`, `failed`, `superseded` or `abandoned`; only registry adoption permits the first two, and only `committed` counts as a successful original. Supersession identifies the already saved attempt. On abandonment, overflow, disconnect or reconnect, discard the provisional rows and resnapshot; complete committed logs remain available through `logs.page` with its separate artifact cursor. No retrospective provisional rows are promised.

There are two bounded delivery stages for live logs: runtime and encoded transport, each capped at 512 messages/2 MiB per observer, sharing the overall 1,024-message/4 MiB queued-payload budget. Bounded in-flight encoding/object overhead is additional. At most 32 runtime observers are admitted. Original capture never waits for queue space or socket I/O; short in-process registration/row locks are shared. Overflow at either stage invalidates only that observer. Preview latency and throughput interference still require measurement; the timed disk-flush requirement remains separate. These payloads are unrestricted private owner analysis and must never be reused as seat/public projections.

Timed pending writes now run on one lazy workspace timer, independent of policy calls and the service actor. A selected detailed capture writes and file-syncs a private compressed pending copy after 200 ms of dirty time, with a 25 ms scheduling tick. This is a scheduling target, not measured proof of ≤250 ms completion under filesystem/scheduler load. Canonical final segments keep their original row/byte boundaries; viewing does not alter bundle layout. Timer failures poison finalization, and workspace close joins the timer before releasing ownership. Pending files are private scratch, excluded from publication and crash recovery, and confer no committed acknowledgement. See the implementation guide for remaining acceptance.

`reports.cards` pages saved owner-only statistics in exact deck-name/card-name order. Page size is 1–500; literal case-insensitive card-name search is limited to 256 UTF-8 bytes and deck matching is exact. Cursors bind workspace, run, job revision, viewer, configuration and filters. Responses distinguish pending, failed, not applicable, not recorded and available; a zero-match available page is not missing metrics. Every rate carries decimal-string numerator/denominator and null estimates when its denominator is zero. IWD and q-values retain the original report's confounding note and estimator; no policy/replay/model is run for this query. The source report's initial 32 MiB read limit still applies; paging bounds responses, not source parsing.

`reports.decks` follows the same owner/revision/page limits with a separate cursor and exact deck-name order. It projects saved policy recipe, decimal-string component counters, optional playbook share/errors, interaction averages and mana averages/missed-land-drop rate. Missing metric objects are null, never synthesized zeroes; source averages have no newly inferred denominator. Opening-hands mode is not applicable for these game statistics. Optional exact deck filters are limited to 256 UTF-8 bytes. Responses distinguish unavailable metric sections from an available query with no matching rows, and never run a policy or claim that the terminal agent's billing route can be inferred from a recipe.

`reports.retry` accepts only complete jobs with pending/failed reports, using the same revision/key envelope as job mutations. Resolve an acknowledged duplicate before drain/busy/state admission; never start a second builder for that duplicate. One explicit retry builder runs at a time, outside simulation worker leases and with the same per-run execution lock. The initial implementation requires the matching installed engine/data identity to prepare frozen metadata, but executes no game/choice/policy. It audits originals and rebuilds derived files only. Poll the job's report status; ready reports are not force-overwritten. Service stop drains an admitted builder. After process death a complete/building report becomes failed; no automatic report or simulation work starts. Repeating the old acknowledged key returns its original acknowledgement; use a fresh observed revision/key for a new retry attempt.

Progress coalesces to 4 Hz, selected game snapshots to 10 Hz, and immediate state changes bypass the cadence. Tauri uses a scoped channel per subscription. UI applies only higher resource revisions and rejects a delta whose base revision is missing. In v1 prefer bounded snapshots to complex board patches; if larger than the frame budget, zone pages carry the same revision and a refresh invalidates old pages.

List queries default to 100 rows, maximum 500. Stable ordering always has an ID/index tiebreaker. The response pins a data revision; subsequent pages use it or receive `CURSOR_EXPIRED`. Parameterized SQL only; public filters use enums and typed values. Cancelling a view query stops its work, not the simulation.

On disconnect the UI marks retained data stale, disables mutations, and retries after 0.25, 0.5, 1, 2 and then 5 s intervals. Reconnect uses handshake plus fresh snapshot. Do not replay stale seat choices automatically. Uncertain job submissions retry the same durable idempotency key.

## Acceptance examples

- Two clients submit the same key/body concurrently: one run and identical response. Same key with edited spec: conflict.
- GUI closes during a managed run: MCP status and completion continue; reopening finds the same ID.
- Service dies after 256 committed games: startup reports interrupted, explicit resume schedules only remaining game keys.
- Old artifact parser receives no new fields; unknown workspace major fails before any mutation.
- A slow viewer exceeds its buffer: execution continues and that viewer resnapshots.
- A subscription-mode submission contains nested `kind: llm`: validation blocks it and names the field path.
- A quiet external agent: session waits; UI does not invent a quota percentage or claim API billing.

Research basis: [[Visual Workbench Design Research]].

### Preparation cancellation implementation boundary (2026-11-04)

`ManagedExecutor::prepare_submission_controlled` checks cancellation before input
loading, while reading copied deck/playbook files, between script staging and
policy rewrites, and around experiment construction. Its compatibility wrapper
is uncancelled. The service checks the flag again on serialized completion before
pinning a token; no job is submitted or policy choice executed by preparation.
A current parser/compiler, validation/hash operation or OS filesystem call cannot
be preempted. Cancellation has no measured latency target. New preparation admission bounds are
described below. Closing the requesting connection alone
still leaves asynchronous preparation running; send `operations.cancel` explicitly.

### New preparation input bounds (2026-11-04)

New managed preparations admit at most 8 MiB of encoded spec JSON, 8 MiB per
referenced deck/playbook file and 32 MiB combined encoded spec plus copied file
content. An incremental counting writer bounds spec serialization without making
an extra serialized spec buffer. File reads are limited to the remaining budget
plus one detection byte, rechecking after the read to cover file growth. Repeated
paths within each input category are copied once; deck and playbook categories
are budgeted separately even if they refer to the same file. Oversize input yields
`RESOURCE_LIMIT`; invalid UTF-8 and nonregular files yield validation failure.
On Unix, nonblocking open avoids blocking on a FIFO before checking file kind.
Symlinks resolving to regular input files remain usable; execution uses copied
content. These are input-content admission limits, not total RSS promises: parser,
compiler, normalized spec, source request and serialized registry copies coexist.
Existing frozen jobs are not retroactively rejected by these new admission limits.

### Recovery and report drain boundaries (2026-11-04)

Artifact audits now have a controlled registry entry point. It polls publication
lock acquisition every 25 ms, checks traversal/hash/read boundaries, and installs
a temporary SQLite progress callback for the audit. Cancellation rolls back
uncommitted reconciliation and discards its scratch table, without changing job
state/report validity to failed or annotating evidence as corrupt. A commit that
already finished remains valid; cancellation is not undo. Compatibility audits
remain uncancelled. SQLite lock waits and current filesystem calls are still
non-preemptible. No recovery latency target is measured.

Managed pre-game preparation/recovery uses a separate halt flag set by both
pause and cancel. The executor converts its cancellation result to the requested
paused/cancelled lifecycle rather than a recoverable execution failure. In-flight
simulation decisions still see only the cancel flag, so pause continues to drain
started games. Subscription disconnect is not a control request.

Service stop now cancels explicit report-retry workers and the report phase of
active completed jobs. Controlled report generation checks saved-record reads,
between configuration summaries, serialized output and publication copies. It
never enters a game loop or reruns a policy. It preserves complete game counts
and marks an interrupted derived report failed for explicit retry; worker
admission is retained until exit. Already-ready reports remain ready. A currently
running configuration statistic/bootstrap, sort, Markdown construction, compiler,
OS call or registry commit may delay cleanup; this is not bounded-latency shutdown.
Publication still replaces individual derived files atomically, not the whole
report directory. Readers require report ready. A partly replaced projection set
is failed and rebuilt on explicit retry. Named temporary publication files now
clean themselves up on ordinary error/cancellation; crash leftovers remain private.
The explicit report-cancellation extension below adds a separate durable RPC;
`operations.cancel` still applies to preparation/replay IDs, not run IDs or report retries.

### Indexed rate charts and participant filters (2026-11-04)

`charts.query:deck_win_rate`, `charts.query:seat_win_rate` and
`games.list:participant_filters` advertise the new indexed capabilities.
`participant_deck` is an exact participating deck label; `participant_seat` is a
positive one-based seat. With both fields, that deck must occupy that seat. With
seat alone, the seat must exist. These fields are in the cursor filter hash.
`kiln jobs games` exposes `--participant-deck` and `--participant-seat`.
`kiln jobs chart ... --kind deck_win_rate|seat_win_rate` uses the typed chart API;
MCP can pass its full strict filter object. Rate points include optional exact
`denominator`, optional Wilson `ci95`, and nullable `games_filter`. Null filter
means no contributing observations; existing count/histogram points still return
a filter object. Consumers check the chart-specific capability before requesting
new IDs. Source/method/drilldown semantics are in the logs/reports contract.

### Shared report construction admission (2026-11-04)

A workspace-wide FIFO budget permits one report construction/publication at a
time across automatic completion reports and explicit retries. Waiting checks
cancellation every 25 ms. A queued derived report remains `building`; no new report
status or RPC is introduced. Simulation Rayon pools/leases are dropped before
report admission. This limits simultaneous full-corpus statistical allocations;
it does not make a single report bounded in corpus size or reserve a global CPU
core for reports. Active job threads and prepared experiments can still remain
resident while waiting; dispatcher thread admission still includes those jobs.
Report preparation/audit before admission can overlap other work. Headless library
callers sharing the same Workspace use the same report budget.

### Controlled indexing and preparation internals (2026-11-04)

Index catch-up now controls original verification, compressed decision reads,
event-index/segment hashing and decoding, and individual log inserts. It checks
before a game's atomic index commit. An interrupted game's transaction rolls back;
prior whole-game transactions remain valid. Cancellation after commit may leave
its catch-up head unchanged; the next pass rechecks that immutable key as a no-op
before advancing. Service drain does not label this interruption an index failure.
Decision metadata also validates player/controller bounds before projection.
Current SQL lock waits, filesystem calls and bounded row serialization remain
non-preemptible; no latency guarantee is established.

`Experiment::prepare_controlled` checks deck/variant boundaries, playbook file
reads and individual compilation boundaries, pool construction boundaries, and
mapping cards/configurations. Legacy preparation/resolution entry points remain
uncancelled wrappers. A current deck parser/validator, swap calculation, pool
construction or single playbook compilation is still synchronous. Managed new
input content limits do not apply retroactively to direct legacy library calls.

### Bounded encoding and oversized responses (2026-11-04)

Local frame serialization now stops at the 8 MiB protocol bound before any bytes
reach a socket. Stricter queue/replay bounds use the same encoder; caller limits
cannot raise the protocol maximum. Retained byte buffers grow within that bound
(apart from allocator overhead), although source DTOs are already resident.
A response that exceeds the bound produces a small `RESOURCE_LIMIT` failure with
the same request ID, rather than silently breaking the connection during encoding.
A transport write failure is still an uncertain outcome. Oversize mutations may
already be committed: keep their original idempotency key, and query a narrower
view; a size-limit response does not undo the mutation. Client-side oversize request
encoding is a local nonretryable `FrameTooLarge` error and sends no partial frame.
Notification encoding uses its observer byte bound; oversize expires that observer
for resnapshot without blocking a simulation. Replay result retention checks use
bounded 4 MiB encoding, not an unlimited temporary serialization buffer.

### Final saved-report chart capabilities (2026-11-04)

`charts.query:mulligans`, `charts.query:opening_features`,
`charts.query:paired_delta` and `charts.query:loss_destinations` use final saved
statistics through the report query worker path. They do not open/wait for the
log index, trigger its catch-up or inherit its error state. `revision` pins the
job/report revision, not an index revision. Pending/building/failed reports return
explicit availability and no points; their completeness is preliminary until a
ready report is projected. Ready estimates remain final saved values. Unsupported
game filters are rejected rather than silently changing/ignoring their meaning.
The shared `ChartPoint` now has optional `excluded` (paired exclusions), and
saved summaries always return a null `games_filter`. Existing indexed charts keep
their original exact drilldown objects. See the logs/reports contract for units,
source counts and statistical interpretation. No per-card, judge, live-play or
remote-seat privacy boundary is added by these owner-only charts.

### Report-phase dispatcher accounting and spawn failures (2026-11-04)

After releasing a completed job's simulation pool/lease, its progress callback
advises the service that it entered report work. The service retains its control
in a finishing map, releases the simulation-dispatch slot, and can admit another
queued simulation. Total active plus finishing job threads stays at most 32;
report construction is still serialized by the workspace report lease. If the
advisory completion queue is full, conservative old admission remains until the
worker exits; the advisory cannot lose job/evidence state. Finishing jobs prevent
idle exit, receive drain cancellation and block overlapping explicit report retry.
Final completion removes either admission record. This improves admission only;
prepared experiments/waiters remain resident, CPU isolation and throughput are
unmeasured, and a saturated 32-thread report backlog still limits admission.

All service thread creation is now fallible. Simulation spawn failure records a
recoverable failed job requiring explicit resume; index spawn failure records a
retryable-by-user failed index; preparation/replay spawn failure produces a failed
operation; query spawn failure returns resource limit. Captured counter guards
release admission when spawning fails. A failed connection thread drops the
accepted socket/counter; existing clients/jobs remain owned by the service.
Report retry retains its original durable acknowledgement and records subsequent
spawn failure in current report status. OS diagnostic details go to service
stderr. Actual failure injection/concurrency evidence is still pending.

### Durable report diagnostics (2026-11-04)

`Job.report_error` and the same optional field on report pages/chart views retain
an independent typed report diagnostic. Older serialized jobs deserialize without
it. Report building/ready clears a prior diagnostic; report failure retains code,
retryable flag and a UTF-8 message capped at 8 KiB, without growing field/revision
metadata. Report cancellation retains `OPERATION_CANCELLED`. Startup marks a lost
report builder failed with an interruption diagnostic, preserving complete games.
Report worker panic/start failure is recorded independently rather than leaving
automatic reports building indefinitely. These diagnostics do not convert a
complete simulation to failure; artifact corruption can still fail the job as
specified. Explicit retry remains required. RPC idempotency returns the original
saved acknowledgement even when a newer job revision has a different diagnostic.

Query-index connections use a 2 MiB configured page cache and file-backed SQLite
temporary work with a 2 MiB configured temp cache. This requests bounded caches,
not a hard total-memory or disk quota: sorter buffers, row DTOs, source reports
and SQLite/allocator overhead remain. SQLite disk-full/out-of-memory failures
map to resource limit rather than a misleading corruption/unknown failure.
Saved charts reject unavailable modes/disabled metrics before parsing a large
report, and validate that a ready nonempty report has its frozen configuration.

### Explicit report cancellation extension (2026-11-04)

`reports.cancel` uses run ID, expected revision and idempotency key. It requires a
complete simulation and a building report; pending reports are not admitted.
Already-ready/failed complete reports return a no-op acknowledgement after the
normal revision check. A running report durably sets additive
`report_cancel_requested: true` while keeping `report_status: building`. This
avoids introducing a new report-status enum value for older clients. The service
signals its automatic/retry worker, retains admission until cleanup, and never
changes original game counts/state or cancels a different report. Duplicate
keys return the exact original acknowledgement; current status is read separately.

A registry-ready transition checks cancellation intent atomically. Cancellation
committed first prevents late ready publication; ready committed first remains
ready. Worker exit changes the report to failed with OPERATION_CANCELLED and
clears the pending flag. Explicit retry clears the diagnostic/request intent and
rebuilds from original records. Startup turns a lost requested builder into a
failed cancelled report, never an automatic retry. Existing frozen jobs and old
acknowledgements default the additive flag false. Current synchronous statistics,
compiler or OS calls can delay cleanup; this command does not establish a latency
bound. Service stop remains separate from this caller-keyed durable command.

### Statistical-loop cancellation refinement (2026-11-04)

Managed report distributions and paired comparisons now use controlled versions
of median/frequency and paired-mean bootstrap functions. They check at each
resample and every 128 random draws. Per-card cast distributions and game-shape/
decision summaries propagate cancellation as an error, never a partial estimate.
Public uncancelled statistical/build entry points remain wrappers. Resample count,
random draw order, seed derivation, bin-to-index mapping and rounding are intended
unchanged; no faster/different statistical sampler is substituted. Behavioral
bit-equivalence and overhead measurements remain acceptance work.

This narrows the old configuration-wide delay but is not a hard cancellation
bound. Current sorting/select-nth operations, nonbootstrap scans, above-2^53
floating-sum fallback, parser/compiler, Markdown and OS/registry operations may
still finish before checking. Report record/pair retention remains corpus-sized.

### Managed report partitioning and card folding (2026-11-04)

Managed report construction now commits its private ordering database and reads
one configuration's records at a time. It validates the exact frozen configuration
set, per-configuration/total counts, row checksums and record/index keys. Original
`games.jsonl` ordering and CSV rows remain based on the complete audited originals;
the CSV writer shares the same header/row formatter as the legacy path. Scratch
is private/disposable and never recovered as evidence. It is not a new artifact
format or an authority over the committed ledger.

A/B base outcome/winner projections have their own scratch checksums. The builder
matches each variant index against that disk-backed base projection, retains the
original ordered differences, drops the variant records before bootstrapping,
and calls the same paired-summary/statistical function as the legacy builder.
A missing/corrupt base scratch row is a failed derived build, not a silently
excluded original pair. Configuration results assemble in the same base-first/
lexical order; opening-hand results retain spec deck order. Fastest-win hints
retain the same ranking/index. JSON/Markdown share one artifact writer.

Per-card facts fold into a shared accumulator while records are read. It preserves
first-seat selection for repeated deck labels, tracked-deck/minimum-sample rules,
card-name order, q-value adjustment, first-cast seed labels and the correlation
note. The in-memory calculation copy then discards raw card-fact vectors; original
bundles, ordering rows and JSONL/CSV remain unchanged. The legacy builder uses the
same accumulator/finalizer. Lookup visits actual unique deck labels in a game,
not every configured variant on every row.

This is a memory reduction, not a bounded-memory pass: one configuration's compact
record vector, output statistics, current scratch row, bootstrap distributions
and ordered paired differences remain resident. High-cardinality distribution
fallback and final report size can still grow. The standalone legacy report path
still loads its complete record corpus. No statistical sample is truncated or
downsampled. Exact managed/legacy byte/value equivalence, crash/error behavior,
RSS and throughput are still acceptance work; compilation alone proves none of them.

### Derived report disk-reserve checkpoints (2026-11-04)

Managed report staging now checks the workspace reserve before opening scratch,
at ledger-page boundaries and periodically while writing ordered JSONL. Final
statistics output checks before writing, around Markdown construction, at roughly
1 MiB serialization intervals and flushing. CSV checks every 128 records;
publication copies check before reading and at roughly 8 MiB intervals. Low or
unknown availability fails only the derived report with a resource-limit diagnostic
and explicit report-retry guidance; complete original games remain intact. Zero
reserve still explicitly disables admission checks.

These checks are not space reservations or an I/O quota. A current SQLite spill,
large value/record/write, buffered flush, filesystem call or competing process can
consume space between checks; real write failures still fail the report. Scratch
and unfinished publication files are cleaned on ordinary unwind/error, while crash
recovery still uses original evidence and does not trust report scratch. Existing
standalone report writers remain workspace-policy independent; their optional
output checkpoint hook is used by the managed owner. No disk-exhaustion injection,
reserve-overhead or recovery latency measurement has been run for this change.

### Operational active-time checkpoints (2026-11-04)

New jobs start with optional `checkpointed_active_ms: "0"`. The executor measures
admitted execution with a monotonic clock after starting a simulation lease,
including games/capture/publication/callback work, and excludes preparation,
queueing, pauses and reports. Batch adoption commits count and measured time in
one registry transaction. A clean stopped simulation phase records a final point
before report generation. The value is operational provenance, not deterministic
simulation input or report statistics; do not compute game-win estimates from it.

Old jobs default timing to unknown. A crash/unclean active failure or newly
reconciled orphan work invalidates cumulative timing rather than inventing a
missing duration. Previously recorded history remains valid as historical
checkpoints. This is recorded active time, not total wall time; failed tails can
be unmeasured and a current long game has no new committed checkpoint yet.
Zero-millisecond checkpoints cannot produce an elapsed-time rate estimate.
Registry schema 4 adds an append-only progress table with immutable entry IDs,
wide count/time/revision strings and a run/sequence index. No legacy history is
backfilled from wall clocks or summed per-game CPU timings.

### Paged operational progress history (2026-11-04)

`jobs.progress` takes run ID, owner viewer, optional cursor and page size 1–500;
it returns `kind: run_progress`, a current job snapshot, immutable checkpoint
samples, a through-sequence bound, warnings and next cursor. Samples have exact
sequence/revision/time/count strings and job state. It uses the bounded read worker
path without depending on the log index, supports query cancellation/disconnect,
and is available as `kiln jobs progress` and MCP forwarding. This is the source
for the planned operational run-progress graph, not a statistical chart estimate.

A first page fixes the upper entry's sequence and random immutable entry ID.
Cursors bind workspace/run/viewer and that upper entry, and validate the prior
page boundary. An older restored registry cannot reuse the sequence for a new
point without expiring the old cursor. New points are excluded from the pinned
history; the returned current job may advance while paging. Read validation checks
canonical counters, monotonic samples and that history is not ahead of current
job revision/count/known time. No history is downsampled or invented. Chart
consumers may format recorded-time throughput only for nonzero measured intervals,
label missing tails, and preserve extrema/counts when displaying fewer marks.
Closing a progress reader does not pause/cancel execution.

### Legacy metadata migration retention (2026-11-04)

Schema-1 planned-count correction and startup control recovery share bounded raw
keyset pages, dropping the read cursor before updating stable-ID rows. Migration
reads frozen input text only when needed and decodes one input at a time, instead
of collecting the workspace corpus. The first query has no lower key bound;
invalid empty/null or mismatched job identities are errors, not skipped rows.
The ~1 MiB/128-row target permits one oversized row/lookahead and does not bound
one decoded snapshot, the collecting compatibility API or total migration lock
latency. The migration stays atomic and preserves earlier idempotency responses.

## Job-list read isolation and service drain

`jobs.list` uses an independent registry connection in the shared two-analysis-
worker budget. Its controlled library API polls cancellation per decoded job and
uses the same eight-second SQLite instruction deadline and 500 ms busy timeout as
operational progress history. Both controlled registry reads restore the normal
five-second busy timeout before returning, including failure/cancellation, and
remove their instruction callbacks. List page sizes are 1–500, cursor text is at most
4096 bytes, and at most 32 state-filter entries are accepted before deduplication.
These are work bounds, not hard RSS or end-to-end latency guarantees.

The typed client's dedicated-connection read cancellation supports `jobs.list`.
Stopping the service rejects new analysis queries and signals already admitted
queries, including queries on clients that remain connected. Cancellation does
not mutate simulation state. The service waits for actual worker exit; current
OS calls, parsing, encoding and other synchronous work may delay drain. Weak
cancellation handles are retained per connection, coalesced and pruned, rather
than accumulated for every read.

## Structural validation of saved report reads

Before projecting ready saved report data, the owner reader checks report
version/mode, exact frozen configuration/deck membership, missing/duplicate rows,
each configuration's count and job-wide committed/planned totals. Paired sections
must cover precisely the frozen A/B variants with matching base labels, bounded
pair counts and consistent basic win denominators. Zero-game simulation reports
may omit configuration rows, matching the existing writer; opening-hands reports
retain zero-count rows per deck. Invalid JSON or structure is `artifact_corrupt`.
These checks do not authenticate the file, recompute estimates, certify every
numeric field or update original evidence/job status.

`reports.get` validates frozen configuration membership before readiness and
validates scope/revision cursors before reading report data or returning a pending
page. Incoming and generated cursors are capped at 4096 bytes. Opening-hands
card/deck pages can return `not_applicable` without reading saved report JSON.

## Streamed opening-hand report counting

Managed opening-hand reports consume verified saved records one at a time.
Counts retain only observed mulligan categories, configured feature definitions
and per-feature presence totals, plus the current decoded/case-folded hand.
Presence matching is case-insensitive and each hand contributes at most once to
a feature. The same accumulator and Wilson/r4 functions serve the standalone
builder; deck order, first-record seating, zero-hand categories and feature keys
retain their existing output semantics. The completed managed report verifies
per-deck and total planned counts. Originals and full JSONL/CSV are preserved.

This removes the number-of-hands record vector from managed opening counting.
It does not bound configured/final output size, the standalone caller's input
vector, or other simulation modes' configuration/A/B storage. Output equivalence,
performance and cancellation latency remain unmeasured.

## Saved-report reply byte checks

Summary/configuration, card and deck pages preflight encoded size with a capped
counting writer, without allocating a second page-sized JSON buffer. The payload
budget is 8 MiB minus 4 KiB envelope headroom. Cancellation is checked during
serialization; over-budget replies return `resource_limit` with paging guidance.
The final service encoder enforces the full frame limit independently. Source
reports and projected DTOs remain resident; the counting pass is not a streamed
report reader or a measured memory/latency guarantee.

## Card-page candidate selection

`reports.cards` scans the selected saved section while retaining at most
`page_size + 1` ordered deck/card candidates after the cursor boundary. Match
counts include every row matching the filters, independent of cursor position.
Duplicate deck/card keys are checked across the source section, including rows
outside the filter/page, using a per-deck name set. Pagination ordering and cursor
encodings are unchanged. This avoids the previous full-section reference vector
and global sort; the full decoded source and largest deck's name set remain.

## Standalone frozen-input export (initial owner CLI)

`kiln workspace export-inputs RUN --workspace PATH --output NEW_DIRECTORY --json`
uses exclusive workspace ownership; stop the independent service before this
local command. It requires neither a card DB nor engine preparation. It reads
only the immutable registry snapshot, validates the saved input/profile hash and
identity, and copies no original source path from the live filesystem.

The export contains `spec.json` (portable `kiln-spec/1` JSON, accepted by the YAML/
JSON spec loader), `spec.source.json` (original normalized spec), content-addressed
`deck-<sha256>.txt` / `playbook-<sha256>.rhai` files, and `workspace-run.json` with
format `kiln-input-export/1`. All deck-file/playbook references in `spec.json` are
relative generated names, including nested compose/fallback/search recipes.
Portable outputs.dir is reset to the normal relative default. Seeds and engine
settings remain the frozen values. Source and portable spec hashes are distinct;
the original job/input/build identity is provenance, not a claim that a fresh
submission resumes that job. The manifest records exact file byte counts and
SHA-256 digests, original-to-export bindings, profile and source job revision.
Original path bindings/source spec are owner-only provenance and may contain local
paths; this is not a seat/public export. Wide native spec integers must stay in
Rust/file bytes, not JavaScript number decoding.

The output parent must exist and the destination must be new. Private staging is
on that filesystem; files are streamed in bounded write chunks and synced before
publication. The final directory is reserved exclusively (0700 on Unix), files
are linked without replacing existing names, and the manifest is linked last as
the completion marker. Normal failures remove only files created by that attempt,
then remove the empty reserved directory. A crash can leave private staging or an
incomplete destination; absent manifest means incomplete. Cancellation can race
a final commit: inspect the manifest before retrying with another new path.
Filesystems without same-volume hard-link support return an error. Disk reserve
is checked at the destination filesystem, including during writes; it is not a
space reservation. This is not an atomic workspace snapshot or an authenticated
archive. No originals/jobs/reports are changed, and no policy/provider is called.

This phase does not implement async `artifacts.export`, GUI destination selection,
saved-game/log export, import, restore or automatic per-run metadata publication.

## Frozen-input export verification

`kiln workspace verify-inputs DIRECTORY --json` needs no workspace/card DB and
never executes a policy. `input_export::{verify,verify_controlled}` check the
completion marker's version, exact declared file inventory, content-addressed
binding names, byte counts/SHA-256, normalized source spec/hash/profile, recreated
frozen input hash and exact deterministic portable-spec rewrite/hash. Undeclared,
missing, nonregular or symlinked entries are rejected. Unix opens also use
O_NOFOLLOW/O_NONBLOCK against final-component symlink/FIFO replacement. Source
path keys remain literal metadata and are never opened. Verification checks
internal consistency, not origin authenticity; compare input_hash against a
separately trusted source job. It does not certify card legality or replay/build
compatibility and does not import or execute the export.

Both export and verification cap manifest JSON at 16 MiB, each other file at
32 MiB, all files together at 128 MiB, and expanded frozen deck/script text at
64 MiB (including content shared by multiple source bindings). Existing frozen
jobs are not retroactively rejected by execution; these are export limits.
Export stages and checks aggregate limits before reserving the final destination.
Verification reads bounded bytes, detects growth, processes files sequentially,
polls cancellation and bounds alias expansion before copying text. Reconstructed
snapshot/spec parsing/hashing remains resident/synchronous; these byte budgets
are not hard RSS or latency bounds. No import/restore/remote scope is enabled.

## Packed ordered A/B outcomes

Managed and standalone A/B report builders retain usable ordered pairs in
`PairedOutcomeAccumulator`, using two payload bits per pair (base-won and
variant-won) plus exact win counters, rather than a four-byte signed difference.
At bootstrap draw index i the difference is still variant_won minus base_won for
the original pair i. The shared indexed bootstrap retains the same RNG seed,
number/order of draws, integer summation, resamples, quantile selection and
rounding; existing slice-based statistical entry points remain available.
Pairs excluded for caps remain excluded before accumulation. Storage still grows
with usable pairs; vector capacity/metadata are additional overhead. This is a
representation change, not approximate sampling or a changed estimator. Numerical
byte equivalence and performance have not yet been measured.

## Policy provenance report folding

`PolicyAccumulator` folds original per-seat counters and the first five distinct
seat-prefixed runtime error messages while each configuration is read. Present
decks retain source-spec/variant recipe order, default/base recipe fallback and
the existing first matching seat rule when labels repeat. Capped records remain
included. Counter/answered-total overflow is rejected. Managed calculation copies
then discard per-game policy maps/errors; original scratch, JSONL, CSV and bundles
remain complete. The standalone builder uses the same accumulator, and existing
partitioned/card entry points remain available. Final distinct counter keys,
sampled messages and one compact configuration still remain resident. Exact
output equivalence, overflow/cancellation cases and performance remain pending.

## Streaming frozen-input and mutation hashes

Frozen snapshot/submission and registry mutation/idempotency digests now stream
compact serde JSON into SHA-256 with a fixed 16 KiB buffer instead of retaining
the encoded JSON vector. The tuple shapes, field ordering, hash algorithm and
stored digest encoding remain unchanged. `SubmitJob::input_hash_controlled`
adds cooperative cancellation for export/verification; the original input_hash
entry point remains. This changes temporary hash storage, not registry/frozen
formats or identity semantics. Decoded inputs remain resident; snapshot parsing,
validation and other serialization paths are separate. Historical digest equality
and cancellation/resource behavior still require runtime acceptance.

## Registry v5 transition identities and job-list restore cursors

Registry schema 5 adds a unique 128-bit opaque identity to every job transition.
Migration assigns historical rows identities within the same transaction, before
any schema-1 opening-count correction can append a transition. New transitions
receive fresh identities. Frozen job/input data and original idempotency replies
are unchanged. The migration updates transition metadata in SQLite without
loading a job corpus; its transaction/WAL cost and duration remain unmeasured.

`jobs.list` cursors now bind the latest transition identity as well as its numeric
sequence, workspace and filters. Restoring a registry and later reaching the same
sequence on a different branch expires old cursors. Malformed/oversized and
pre-upgrade cursors return `cursor_expired`; clients restart pagination. This is
snapshot invalidation, not an authorization token or file-authentication scheme.
Schema-4 progress-history entry identities and service epoch binding remain
separate and unchanged. Older executables refuse the newer registry version.

## Managed-run identity projection

After frozen engine/data identity verification and before simulation admission,
the managed executor atomically writes `runs/<run-id>/workspace-run.json` with
format `kiln-managed-run/1`. The small projection records workspace/run IDs,
frozen input hash, execution profile and build/data identities, separate submitted
and actual prepared execution spec hashes, and `input_authority: registry_snapshot`.
Report construction/retry regenerates it too. Replacement uses private temporary
files, file sync, atomic file replacement and directory sync; original game
bundles and registry job/control state remain unchanged. Cancellation is checked
around publication; current serialization/sync/OS calls remain synchronous.

This derived file is never consulted to authorize resume/adoption/restore. Missing
or edited metadata cannot replace the registry snapshot. Existing historical
runs are not eagerly rewritten at startup. A pre-admission publication failure
prevents that execution attempt; service failure handling remains recoverable.
A report-time publication failure becomes report failure while preserving games.
Standalone input exports use a distinct `kiln-input-export/1` manifest with the
same filename inside their own destination. Automatic run-local input-file
materialization and linked parent metadata remain future work.

## Input-export destination separation

Input exports reject the source workspace's reserved `.kiln` / `runs` roots and
their descendants. On Unix, ancestor device/inode checks also recognize aliases
of existing protected directories, including case aliases; a new reserved-name
root is rejected before creation. This prevents adding export files to original
bundle inventories or service metadata. Other new project/external directories
remain valid destinations. The output parent is canonicalized before this check;
no source evidence or registry files are written by export.

## Frozen input/profile integrity before preparation

`InputSnapshot::check_job_controlled` recomputes the compact JSON input/profile
hash and checks frozen engine/data identity and planned-game count against the
saved job. Managed execution, explicit resume identity/preparation, report retry
and frozen-input export call it before preparing from saved inputs. A mismatch
is `artifact_corrupt`, not a request to normalize/repair/reinterpret the frozen
run. No policy or original-game publication occurs for that attempt. Existing
service execution/report failure handling preserves prior committed originals;
local pre-admission failures can leave queued intent available for diagnosis.
Hashing is buffered/cooperatively cancellable; the check is internal consistency,
not protection against an owner deliberately rewriting both inputs and metadata.
Read-only report/index paths retain their existing separate validation contracts.

## Bounded service error messages

New Unix service command/forwarded runtime errors and final protocol failure
messages cap `message` at 8192 UTF-8 bytes with a visible truncation suffix. The
message's code, retryability, field path and revision metadata are preserved.
This also bounds messages retained by preparation/replay operation records and
forwarded execution failures. It does not alter original decision/event/error
files, report source records or historical registry acknowledgements. Actual
validation/formatting can still allocate its source error before the presentation
boundary; this is a retained-message limit, not a total diagnostic/RSS guarantee.

## Byte-aware indexed game/log pages

`games.list` and `logs.page` treat page_size as an upper bound. They retain at most
4 MiB of stored row JSON plus sort keys, returning fewer rows and a continuation
cursor when the byte budget fills. Full matching_total counts are unchanged.
SQLite lookahead text is borrowed before deciding to copy it into Rust; only a
tiny cursor-builder sentinel is retained for an additional row. Decoding polls
cancellation per returned row. A single row over the budget returns resource_limit
instead of being skipped. Indexed sort keys over 128 bytes are corrupt; incoming
cursors over 4096 bytes expire. Originals, source counts, filters and order remain
unchanged. A page may end before the requested count and still have more rows;
clients must follow next_cursor until absent. The source row, SQLite caches,
decoded DTO and final frame buffer remain separate memory costs. This is not a
hard SQLite/RSS guarantee or measured query-latency result.

## Byte-aware job-list pages

`jobs.list` shares the 4 MiB raw JSON/key selection bound with game/log pages.
page_size remains a maximum (1–500); follow next_cursor even after a short page.
The page retains only bounded raw rows before decoding, and verifies each job's
run ID matches its stored ordering key. Numeric revision/transition-identity
cursor binding is unchanged. Oversized individual rows return resource_limit;
historical job/acknowledgement bytes are not truncated or rewritten. Subscription
snapshots retain their existing paged job cursor contract. The shared selector
reports malformed stored key/text as artifact_corrupt and does not suggest
rebuilding authoritative registry metadata.

## Existing-workspace opening and bounded identity files

`Workspace::open_existing` requires an existing root, metadata directory and
workspace config; it retains exclusive owner/init locking and never initializes
a missing identity. Local input export and resume use it. Init/new synchronous
run keep their existing initialization behavior. Concurrent metadata creation is
rechecked under the same init/owner-lock flow; a symlink/non-directory `.kiln`
is rejected before permission changes or private writes.

Workspace config reads require a regular file of at most 4096 bytes, with a
bounded growth-detecting read. Unix config/lock opens use O_NOFOLLOW/O_NONBLOCK;
locks must be regular files, with new lock files created at mode 0600. Root path
aliases still canonicalize to the same workspace. This preserves the owner-trusted
filesystem boundary; it is not an openat-based defense against a malicious owner
concurrently replacing every parent directory. Native/process/concurrency and
failure acceptance remain pending.


### Decision-kind report fold (2026-11-05)

Managed report assembly folds decision-kind counters per configuration before
releasing repeated maps from calculation copies. Counts include capped games;
original per-game maps remain in saved evidence. Missing maps are empty,
ordered keys and integer totals are preserved, overflow is an explicit error,
and cancellation is polled while folding. The existing decisions-per-game
distribution still uses the configuration records. ConfigurationSummaries
separates an absent fold from an explicitly empty fold; callers must not pass
precomputed decision counts for disabled decision metrics. This reduces repeated
map retention without establishing a hard report RSS bound.


### Managed CLI diagnostics and startup files (2026-11-06)

Managed workspace/service/jobs/sim-submit commands with `--json` emit final
operation failures as one JSON stderr line with protocol and typed error; exit
status 2 and successful stdout payloads are unchanged. Preserve error code,
retryable, field_path and current_revision. Unicode messages are bounded to
8 KiB and visibly marked when truncated. Command-line parse failures retain
Clap diagnostics; progress may precede the final JSON line. Untyped failures
are conservatively Internal except explicit I/O classifications. Clients must
not infer a protocol error code by matching human message text.

Explicit and automatic startup create final metadata directories at 0700,
reject metadata aliases before changing target permissions, and append 0600
regular diagnostic logs with final-component no-follow/nonblocking opens.
Descriptor/identity reads are bounded (64 KiB / 4 KiB), owned regular files,
and reject final symlinks; identity format and UUID are strict. Existing
identity file modes are accepted inside a private metadata parent. This does
not promise openat confinement against same-owner directory replacement.
Immediate restart retries only WorkspaceBusy during the short discovery/lock
teardown overlap, within the existing bounded startup deadline.

## Implemented owner desktop adapters — 2026-11-06

The Tauri host forwards typed workspace commands to the independent Unix service;
it does not own a Game, simulation worker, SQLite connection or provider account.
Workspace selection generations invalidate old renderer responses. The trusted
launcher supplies the engine executable; the renderer supplies only the selected
workspace/card-data paths. No shell/filesystem plugin is enabled.

Owner local play and domain tools use the generated `workspace/sessions.rs` and
`workspace/tools.rs` DTOs. Their preview methods are described in
[[Workbench Play Sessions]]; they do not replace the proposed seat-scoped remote
protocol. `tools.inspect` runs bounded card/scenario/policy/reference/data work on
the owner worker. Published playbooks are content-addressed, private and immutable.

Native `live_start/live_poll/live_stop` own a dedicated validated LogSubscription.
They accept the selected generation and game identity; configuration-label IDs
come from the shared pure protocol helper. One selection is active per desktop
host. The native pull buffer is capped at 256 notifications/512 KiB; overflow or
sequence/transport failure invalidates and discards the provisional view. A slow
window never backpressures the engine through this adapter. The renderer polls
at most 10 times/second, retains at most 500 rows/1 MiB, and labels omitted rows.
Pausing display still drains notifications and does not pause the simulation.
Full committed history remains available through normal paged log queries.

The stdio desktop adapter exercises these same native operations for local
verification; it is not a shipped network endpoint. Live/owner data must not be
forwarded to friends or external untrusted participants.

## Owner log-step filter extension — 2026-11-08

`logs.page` accepts optional `step: string | null`. Missing/null means unfiltered;
None is omitted from request serialization and cursor hashing. A non-null value
is an exact stored `LogRowView.step` match, bounded to 256 UTF-8 bytes like other
text filters. It combines with category/kind/search/turn bounds and is included
in the cursor's filter identity. Changed-step cursor reuse expires. No log row
format, original evidence, index schema or viewer authorization changes.

Use only when `logs.page:step_filter` is advertised. GUI and CLI gate this field;
legacy unfiltered callers continue to work. Example engine values: `Upkeep`,
`PrecombatMain`, `DeclareAttackers`; capture can also contain `setup`. Human labels
must not be sent in place of the recorded names. The query worker filters the
already indexed JSON row under the existing cancellation/deadline limits. This
is not a new per-step performance-index or remote seat projection guarantee.


## Exact original game lookup — 2026-11-08

`games.get` accepts `{game: {run_id, config_id, game_index}, viewer:
"workspace_owner"}` and returns a `GameRowView`. `game_index` is an exact decimal
u64 string. The strict request has no cursor, seat override or policy argument.
The service advertises `games.get`; clients must gate direct game links on it.
An older service can still show its `games.list` table. Do not stop active jobs
to upgrade a service solely for links.

The cancellable analysis worker reads the authoritative registry commit for the
key and uses the indexed primary key `(run, config, gameidx)`. Missing commits
are `NOT_FOUND`; a committed row awaiting indexing is retryable `RESOURCE_LIMIT`
and may use `indexes.ensure`. The service schedules its usual bounded index
catch-up. Cached commit-hash/key mismatch or malformed JSON is `ARTIFACT_CORRUPT`.
A raw row over 4 MiB is `RESOURCE_LIMIT`, checked before copying its JSON into
Rust. Existing response-frame limits apply too. The method checks cancellation
before/after the read, shares the two-query worker admission limit, and participates
in safe read reconnect/disconnect cancellation. It does not replay, invoke a
policy/model, mutate originals or scan preceding pages. It is an owner-local
method, not a seat-safe remote API.


## Durable owner artifact exports — 2026-11-08

The implemented `artifacts.export` request is owner-local and capability-gated by
`artifacts.export:owner_originals`. It has no renderer-supplied source pathname.
Its strict request body is:

```json
{
  "selection": {"kind":"run","run_id":"RUN_UUID"},
  "viewer":"workspace_owner",
  "expected_revision":"17",
  "include_inputs":true,
  "include_reports":true,
  "destination":"/absolute/existing-parent/NEW_DIRECTORY",
  "idempotency_key":"stable-owner-export-key"
}
```

`selection` is either the run object above or
`{"kind":"game","game":{"run_id":"RUN_UUID","config_id":"CONFIG_UUID","game_index":"0"}}`.
Game exports cannot include whole-run reports. Run scope includes every
configuration and every original committed at acceptance. Game scope includes
its complete original bundle. These are full original exports; current table or
log filters do not narrow them. Filtered/public/seat exports are not implemented.

The service first resolves a prior matching caller/key request. Same body returns
the same operation, including after source revisions or service epochs change;
a different body is `IDEMPOTENCY_CONFLICT`. New acceptance checks the reviewed
revision and pins job metadata plus the global committed-ledger rowid high-water
mark in one registry read transaction. The worker pages only the selected run's
finite prefix (128 ledger rows per page). Admission performs no full-run count;
the worker checks the final count against the pinned job. A game must already be
committed within that high-water mark. Future commits never enter this export.

The durable operation response has `kind:"artifact_export"`, operation ID,
`running|complete|failed`, source job, selection/scope/options, canonical destination,
exact decimal-string files/bytes/games, cancellation flag, optional result and
structured error. `operations.get` and `operations.cancel` work for these durable
IDs after reconnect/restart. Cancellation requests are durable before the worker
flag is set and are preserved across concurrent progress updates. A cancellation
acknowledges the request; publication already completed can still win the race.
Closing a GUI/MCP connection does not cancel its export or any simulation.

### Journal and worker ownership

`.kiln/exports.sqlite` is a separate version-1 WAL/FULL journal. It retains the
caller/key/body digest, original request, pinned snapshot and current operation.
An indexed unique running status enforces one active export per workspace. The
service actor owns admission/cancellation; a dedicated blocking worker owns the
copy. It does not take simulation CPU slots or enter a game/policy loop. Service
shutdown requests cancellation and waits for its worker to exit.

A request may export a running/paused/failed/cancelled run's already committed
originals without reports. Reports require run scope, `complete` state and a ready
saved report. The worker obtains the run's shared execution lock (cancellable
25 ms waits, at most two seconds), checks the pinned revision and validates the
saved report before copying it. The service rejects new report rebuild requests
while such an export is running; same-key report acknowledgements still recover.
The frozen-input exporter reads only the registry snapshot, retaining exact seeds
and portable deck/playbook binding rules. No installed engine/data match is
required merely to copy verified old originals; continuation/replay retain their
own matching-build requirements.

### Output layout and integrity

```text
NEW_DIRECTORY/
  export-operation.json       private operation-ID ownership marker
  job.json                    reviewed job snapshot
  games/CONFIG_UUID/INDEX/    byte-identical original bundle, including commit.json
  inputs/                    optional portable kiln-input-export/1 files
  reports/                   optional saved reports and result tables
  inventory.jsonl            one relative file path + FileDigest per copied file
  export.json                kiln-artifact-export/1 completion marker, published last
```

Reports include `report.json`, `report.md`, `games.jsonl`, `run.json` and
`spec.resolved.yaml`; `games.csv` and `workspace-run.json` are copied when present.
Inputs retain their own `workspace-run.json` manifest under `inputs/`. Original
bundles retain source workspace/configuration identity; copied paths do not make
them a new workspace or a restored run. Detailed and compact retention are copied
as recorded. There is no regeneration of missing events or new provider call.

Each inventory line is
`{"path":"relative/posix/name","digest":{"bytes":"123","sha256":"HEX"}}`.
The completion manifest contains the operation/workspace IDs, owner viewer,
selection, source job, inclusion options, warnings and result. The result gives
`manifest:"export.json"`, inventory SHA-256 and byte length, and payload file/byte/
game counts. Counts exclude the inventory and publication markers. The generated
manifest schema is `schemas/workspace/artifact-export.schema.json`; original
bundle/replay/spec/report schemas retain their existing formats.

The copier uses a 64 KiB buffer, cancellation checks per chunk, periodic progress
and destination reserve checks. A single copied file is limited to 64 GiB, total
payload to 1 TiB, inventory rows to 4096 bytes and the completion manifest to
16 MiB. Exceeding a limit is an explicit resource failure. The existing per-game
verification metadata/records are additional memory costs; this is not a total
RSS/throughput acceptance claim. Original bundle inventory/digests are verified
before copy and each copied original file is hashed again against its committed
digest. Derived/frozen-input files also receive recorded copy digests. This
currently reads originals twice; no new throughput result is claimed.

The parent must exist. Destination paths are canonicalized, source managed
`.kiln`/`runs` trees and aliases are rejected, and an exclusive new directory is
reserved. Existing destinations are never merged/replaced. Unix directories are
0700 and copied files 0600. Source leaves are opened without following symlinks;
bundle inventories and generated output paths control nested names. Files and
directory entries are synced, a prepared result is durably stored, then a synced
temporary completion manifest is published without replacing a name.

On ordinary cancellation/failure, cleanup removes only the invocation's logged
files and empty directories; unrelated files are retained. Abrupt interruption
may leave partial output. Restart recovers success only from a durable prepared
result plus the exact published completion manifest and matching inventory byte
length; otherwise it records an interrupted failure and preserves the partial
destination. A new export requires a new key/directory. Recovery is receipt
reconciliation, not a full post-publication bit-rot audit: it does not rehash every
copied file at service startup. Inventory checksums allow a separate full audit.
Exports are not authenticated remote invitations, signed archives, workspace
backup/restore, import, or a substitute for separately backing up control journals.

### Terminal entry point

```sh
kiln jobs export RUN_UUID --workspace /ABS/WORKSPACE \
  --expected-revision 17 --request-id stable-owner-export-key \
  --output /ABS/NEW_DIRECTORY --reports --json
kiln jobs operation OPERATION_UUID --workspace /ABS/WORKSPACE --json
kiln jobs cancel-operation OPERATION_UUID --workspace /ABS/WORKSPACE --json
```

The CLI includes frozen inputs by default (`--without-inputs` opts out); reports
are explicit. Add `--config-id CONFIG_UUID --game-index 0` for game scope and omit
`--reports`. The CLI and managed MCP use the same service journal/capabilities.
No account authentication, model usage or API fallback is added by export.


## Owner choice presentation capability — 2026-11-08

`sessions.options:presentation_v1` adds optional context/presentation response
fields and optional `group` / `reference` request filters to owner local play.
For example, after reading the current authorized decision, request the same
session/revision/assignment/decision envelope with:

```json
{"group":"cast","reference":{"kind":"object","object_ref":"#7g2"}}
```

These fields narrow actual original options and never name a new action. The
returned `LegalOption.index` is still the sole engine option index to submit in
`sessions.mutate`'s existing `choose` input. Clearing filters restores the original
list. Legacy absent filters stay omitted on serialization; old services must not
receive the new fields. Current GUI controls are capability-gated.

The generated session schemas define stable v1 group/reference identities,
`PlayDecisionContext`, `PlayOptionPresentation`, contribution arrays and complete
payment plans. Context is optional/boxed internally to avoid inflating every
native response enum; JSON is an ordinary optional object. Response metadata is
not authorization. Current session/assignment/revision/decision checks run first.
No-seat and non-decider views have no private context. Library identities are
omitted from references; offered card names remain available only to the authorized
decider. Stack references match the revision/top-first occurrence in the board,
including distinct occurrences of identical abilities. Group/reference filtering
keeps the existing 10,000-scan/100-result bound, original offsets and unfiltered
total. Exact numeric values and loop counts remain decimal strings.

See [[Workbench Play Sessions#Structured choice presentation — 2026-11-08]] for
all decision categories, visibility, 16-source payment preview bound, native mana/
hand accessors, UI lifecycle ownership and remaining acceptance. Session mutation,
idempotency, journaling and billing behavior are unchanged; no policy/model runs
as a consequence of these read methods.


## Friend credential foundation is separate from owner RPC — 2026-11-08

Strict `FriendMutationParams`/`FriendMutationReceipt` schemas are generated for
the unexposed friend foundation. They are not `Request` variants and no owner
service capability advertises them. The owner decoder rejects `friends.mutate`.
The runtime accepts only a server-created `FriendPrincipal`, rechecks membership
and assignment immediately before the mutation, derives the seat internally,
and returns only session ID, revision, state and choice offset. The only inputs
are original-index choose and own-seat concession. All owner job/export/trace,
policy automation, handoff, pause/end and arbitrary viewer operations remain
outside this boundary. Do not wrap the owner `Request` enum as a friend protocol.

See [[Workbench Play Sessions#Durable friend credentials foundation — 2026-11-08]]
for credential formats, IMMEDIATE join transaction, admission bounds, lost-reply
recovery, host-clock expiry, revocation and the ordered projection/lobby/TLS/client
integration gates. No friend network delivery is claimed by defining payloads.


## Friend live-view payloads — 2026-11-08

The unexposed friend library now has strict view/options request payloads and
explicitly projected response payloads. Schemas are `friend-view-request`,
`friend-view`, `friend-options-request`, `friend-options` under the workspace
schema artifact directory, with corresponding generated TypeScript. These are
not owner `Request` variants, Hello capabilities or enabled network methods.
The owner decoder rejects `friends.view` and `friends.options`.

Neither request can select a viewer/seat/assignment. `view_friend` and
`options_friend` derive those from a revalidated `FriendPrincipal`. Viewer-specific
HMAC handles map authorized generation-aware objects/current stack occurrences;
raw native IDs and other-viewer handles cannot be used as filters. Friend output
contains no owner setup/source/deck metadata or raw event/history payload. It is
not obtained by redacting an owner response. No reconnect/render/filter consumes
a native choice, and completion does not reveal private hands.

See [[Workbench Play Sessions#Participant and public live views — 2026-11-08]]
for exact fields, visibility/known-top rules, reference-key persistence, bounds,
identity remapping, native label redaction and the remaining temporal log/lobby/
TLS/client/cross-device gates. Do not forward raw host I/O/SQL diagnostics to a
future peer. There is no current network dispatcher for any of these payloads.


## Durable projected session logs — 2026-11-09

`FriendLogsParams`/`FriendLogsPage` are strict generated library payloads for
`Sessions::logs_friend`. They are not owner `Request` variants or enabled network
methods; the owner decoder rejects `friends.logs`. The session actor now durably
publishes setup and per-input audience rows atomically with accepted-input
completion. Query scope is derived from revalidated membership, with a private
join floor, HMAC-bound finite snapshot cursor, 512 KiB page and bounded indexed
scan. Raw events, owner trace/setup, other audience text and raw replay cursors
are outside the returned DTO. Search is literal, Unicode-lowercased and occurs
only after selecting and validating the authorized row.

The owner capability `sessions.view:temporal_events_v1` advertises the implemented
local event preview: additive optional `SessionView.event_log_error`, up to 100
stored seat events within a 256 KiB preview budget, and preserved board/choices
when history is unavailable. Concealed views have no events/log error. This is
owner seat analysis, not a friend log method or participant history permission.

See [[Workbench Play Sessions#Durable audience logs and local event preview — 2026-11-09]]
for tables/checksums, original-choice recovery, join-floor/epoch/cursor semantics,
all bounds, persistent projection failure and precise GUI/remaining release gates.


## Friend lobby library boundary — 2026-11-09

Strict `FriendHostParams`, `FriendReadyParams` and `FriendLobbyView` have generated
schemas/TypeScript but no workspace method or Hello capability. Host commands are
owner-only; the future friend dispatcher must use server-held `FriendConnection`
handles and the `*_connected_friend` methods for every projected request. It must
serialize these requests on the session worker and schedule validated heartbeats.
Read [[Workbench Play Sessions#Host lobby and connection lifecycle foundation — 2026-11-09]]
for readiness, lifetime/admission bounds, restart and original-input recovery.
Do not publish a remote endpoint by forwarding arbitrary owner Requests.


## Local owner lobby methods — 2026-11-09

The owner Unix service now registers `sessions.lobby.host` (`FriendHostParams`) and
`sessions.lobby.view` (`FriendViewParams`), returning `FriendLobbyView`, gated by
`sessions.lobby.host:local_owner` and `sessions.lobby.view:local_owner`. These
supersede the earlier library-only checkpoint. No friend method/listener is enabled.
The generated owner request schema, desktop command types and managed MCP schema
include these methods. Host idempotency uses the same stable service owner identity.

`sessions.admission:nonblocking_fifo_v1` identifies immediate play CPU admission:
retryable RESOURCE_LIMIT is returned before dispatch when capacity is unavailable
or another FIFO request is ahead. Retain the original body/key and use bounded
backoff; there is no policy execution or billing fallback. A prior uncertain attempt
still requires its original key. Friend heartbeat/control dispatch remains a
separate integration gate; see [[Workbench Play Sessions#Owner lobby service integration — 2026-11-09]].


## Independent friend connection controls — 2026-11-09

A separate typed service worker now receives heartbeat/disconnect commands tied to
server-held opaque `FriendConnection` Arcs. Its queue is bounded at 64 calls and
requires no native CPU lease. Read-only metadata authentication handles prepared
handoffs without reconstructing or mutating a Game. Actor drop invalidates controls.
It has no JSON decoder, socket listener or owner/friend method registration. All
join/reconnect/game projection/input operations must still use the original actor.
See [[Workbench Play Sessions#Independent heartbeat/disconnect control worker — 2026-11-09]]
for snapshot authorization, lock/lifetime bounds and remaining transport gates.


## Typed friend data gateway — 2026-11-09

The service now has a native-only `FriendClient`/`FriendCommand` gateway sharing
the existing play actor. It accepts Join/Reconnect and connection-bound friend DTO
operations; it cannot carry an owner workspace Request. Actor and control-worker
lifecycle gate admission, and an RAII queue guard accounts for both owner and guest
calls. Live friend leases and queued play requests now prevent idle shutdown.
There is still no friend JSON decoder/listener or Hello capability. Future wire
code must construct scoped commands with the socket's own server-held connection
and encode only authorized DTOs, never the opaque native handle. Read
[[Workbench Play Sessions#Shared native friend data dispatcher — 2026-11-09]].
