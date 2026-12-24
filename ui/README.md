# Kiln desktop workbench

Latest design/feature audit: [GUI QA, 2026-11-07](../docs/11%20Research/Workbench%20GUI%20QA%202026-11-07.md).
Board combat details, player resources and readable zones are now exposed in replay
and local play. The audit records remaining feature gaps and blocked visual acceptance.

The default Svelte entry is the real workbench. `desktop/` is a Tauri 2 host;
`native-bench/`, `egui-bench/` and `#lab` are separate synthetic measurement tools.
The Rust engine/service owns all games, workers, storage and model routes.
The renderer receives typed projected DTOs and cannot execute arbitrary shells.

## Build and launch

From the repository root, with installed Node/Rust dependencies and a local card DB:

```sh
npm ci --prefix ui
npm run check --prefix ui
tools/workbench-ui
```

`tools/workbench-ui` builds frontend assets, the release engine and native host,
then launches Kiln. `--no-build` reuses those binaries. `KILN_WORKSPACE` selects
an initial directory and `KILN_CARD_DB` selects existing card data; otherwise the
script locates the checkout's current database. The welcome screen can choose
another workspace/database. Closing the window leaves independent jobs intact.

Native dependencies are locked in each standalone Cargo workspace. Tauri 2.12.5,
tauri-build 2.7.4 and egui/eframe 0.37.0 compile on this macOS arm64 host.
Frontend packages remain exactly pinned in package.json/package-lock.json.
Windows local transport is not implemented; this is a macOS/Linux service preview.
Linux native packaging still requires platform verification.

## Implemented screens

- Open/create workspace, reconnect and exact service identity.
- Deck text import and immutable local versions; engine preparation/coverage.
- Pod, goldfish, paired A/B and opening-hand experiments; raw YAML/JSON; exact
  u64 seeds; frozen review; persisted drafts and uncertain-submission receipts.
- Shared run queue; revision-checked pause/resume/cancel/report controls; saved
  charts/tables, denominators, intervals, exclusions, paged cards/pilots/progress.
- Original game/log pages and setup/previous/next/end saved-choice board replay.
- Bounded provisional live logs for selected in-flight/future games, separate from
  committed history; display pause never pauses the engine.
- Terminal-agent MCP configuration with absolute engine/workspace/database paths.
  Existing subscription/API authentication stays in the official terminal client.
- Local playable sessions from frozen run inputs; human, Rust pilot and external
  agent seats; legal option paging; explicit automation; hot-seat concealment;
  durable prepared-choice recovery, handoff, concession, pause and abandonment.
- Card text/support inspection, isolated judge scenarios and source branches,
  immutable compiled playbooks with explicit runtime-check limits, dry-run setup,
  counted reference observations and installed-data provenance.

Local play is unrestricted owner analysis. It is not a remote seat sandbox.
LAN/direct hosting is the selected friend-play delivery target; a remote transport
must enforce its own seat authorization and privacy contract before exposure.
The local owner workspace protocol must never be forwarded to network friends.

## Local verification

```sh
cargo test --offline --workspace
npm run check --prefix ui
npm run build --prefix ui
cargo build --offline --release --manifest-path ui/desktop/Cargo.toml
npm ci --prefix tools/workbench-smoke
node tools/workbench-smoke/dom.cjs /private/tmp/kiln-dom-check-UNIQUE
```

The DOM workflow compiles real Svelte components and calls the same Rust native
bridge used by Tauri. It starts a real service, validates/runs deterministic
simulations, exercises saved charts/log/replay, drops replies deliberately,
checks receipt recovery and workspace isolation, and covers play and tools.
It makes no provider calls. It is not a layout, screen-reader or paint measurement.
`desktop.cjs` is the corresponding Playwright/browser graphics workflow.

### Resolver failure and workaround

The tool session's system resolver fails while direct DNS queries succeed.
`tools/network/cargo-resolver.py` provides a temporary loopback CONNECT proxy
using a specified DNS server; HTTPS certificate and package-integrity checks stay
in Cargo/NPM. It changes no system settings and allows only package-registry hosts.
Use a reachable DNS server for your network, for example:

```sh
python3 -I tools/network/cargo-resolver.py --dns 192.168.222.2 -- cargo fetch --manifest-path ui/desktop/Cargo.toml
```

Dependencies were successfully fetched through this path. The previous download
failure is resolved. Native Tauri/egui hosts compile. Graphical launches from the
automation session still fail macOS bootstrap registration (141, Reentrancy
avoided); LaunchServices also rejects its launch request. This is not evidence
that the user's normal desktop cannot launch Kiln. Native timing, screenshots,
keyboard/screen-reader acceptance and real graphics measurements remain unverified.

## Synthetic measurement candidates

