---
type: research
status: reviewed-current-screen-matrix
updated: 2026-11-09
---

# Workbench GUI QA

## Subsequent replay navigation implementation

The replay now includes Play/Pause, selectable speed, hidden-window pause,
late-seek cancellation and indexed global-turn navigation. These controls were
added after Terminal-03; that screenshot matrix remains evidence for its baseline
screens and does not verify these additions. The updated `desktop.cjs` captures
paused playback and exercises turn navigation in its next renderer run. The expanded real-service DOM workflow passes 57 groups with zero DOM errors,
including playback races, speed changes and turn lookup. A new agent-session
Chromium launch still failed before rendering with bootstrap error 141. Native
VoiceOver/zoom and the remaining feature gates stay open. Step-specific
first-decision navigation was subsequently implemented and passes the 60-group
DOM/service workflow; its new controls still need a screenshot pass.

## Final verification — Terminal run 03

`/private/tmp/kiln-visual-terminal-03` passed with **96 screenshots, 24 screen
states, zero browser errors, zero document-width overflows and zero unlabelled
form controls**. [Renderer result](benchmarks/2026-11-07-terminal-final-renderer.json)
· [Layout probes](benchmarks/2026-11-07-terminal-final-layouts.json).

Opened 11 final screenshots to verify the changed areas: desktop experiment
editor, compact command menu, compact settings, desktop report, desktop replay,
desktop revealed play, desktop card statistics, desktop pilot statistics,
desktop play setup, dark terminal-agent setup and compact exports. Together with
the preceding 29-image review covering all 24 screen states, this verifies the
identified layout corrections in the captured workflows:

- The desktop editor's focused turn-limit input is unobscured and actions follow
  the resource section.
- Compact navigation and run tabs wrap; Workspace settings and Inputs & export
  are fully visible.
- The command dialog bottom fits within the 500 px viewport. Remaining commands
  are inside its scroll area; DOM keyboard containment was tested separately.
- Two-seat player panels fill the board width; empty battlefield copy spans it.
- Standalone actions and following headings/supporting text have separation.
- Reports include their rendered chart, play setup includes the selected run,
  and card/pilot screens no longer show transient false empty/configuration
  messages in these captures.
- Resetting capture scroll removed the displaced sidebar/skip-link artifacts.

No further code changes were made for that targeted correction pass after its
final screenshots. Subsequent replay work is recorded above. This does **not** close the feature gaps in
the table below or certify native VoiceOver, actual 200% browser zoom, every
chart/overlay/exceptional state, populated combat visuals or a complete played
game. Those remain separate acceptance work; a screenshot matrix is not proof
that the full M14 roadmap ships.


## Successful screenshot review and corrections

The second user-launched run, `/private/tmp/kiln-visual-terminal-02`, **passed**:
96 actual Chromium screenshots covering 24 screen states in four configurations,
zero browser errors, no document-width overflow and no unlabelled form controls.
[Renderer result](benchmarks/2026-11-07-terminal-renderer.json) ·
[Layout manifest](benchmarks/2026-11-07-terminal-layouts.json).

Opened and visually reviewed 29 images, covering every one of the 24 captured
screen states with selected desktop/compact/dark variants. This is a real pixel
review, not a claim that every variant or every possible interaction state was
inspected. Baseline typography, panel alignment, contrast by visual inspection,
readable form labels, dark surfaces and exact-identity wrapping looked coherent.

The images exposed these additional issues, corrected in source after capture:

- Desktop experiment action bar covered part of a focused input. Made it flow
  normally after the editor at all widths.
- Compact navigation and tabs clipped the active destination. They now wrap,
  keeping every destination visible without horizontal navigation scrolling.
- At 640×500 the command menu's maximum height ignored its top offset. Its height
  now subtracts both overlay padding and the top offset from the viewport.
- Two-seat boards reserved four columns, leaving half the board empty. Player
  summaries now fit the actual seat count; empty battlefield text spans the grid.
- Several standalone actions touched the next heading or supporting text. Added
  spacing at those direct sibling boundaries.
- Card statistics briefly claimed no configuration was selected while `base`
  was visibly selected. Card/pilot fetches now expose explicit loading states.