```sh
npm run build --prefix ui
cargo run --offline --release --manifest-path ui/native-bench/Cargo.toml
cargo run --offline --release --manifest-path ui/egui-bench/Cargo.toml
```

The lab covers a million generated game rows, 100,000 logs, 24 chart series and
1,000 board objects without materializing the complete fixture in the renderer.
For automated Tauri capture, set `KILN_UI_BENCH_OUT` to a new private JSON path;
the host selects `#benchmark` and captures each workload separately. Normal lab
launch selects `#lab`. The benchmark host has no workspace or shell commands.

## Measurement rules

Use the same machine, display size/scaling, logical fixtures and release build for
both candidates. Record OS/webview/graphics versions, cold/warm state, sample count,
frontend process RSS, startup, p95 input latency and engine throughput overhead.
Perform keyboard/screen-reader tasks explicitly. Browser-only timings do not stand
in for native webview measurements.

The in-app capture buttons collect handler-to-frame scheduling observations;
they do not prove OS event latency or GPU presentation. Capture now changes the
active workload: table jump to the opposite endpoint, first chart series
visibility toggle, or board jump to the opposite endpoint. It does not change
tabs. The Svelte board has a virtual ARIA grid with arrow/page/Home/End navigation
and a visible selection; this has not been checked with a screen reader.

Exports use `kiln-ui-measurement/2`, recording each sample's workload and action.
Each summary requires at least 20 samples for that workload/action. Keyboard
navigation is separate from scripted jumps; unrelated workloads/actions are not
pooled into an overall p95. Retained samples are capped at 4,096 across all groups.
The egui export is `kiln-egui-observations.json` in its working directory.
Old version-1 exports cannot establish acceptance for the corrected prototype.

Case switches/superseding instrumented actions invalidate pending observations.
Svelte also excludes hidden-document observations; both candidates exclude
observations taking over two seconds. Exclusion prevents stale scheduling data
from being labeled as a completed foreground action, but biases the retained
latency distribution. These observations are **not a tail-latency benchmark**.
Scroll, resize, controller filters and metadata editing are not instrumented;
avoid concurrent interactions while capturing. Exports leave native fields null
and the gate **incomplete**. No winner is inferred.

For the eventual measurement record:

1. Fetch/build both native hosts and retain their Cargo lockfiles; record exact
   resolved versions. Both native candidates now compile in release mode.
2. Use release hosts with the same viewport/scaling and fixture. Record hardware,
   OS, webview/graphics, build and cold/warm state before capturing. Browser
   development runs are useful for editing only.
3. Collect each workload/action separately. Use capture for endpoint jumps or a
   chart toggle. Keep keyboard observations separate. Retain exports and record
   exclusions separately if measuring tails; exported p95 alone is insufficient.
4. Check first/last rows and window boundaries (9,999/10,000 and the millionth
   row), repeated window changes, board filters, resize and selection retention.
   Use keyboard and a screen reader on each host. The egui board still needs its
   keyboard/accessibility behavior before a full board acceptance comparison.
5. Measure cold/warm native startup, complete frontend-process RSS and engine
   throughput overhead separately using the architecture gate's required method.
   Record results and limitations in the implementation guide before proposing
   W00b acceptance. No automated gate pass is produced by these fixtures.

## Protocol generation

```sh
cargo run --offline -p kiln-protocol --example export_workspace
cargo run --offline -p kiln-protocol --example export_workspace -- --check
```

Do not hand-edit `src/lib/protocol/workspace.ts`. Counts, seeds, revisions and signed
life values are canonical decimal strings. Future live screens must use the typed
client and capability checks; fixture success is never live-service readiness.

## Sources checked for this prototype