Capture corrections: wait for the report chart, card/pilot loading completion and
play setup readiness; reset document/editor scroll and wait two frames after
viewport changes. Previous full-page captures included displaced sticky/fixed
content when an interaction had scrolled down, and several first-width images
caught data mid-load. These are preserved as evidence, not silently replaced.

The new changes pass Svelte checks (zero errors/warnings), frontend/native release builds, and 48 real-service DOM workflow groups including delayed card/pilot loading. [Result](benchmarks/2026-11-07-screenshot-fixes-dom.json). At that point they awaited screenshot verification; the final run 03 above now verifies the targeted corrections. Native VoiceOver, real browser zoom,
full-game play, populated combat visuals, all chart types, expanded zones,
inspector overlays and remaining roadmap features still need acceptance.


## Terminal rendering follow-up

A user-launched Terminal run successfully rendered 12 screenshots in
`/private/tmp/kiln-visual-terminal-01` (welcome, empty runs, command menu across
four configurations). All 12 layout probes report no document-width overflow
and no unlabelled inputs. The desktop welcome, 800 px dark runs and 640 px
command-menu screenshots were opened and inspected. This establishes working
browser rendering from the normal login session, not full GUI acceptance.

The workflow then stopped at an overly strict `getByLabel('Name', {exact:true})`:
the label includes naming guidance. The harness now matches that actual label
and retains `failure-screen.png` plus `failure-page.html` on interaction errors.
Modal captures now use viewport screenshots to avoid the misleading undimmed
page region below a fixed backdrop in a full-page capture. Remaining screens
still require a successful rerun and visual inspection. The earlier blocked
status below describes launches from the agent session.


Initial agent-session audit: source/design and real-service interaction checks completed, but visual acceptance was blocked at that point. The successful Terminal screenshot review above supersedes that rendering limitation; feature completeness remains unestablished. Chromium failed macOS bootstrap registration (141), including an unrestricted retry; WebKit aborted with exit 134 and Firefox with SIGABRT. These failures occur before rendering. DOM evidence does not establish layout, paint, zoom or screen-reader usability.