- [Svelte overview](https://svelte.dev/docs/svelte/overview) and [Svelte 5 migration](https://svelte.dev/docs/svelte/v5-migration-guide): component mounting, runes, events and component export typing.
- [Vite guide](https://vite.dev/guide/): frontend build configuration.
- [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/): native host requirements, separate from the headless engine.
- [eframe 0.37](https://docs.rs/eframe/latest/eframe/) and [egui ScrollArea](https://docs.rs/egui/0.37.0/egui/containers/scroll_area/struct.ScrollArea.html): native app entry and virtual row API. Source use does not establish a successful local build.

Architecture/status: [Workbench Implementation Guide](../docs/07%20Interfaces/Workbench%20Implementation%20Guide.md).

## Local macOS bundle

```sh
python3 tools/package-macos.py --output work/packages/Kiln.app
```

This builds a new local app containing the desktop host, sibling engine, card
implementation definitions and verification scenarios. It does not include the
card database. Choose an existing database in the welcome screen. The engine
finds bundled resources independently of the working directory/checkout.

The bundle has ad-hoc local signatures and a resource/engine manifest, without a
publisher identity or notarization. Its main executable is verified by the signed
bundle envelope rather than a circular hash inside its own resource manifest.
Updates are manual side-by-side installations; do not replace a running service's
pinned engine. No updater or publisher credentials are configured.

`tools/workbench-smoke/bundle.py --app APP --db DATABASE --output NEW_DIRECTORY`
checks signatures/resources and calls the real packaged IPC/engine from outside
the checkout. This verifies process/resource discovery, not a graphical launch.

## Workbench keyboard controls

- Cmd/Ctrl+K or **Search commands** opens navigation and read-only queue refresh.
- Search, Arrow Up/Down and Enter select an available command.
- Tab remains in command search; Escape closes it and restores focus.
- Cmd/Ctrl+S or **Save draft** saves the current experiment draft locally.
- Form/raw editing preserves supported controls and unrepresented source fields.
  Unsupported form shapes stay in raw YAML/JSON; Rust validation remains authoritative.

These controls never submit a simulation or choose a play action implicitly.
Native screen-reader/zoom/paint acceptance remains unverified in this tool session.

## Original replay playback

Use Play replay / Pause replay to advance only recorded choices. Replay speed
selects a minimum 1,000 / 500 / 250 ms delay after each saved boundary loads;
slower seeks reduce the actual rate. Pause, manual navigation, card inspection
and a hidden window stop playback. Playback ends at the last saved choice and
never chooses a live action or invokes a policy/model.

Global turn finds that turn's first original decision via the service index.
A turn without a recorded decision leaves the board unchanged and reports why.
Replay step optionally restricts that turn lookup to a recorded engine step;
Log step filters the full saved log. These controls require the workspace
service to advertise step filtering. Drain/restart an older service and reconnect
to enable them; unfiltered logs remain compatible.


### Saved view links

The top bar has Back/Forward and **Copy view link**. Paste a copied `#/…` link in
**Workspace settings → Open a saved view** after opening its workspace. Runs,
original games, local sessions, tool tabs and library search have stable internal
routes. Back/Forward restores filters, saved page cursors and replay boundaries;
replay resumes paused, and play sessions reopen concealed. Links are local view
references, not credentials or invitations. Opening one never submits work or
chooses an action. Direct game links require a service advertising `games.get`.
Named multi-draft routes and operating-system deep links remain pending.


### Chart downloads

Chart panels export the displayed snapshot as JSON, CSV or standalone SVG, with
exact counters, method/sample size, revision and frozen engine/data identity.
SVG includes full source metadata and supports up to 2,000 marks. CSV text that
looks like a formula is escaped; import wide counters as text in spreadsheets,
or use JSON for exact typed interchange. These are chart exports; full original
log/replay bundles remain pending. Pure checks:
`node tools/workbench-smoke/chart-export.cjs /private/tmp/NEW_DIRECTORY`.


### Complete owner artifact exports

Use **Run → Inputs & export → Export original run artifacts** or the original
game's **Export complete original game** panel. Review a new absolute directory
and owner-only scope before writing. Rust streams the complete committed snapshot,
optional portable inputs and ready run reports, with per-file checksums and a
completion manifest. These scopes include all original rows; current table/log
filters do not narrow the bundle. A saved receipt recovers uncertain replies and
status after navigation/restart. Closing a view leaves accepted work running;
Cancel requests cooperative cancellation. Existing directories are never replaced.

Terminal: `kiln jobs export --help`; poll/cancel with `kiln jobs operation` and
`kiln jobs cancel-operation`. The service must advertise
`artifacts.export:owner_originals`. Frozen inputs are included by default; use
`--reports` only for a complete ready run, or `--without-inputs` to omit sources.
Incomplete/crash remnants are not completed exports: `export.json` is the final
marker. See the runtime contract for checksum inventory, explicit size limits,
retention and restart semantics. This does not restore/import a workspace or
create a seat/public-safe bundle.


### Play choice controls

An updated service advertising `sessions.options:presentation_v1` supplies native
prompts, action groups, visible object/player/stack references and payment details.
Use **Choice group**, search or a board/hand/seat **Legal choices** control to narrow
the actual offered list. Card controls filter and focus the panel; they do not
cast or choose. Original option indices and the generic indexed control remain
available. Payment previews distinguish convoke and include native remaining
manual cost; large plans fall back to their full original label. Outlines cover
only the currently loaded option page. All human choices stay explicit.

Concealment and decision changes clear reference/filter state and reject late
replies. Owner per-seat concessions have a separate confirmation and do not
require the conceding seat to hold the current decision. This is local owner
analysis, not a friend authorization surface. Older services retain the generic
option list. Pure helpers/Svelte fixtures:
`node tools/workbench-smoke/choice-presentation.cjs /private/tmp/NEW_DIRECTORY`.