Review criteria: the repository's [screen contracts](../07%20Interfaces/Workbench%20Screens%20and%20Interactions.md), [M14 scope](../09%20Roadmap/Milestones/M14%20Visual%20Workbench.md), and Vercel's [web-design-guidelines skill](https://github.com/vercel-labs/agent-skills/blob/main/skills/web-design-guidelines/SKILL.md) with its [interface review rules](https://github.com/vercel-labs/web-interface-guidelines/blob/main/command.md). The proposed M14 roadmap explicitly separates simulation, local play and friend-play acceptance.

## Corrections made

| Location | Finding and change |
|---|---|
| `ui/src/workbench/style.css:1` | Metadata used 8–11 px text despite the 12 px minimum. Raised small text to 12 px, strengthened input borders and focus outlines, and declared native light/dark color schemes. |
| `ui/src/workbench/style.css:13` | Compact layout began at 800 px instead of below 960 px. Updated breakpoint; added narrow-screen wrapping, shrinkable grid children, long-identity wrapping, scrolling sidebar and non-sticky compact action bar. Actual overflow/zoom still needs graphics verification. |
| `ui/src/workbench/components/BoardCard.svelte:5` | Replay/play omitted damage, attack/block state, different ownership and commander/token identity. Shared text cards now show these authoritative fields, keeping each object ID distinct. |
| `ui/src/workbench/components/BoardZones.svelte:6` | Graveyard/exile/command contents were raw JSON; replay stack was also raw JSON. Added readable, inspectable zone cards and ordered stack entries with targets and ability IDs. |
| `ui/src/workbench/components/GameView.svelte:52` | Player panels omitted poison and mana. Both replay and play now show them, plus in-game/eliminated state. Mana order checked against Rust `ManaType`. |
| `ui/src/workbench/components/Play.svelte:63` | Play cards lacked text inspection. Hand, battlefield and zone cards now open the existing inspector; private-view concealment clears the inspector too. Null power no longer produces a bogus stat line. |
| `ui/src/workbench/components/CardInspector.svelte:8` | Opening inspection left focus behind the panel. Focus now moves to Close; Escape restores the originating card control. Loading/error text has status/alert semantics. |
| `ui/src/workbench/components/RunDetail.svelte` | Added accessible progress name and selected-section state; same selected-section state added to tools. |
| `ui/src/workbench/components/Play.svelte` / `ReferenceComparison.svelte` | Added scroll containers for saved-session/comparison tables and a saved-session empty state. |

## Feature coverage and remaining gaps

“Present” below means source inspection and relevant DOM/real-service checks, not full visual acceptance.

| Surface | Present | Remaining acceptance or feature gap |
|---|---|---|
| Workspace/welcome/settings | Directory/database entry, autostart, reconnect, exact identities, capabilities | Native chooser affordances; actual disconnect/zoom/screen-reader walkthrough |
| Shell/navigation | All current destinations, command search, keyboard containment, focus restoration, skip link | `Workbench.svelte:54`: navigation is component state, not stable routes; deep links and full Back/scroll restoration missing |
| Deck library | Text/file import, immutable local versions, search, preparation, reuse | Rich coverage/legality/card breakdown, workspace-service persistence, unsaved deck-draft retention |
| Experiment editor | Four modes, exact seeds, raw/form round trips, drafts, validation, frozen submission and lost-reply recovery | `ExperimentBuilder.svelte:130`: additional seats, per-deck pilots, multiple variants and advanced settings still require raw input; errors are predominantly summaries |
| Run queue/detail | Filters, server paging, pause/resume/cancel, reports, original games, charts with exact tables, provenance and live activity | Broader native lifecycle/load acceptance; historical run import and full artifact UI |
| Reports/reference | Counts, denominators, exclusions, intervals, contributing-game links, explicit reference mapping | Full report export; run comparisons beyond available chart projections; native chart readability |
| Replay/log | Original setup/previous/next/end/boundary seeks; paged search/category filters; zone/stack presentation | New playback/turn/step controls need pixel review; richer actor filters and related-object highlighting; board/log/table layout modes |
| Local play | Human/Rust/external controllers, authoritative options, explicit automation, hot-seat concealment, durable receipts, pause/concession/end | Specialized casting/payment/target/ordering controls; complete native game walkthrough; standalone per-seat setup rather than frozen-run setup |
| Judge | Scenario source, command sequence, branch/back analysis, immutable source versions | `Tools.svelte:30`: structured board preview and branch-from-recorded-boundary workflow remain missing |
| Playbooks | Compilation, immutable publication, explicit validation limits, dry-run experiment setup | Rich recipe editing and runtime diagnostics presentation |
| Installed data | Hashes, coverage counts, pinned identity and consumer guidance | Fetch/build progress and graphical data-update workflow |
| Terminal agents | Workspace-specific MCP config, copy controls, truthful external account boundary | End-to-end external-client walkthrough; no embedded terminal or verified entitlement display |
| Exports | Job metadata, displayed report/log/trace pages, reference/source exports | `RunDetail.svelte:93`: full scoped history/reproduction exports remain absent; frozen inputs use an exclusive CLI command |
| Friends | Clearly scoped as local owner analysis | Authenticated LAN transport, invitations, seat authorization, reconnect and remote privacy remain unimplemented; not a release-ready friend GUI |

No simulated controls were added to imply the remaining backend capabilities exist. The lab is a separate synthetic benchmark, not the production GUI; its native performance gates remain unchanged.

## Verification

- `npm run check --prefix ui`: zero errors/warnings.
- `npm run build --prefix ui`: passed.
- `cargo build --offline --release --manifest-path ui/desktop/Cargo.toml`: passed; rebuilt standalone host with updated frontend assets.
- `node tools/workbench-smoke/board.cjs`: passed populated combat/ownership/counter cards, stack targets, zone emptiness and inspection callbacks.
- `node tools/workbench-smoke/dom.cjs /private/tmp/kiln-design-dom-unrestricted-20261107`: **47 workflow groups passed**, zero DOM errors, using the actual Rust bridge/service. Includes new readable-zone/resource checks and inspector focus/Escape recovery. [Retained summary](benchmarks/2026-11-07-design-dom.json).
- Initial sandbox DOM attempt could not start the local service; unrestricted execution succeeded. No provider calls were made.
- Chromium/WebKit/Firefox graphical launches failed before page creation. No screenshot, layout, contrast-on-rendered-content, 200% browser zoom, native screen-reader or performance pass is claimed.

## Completing graphical acceptance

The expanded `tools/workbench-smoke/desktop.cjs` captures current primary screens, run subsections and tools at 1440×1000 light, 800×600 light/dark and 640×500 light, with page-overflow/unlabelled-field checks and a `layouts.json` manifest. The 640 px case is a compact reflow probe, not proof of native 200% zoom. Browser selection is available through `KILN_BROWSER=chromium|webkit|firefox`. The expanded path is syntax-checked but unexecuted because browsers cannot launch here.

Run from a graphical login session after building assets:

```sh
node tools/workbench-smoke/desktop.cjs /private/tmp/kiln-visual-NEW
```

Inspect those screenshots, then exercise actual 200% zoom, keyboard-only experiment creation, card/choice navigation, VoiceOver, a complete local game and closing/reopening during an active job in the native app. Record failures before treating this as visual sign-off. The existing app bundles are not repackaged by this audit; the standalone desktop executable is rebuilt separately.


## Navigation checkpoint — 2026-11-08

The new `navigation.ts` router passed 13 JSDOM parsing/history groups and the
expanded actual Svelte/Rust IPC workflow passed 69 groups with zero DOM errors.
Runs Refresh retains its node, label, busy behavior and focus across quiet polls;
manual refresh joins an active request. Route checks cover exact choice restoration,
page-two cursors, scroll state, copy/open links, wrong workspace rejection, delayed
responses and concealed play restoration. A replay cancellation/reopen race found
during repeat QA was fixed with bounded retry of explicit temporary contention.
Rust regression: 238 passed, zero failed, three existing ignored entries; local
release service checks: nine passed. `Kiln-navigation.app` passed relocated package
IPC/signature/resource checks. These are structural/behavioral checks. New history/
copy controls have not received a new native graphics, 200% zoom or VoiceOver pass;
prior user-Terminal screenshots remain the visual baseline. Evidence summaries:
`benchmarks/2026-11-08-navigation-*.json`.


## Displayed chart export checkpoint — 2026-11-08

Ten pure serialization/XML checks and the expanded 70-group Svelte/Rust IPC
workflow passed with zero DOM errors. Actual exported Blob contents retain the
real chart's exact 54-game count, source run and frozen build identity. Pure
fixtures cover max-u64 values, CSV multiline/formula text, XML injection, signed
paired intervals, unavailable/null data and the 2,000-mark SVG bound. JSON, CSV
and SVG share the same returned chart snapshot; no policy/model is invoked.
Native download handling and rendered SVG typography have not been verified;
new export button layout/zoom/VoiceOver remains pending. SVG geometry/structure
checks do not establish visual or publication acceptance. Evidence:
`benchmarks/2026-11-08-chart-export-{values-final,dom-final,bundle}.json`.


Final export package: `work/packages/Kiln-chart-exports.app`; ad-hoc signatures,
resource manifest, sibling engine discovery and relocated real IPC/autostart
passed. An attempted `sips` SVG rasterization returned "Cannot extract image"
(error 13) for both the exported sample and a minimal rectangle control SVG.
No raster inspection result is claimed. The earlier login-session browser
captures do not cover the new controls or exported SVG typography.


## Durable original artifact exports — 2026-11-08

The actual Svelte/Rust bridge workflow passed 74 groups, with zero DOM errors,
zero Svelte warnings during the workflow and zero warnings recorded after cleanup.
It performs a complete original-game export, loses the first reply and recovers
that same durable request, then exports all 54 run originals with portable inputs
and saved reports. It hashes every inventory entry and checks exact counts. A
late export reply does not navigate a newer view; a real bulk copy cancellation
publishes no completion manifest and leaves source game counts unchanged.
A repeated-run chart assertion now waits for the final committed chart snapshot
rather than assuming report readiness implies chart response completion. The
closed RunDetail poll also checks destruction before continuing dependent reads.

Rust regression: 241 passed, zero failed, three existing ignored. Both export
fixtures were rerun after the final completion-metadata guard. Release CLI/service
suite: ten groups, including all-file checksum verification and durable same-key
export recovery after actual service restart. Native host tests: two passed.
The export panel has scoped checkbox sizing and long-path/checksum wrapping;
these static changes have not received a new native graphics, 200% zoom or
VoiceOver walkthrough. Power-loss/full-disk/large-inventory/platform acceptance
is still separate. Evidence:
`benchmarks/2026-11-08-artifact-export-{workspace-tests,dom-final,service,bundle,seed}.json`.


The final `work/packages/Kiln-artifact-exports.app` passed signature/resource,
relocated IPC/autostart and explicit `artifacts.export` / owner-original capability
checks. Its newer export panel still has no native visual acceptance claim. The
actual 54-game export's portable `inputs/spec.json` was inspected as raw bytes and
retains seed `18446744073709551615` exactly, without a JavaScript number conversion.


## 2026-11-08 structured play choice follow-up

Final isolated JSDOM/real Rust bridge run:
`/private/tmp/kiln-play-choices-dom-20261108-02` — **80 workflow groups passed**,
zero page errors, zero Svelte warnings. Summary is checked in as
`benchmarks/2026-11-08-play-choices-dom.json`. Existing Runs refresh node/label/
focus stability, joined manual refresh, non-overlapping polling and recovery
checks remain in this pass.

New actual-component/service checks cover explicit choice even when only one
option exists; native group filters preserving original option indices; late
filter replies rejected; hand-card controls focusing matching legal choices
without casting; private presentation removed on concealment; and confirmed
local-owner concession for a non-deciding seat while concealed. Ten separate
presentation fixture groups cover exact signed/u64 values, safe labels, payment
and convoke rendering, disabled pending controls and generic fallback. Rust
coverage includes all 29 native projection variants plus real manual-payment,
visibility, stale-revision and filtering tests. The complete workspace suite
passes 250 tests with three existing ignored; native buffer tests pass two.

These are behavioral/projection checks. No native graphical layout, 200% zoom,
VoiceOver, spatial combat acceptance or every-variant real-game acceptance is
claimed. Prior Terminal-03 screenshots remain the reviewed native baseline;
these new controls need a fresh native visual review. Local owner seat access is
not authenticated friend access. No LAN listener or provider call was introduced.


## 2026-11-08 friend authorization foundation

The unexposed friend credential/seat-mutation library passes the final full Rust
workspace suite: **264 passed, zero failed, three existing ignored**. Summary:
`benchmarks/2026-11-08-friend-credentials-workspace-tests.json`. It includes 13
credential tests and the strict friend payload regression within the 12 workspace
protocol tests. Existing canned-provider tests needed approved permissions to bind
localhost after sandbox runs failed; no real provider calls were made.

Credential fixtures use actual FULL/WAL SQLite connections and synthetic card
data. They exercise simultaneous join admission, exact expiry, lost replies,
restart, raw-secret absence from DB/WAL, revocation, stale cached principals,
handoff even to the same controller kind, wrong seat/workspace/session, protocol
and engine mismatch, prepared-input recovery and non-deciding-seat concession.
A schema test found and fixed Serde unit-variant extra-field acceptance; an empty
struct concession now rejects caller-supplied seat fields. Mutation receipts are
checked for absence of owner setup/source/deck data.

Root warnings-denied Clippy, generated-artifact freshness, format/whitespace and
Svelte check pass. There are no new GUI controls, owner RPCs, advertised friend
capabilities or listener in this checkpoint; the earlier 80-group GUI pass and
local-play package remain earlier evidence. Participant/public projection, lobby
readiness, OS secret storage, TLS framing/pairing/rate limits and actual cross-device
LAN acceptance remain. This is not a completed friend-play or privacy audit.


## 2026-11-08 participant/public projection regression

Final full Rust workspace regression: **280 passed, zero failed, three existing
ignored**. Evidence: `benchmarks/2026-11-08-friend-projection-workspace-tests.json`.
Twelve projection groups include actual native private-library-search, face-down
exile, known library-top permission and three identical stacked ability flows;
real SQLite view/options/reconnect/revocation; original-index reference filtering;
cross-viewer/native/stale-handle rejection; object-generation identity; absent
owner setup/source/deck/event fields; and oversize/corrupt-key failure. Three
native visibility/label tests cover spectator independence from seat-zero search,
hidden/dead label redaction and retained authorized search names. Read-only hash
assertions show these projections do not advance game state. Existing credential
and strict payload tests remain part of the full suite. No real providers called.

The rebuilt debug engine passes the full **80 actual Svelte/Rust bridge workflow
groups** in `/private/tmp/kiln-friend-projection-dom-20261108-01`, no page errors or
Svelte warnings including teardown. Checked-in summary:
`benchmarks/2026-11-08-friend-projection-dom.json`. This retains Runs refresh
stability and local play/report/navigation/replay/export behavior. It is an owner
GUI regression, not a friend GUI or native graphics measurement. Root warnings-
denied Clippy, generated-artifact freshness, format/whitespace and Svelte check pass.

Friend DTOs remain an unexposed Rust boundary with no network dispatcher, lobby or
new GUI controls. No all-card/format historical privacy certification, temporal
projected logs, TLS delivery, client OS keychain integration or cross-device LAN
claim is made. Those gates, plus native visual/accessibility acceptance, remain.


## 2026-11-08 native event-time capture regression

Full workspace: **292 passed, zero failed, three existing ignored**. Final twelve
capture tests and all-target warnings-denied Clippy also cover making all-audience
host batches non-serializable. Evidence:
`benchmarks/2026-11-08-temporal-capture-workspace-tests.json`. Fixtures cover native
face-down-exile spell resolution, immutable earlier text after later reveal,
pre-detach old-generation visibility, selected/control/shuffle knowledge, setup,
active-source pruning, clone isolation, row/text guards and equality of native
hashes/choices/raw events with and without capture. No real provider calls.

Rebuilt debug engine: **80 actual Svelte/Rust bridge workflow groups** pass in
`/private/tmp/kiln-temporal-capture-dom-20261108-01`, no DOM errors/Svelte warnings
including teardown. Summary: `benchmarks/2026-11-08-temporal-capture-dom.json`.
This retains Runs refresh, owner play, replay/report/navigation and export flows.
Format, schema freshness and whitespace checks pass. It is owner GUI behavioral
evidence; capture is not enabled by ordinary session constructors, and no friend
history screen, durable projected journal/query, listener, native graphical or
cross-device acceptance follows from this run. See the implementation guide's
next integration tasks and capture bounds/failure/index-domain contract.


## 2026-11-09 durable audience logs and Play event preview

Final workspace regression: **303 passed, zero failed, three existing ignored**;
root/native warnings-denied Clippy, two native buffer tests, Svelte check/build,
schema freshness and whitespace checks pass. Journal fixtures cover native hidden
draw text frozen at emission, join floors, snapshot cursors, revoked/stale roles,
crash recovery, corruption and bounded scanning. Seeded large-table fixtures do not
establish native game throughput or RSS. No real providers were called.

The actual Svelte/Rust bridge run passes **82 workflow groups**, no page errors or
Svelte warnings including teardown. New checks inject an isolated SQLite log-head
failure, retain legal choice controls, restore the original head and recover with
Retry events without a mutation. Existing Runs refresh stability checks still pass.
The new `work/packages/Kiln-seat-event-logs.app` passes relocated signatures,
manifest/resources, engine discovery, service autostart and IPC capability checks.
Evidence: `benchmarks/2026-11-09-friend-logs-{workspace-tests,dom,bundle}.json`.
These are behavioral/package checks; native pixels, accessibility/zoom, cross-device
LAN and full privacy/load acceptance remain open. No friend listener/UI is enabled.


## 2026-11-09 opt-in friend lobby lifecycle

Final workspace: **314 passed, zero failed, three existing ignored**. Ten lobby
fixture groups cover explicit readiness/start, pre-start choice/history gating,
replacement handles, stale disconnect, expiry/revocation/spectators, handoff,
restart, bounded connection admission, corrupt/missing head/enrollment records and
lost concession receipt recovery after completion. A strict protocol fixture
rejects client seat selection and accidental owner request registration. Lobby
operations do not advance native hashes/choices. No real providers were called.

The frozen debug engine passes **82 Svelte/Rust bridge workflow groups**, no page
errors or Svelte warnings including teardown. This retains Runs Refresh stability,
local temporal history/error recovery, choices, reports, navigation and exports;
it does not claim a friend UI. Root/native Clippy, two native buffer tests, schema
freshness, Svelte check/build and formatting pass. The latest package is
`work/packages/Kiln-lobby-lifecycle.app`; relocated signature/resource/real IPC
checks pass. Evidence: `benchmarks/2026-11-09-friend-lobby-{workspace-tests,dom,bundle}.json`.
Native pixels/accessibility/performance and LAN cross-device acceptance remain open.


## 2026-11-09 local owner lobby service integration

Full workspace: **319 passed, zero failed, three existing ignored**. New scheduler
and service tests cover immediate admission, no ticket leaks/capacity overrun,
respect for a larger FIFO waiter, retryable busy and nonretryable draining. Strict
protocol coverage registers only local owner lobby methods; friend methods remain
unavailable. Root/native Clippy, two native buffer tests, schema freshness, Svelte
check/build, format and whitespace checks pass. No real providers were called.

The final frozen-engine Svelte/Rust bridge run passes **84 workflow groups**, no
page errors or Svelte warnings including teardown. New actual owner RPC checks
create/read a lobby, reject premature input, explicitly start, recover an exact
start receipt, then abandon without native choices or leaked setup metadata.
Existing Runs Refresh stability, original logs/replay/report and local play tests
remain present. This is not a friend lobby screen or native graphics measurement.

Failed attempts were preserved. Attempt 01 exceeded the existing service-start
deadline. Attempt 02 waited for game 100 when only 61 games had committed; the
fixture now pauses, subscribes to the next uncommitted game and resumes, removing
its throughput assumption. Attempt 03's service log recorded a sandbox Unix socket
Operation not permitted. Attempt 04 ran with local socket permission and passed.
These functional checks do not settle load/startup latency acceptance.

Evidence: `benchmarks/2026-11-09-owner-lobby-{workspace-tests,dom,bundle}.json`.
`work/packages/Kiln-owner-lobby.app` passes relocated signature/resource/autostart
and real IPC checks for the owner lobby, immediate admission and temporal-preview
capabilities. Typed friend control dispatch, LAN/TLS, OS credential storage,
host/join UI, native accessibility/performance and cross-device gates remain open.


## 2026-11-09 independent friend heartbeat/disconnect worker

Full workspace: **331 passed, zero failed, three existing ignored**. Nine new
runtime control groups verify read-only authority, no cache/journal recovery,
prepared handoff/choice distinctions, original choice recovery, revocation and
replacement, expiry/actor drop/restart, WAL writer plus fully reserved CPU budget,
corrupt/missing metadata and cross-workspace denial. Three service groups exercise
the actual typed worker, fully held CPU reservations, bounded queue and worker/
shutdown loss. These fixture reply deadlines are liveness checks, not production
load/latency acceptance. Root/native Clippy, two native buffer tests, schema
freshness, Svelte check and formatting pass. No real providers were called.

The rebuilt engine passes **84 actual Svelte/Rust bridge workflow groups**, no
page errors or Svelte warnings including teardown. Existing Refresh, owner lobby,
local play, temporal logs, original replay/report and export checks remain present.
The native release bridge rebuilt byte-identically to the previous verified bridge.
This owner GUI regression does not claim a friend UI or native graphics coverage.
The new `work/packages/Kiln-friend-controls.app` passes relocated signatures,
resources, service autostart and real IPC checks. Evidence:
`benchmarks/2026-11-09-friend-controls-{workspace-tests,dom,bundle}.json`.

No friend listener/capability is advertised. Serialized join/data dispatch,
listener/control startup/idle integration, TLS pairing, OS credential storage,
host/join screens, full privacy/load and native/cross-device acceptance remain.


## 2026-11-09 shared native friend data dispatcher

Final full workspace: **340 passed, zero failed, three existing ignored**. Seven
new service data groups execute the same processing function as the native worker
with real credentials: join/ready/projected view/options/logs, exact choice retry,
startup/control loss, CPU busy before invite consumption, lost join/reconnect
replacement, bounded queue/RAII cleanup, wrong-session/revoked scope, idle activity
and dequeue-time shutdown. Two runtime groups cover preflight and activity lifetime.
The seeded capacity fixture is not a network load measurement. Root/native Clippy,
two native buffer tests, schema freshness, Svelte check and formatting pass.

The frozen engine passes **84 actual Svelte/Rust bridge workflow groups**, no page
errors or Svelte warnings including teardown. This preserves owner Refresh, local
play/lobby, temporal history, original replay/report/navigation and exports across
the shared queue refactor. **Ten independent service/MCP lifecycle groups** also
pass: racing autostart, detached observations, original data/seek/chart checks,
actual MCP adapter termination with job survival, artifact export/restart recovery,
frozen-input resume and cooperative cancellation. No real providers were called.

`work/packages/Kiln-friend-routing.app` passes relocated signatures/resources,
service autostart and real IPC checks. Evidence:
`benchmarks/2026-11-09-friend-data-{workspace-tests,dom,service,bundle}.json`.
This is native-library guest dispatch plus owner behavioral/package verification;
there is no friend listener, wire decoder, friend GUI, native graphics or
cross-device LAN acceptance claim. Secure listener/client lifecycle, OS secret
storage, host/join UI, full privacy/load and native acceptance remain open.


## Secure LAN host panel — 2026-11-09

Actual loopback TLS and client fixtures: seven groups pass, covering pinned root
and SAN rejection, strict guest envelope/bounds, room scoping, privacy, choice
recovery/reconnect, independent heartbeat and listener lifecycle/root rotation.
Full Rust regression: 352 passed, zero failed, three existing ignored. Separate
native buffer tests: two passed; root/native Clippy and Svelte checks pass.

The real Svelte/native bridge regression now has 88 groups. New coverage drives
remote seat reservation, local ready, disconnected Start gating, a deliberately
lost start reply recovered with the same body/key, full fingerprint/public details,
stale Stop rejection, explicit invitation reveal without storage/trace leakage,
dismissal, listener stop and unchanged native choice count. Failure HTML snapshots
redact invitation fields. The first two attempts exposed test waits that asserted
before navigation or reactive rendering completed; artifacts are retained, and the
successful full rerun makes no native-pixel claim. A final CSS-only pass scopes
checkbox sizing and row wrapping and is rebuilt before final evidence collection.

Evidence files: `2026-11-09-friend-lan-*.json` in `benchmarks/`. Cross-device LAN,
guest Join/play, OS credential storage/background health and native visual,
VoiceOver/zoom/performance remain open. Host identity is temporary and requires
renewed full fingerprint approval after restart. See [[Secure LAN Transport]].


## Native profile storage / corrected engine — 2026-11-10

The current build passes 382 Rust tests (zero failed, three existing ignored),
29 feature-enabled vault/profile groups (28 overlap), all eight real loopback TLS
groups, 88 real Svelte/native-bridge workflows with zero errors/warnings, and ten
independent service/MCP lifecycle groups. Root/all-feature Clippy, format, schema
freshness and Svelte checks pass. Bundle signatures/resources/relocated IPC pass.
The new package is `work/packages/Kiln-native-profiles.app`.

The actual TLS fixture now requires a durable published credential and original
pending request before sending Join/Choose. It reconnects after an uncheckpointed
acknowledgement and recovers exactly one native choice. Native storage fixtures
cover interrupted staging, old-record cleanup, reference CAS/corruption, retained
OS leases across cancellation and Forget tombstones. They do not prove process-
kill/power-loss or native guest UI/background health acceptance.

Research found the bundled SQLite 3.46.0 predates the WAL-reset corruption fix;
Rusqlite 0.41.1 now bundles 3.54.1. The linked library is checked at runtime. An
older stopped QA workspace was copied before opening with the updated service:
two jobs, 24 evidence rows and original artifacts stayed identical, and all source
file hashes stayed unchanged. No provider/simulation was invoked by that check.

A numeric Keychain diagnostic corrected an earlier attribution: the initial
Unavailable probe masked errSecParam (-50) in the generic add request. The adapter
now uses a bound default file Keychain's exclusive add, same-Keychain reads and
scoped deletion with errors preserved. Invalid requests report NativeRequestRejected.
The corrected no-prompt probe returns Locked (-25308); fresh absent-account scoped
delete returns -25300. Real authenticated CRUD remains unpassed. The original
historical failed probe evidence is retained alongside the correction.

Current phase artifacts: `2026-11-10-friend-profiles-*.json` under benchmarks.
Native guest actor/Tauri/Join/play UI, real Keychain permission, native graphics/
VoiceOver/zoom/performance and cross-device/privacy/load gates remain open.
