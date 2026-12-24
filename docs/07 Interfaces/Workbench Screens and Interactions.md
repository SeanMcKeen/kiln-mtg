---
type: design
status: proposed
tags: [gui, ux, accessibility, interfaces]
updated: 2026-11-03
---

# Workbench Screens and Interactions

## Implementation rules

This document defines visible behavior; [[Workbench Runtime Contract]] defines commands and [[Workbench Logs and Reports]] defines data meaning. All example numbers are illustrative. Screens must work without an agent. Ship capabilities incrementally: hide unavailable actions or explain their dependency; do not ship simulated success states as working functionality.

Proposed frontend: Svelte + TypeScript + Vite, Tauri shell, semantic HTML/CSS and SVG charts. No SSR server. Organize `ui/src/lib/{protocol,client,state,components}` and `ui/src/screens/{overview,decks,experiments,runs,game,judge,policies,data,connections}`. Keep domain DTOs generated, view formatting pure, and remote/service state separate from editable drafts. Screens never call filesystem, SQLite, engine or shell APIs directly.

## Shell and visual system

The workbench should feel like an analysis tool with a card table available when needed. Avoid ornamental dashboards that obscure outcomes, sample sizes or current decisions. Support system light/dark theme. Proposed tokens are starting values, not validated final colors:

| Token | Light | Dark |
|---|---|---|
| canvas | `#f5f6f8` | `#15181e` |
| panel | `#ffffff` | `#1d222b` |
| text | `#18212f` | `#eef2f7` |
| secondary text | `#526074` | `#aab6c8` |
| accent/focus | `#2457c5` | `#8ab4ff` |
| border | `#c9d1dd` | `#485467` |

Use a system UI font, 14 px base, 1.45 line height, 12 px minimum metadata and tabular numerals. Spacing uses 4/8/12/16/24/32 px. Default controls are 32 px high, all independent pointer targets at least 24 px; prominent play choices 40 px. Validate actual text/control contrast, including focus and disabled explanations. Deck identity color is stable by deck ID; accompany it with a name or marker shape.

At width ≥1280 px: 208 px navigation, centre content ≥560 px, optional inspector 280–400 px; bottom activity panel 180–360 px, initially collapsed except during a run. At 960–1279 px, inspector becomes a drawer and navigation can collapse to 56 px. Below 960 px or at 200% zoom, use text navigation menu, one primary column, and tabs for board/choices/log. Support 800×600 logical pixels with scrolling; the first release targets desktop, not phone play. Panels resize via drag AND keyboard/buttons. Persist dimensions per workspace and clamp them to the current window.

Primary navigation: Overview, Decks, Experiments, Runs, Games, Judge, Policies, Data, Connections. Top bar holds workspace name, connected/stale status and active-job count. Billing mode appears only beside the relevant connection or pilot; avoid a global badge implying all jobs share one billing route.

Common components: `WorkspaceShell`, `ConnectionBanner`, `CapabilityNotice`, `JobStatus`, `MetricValue`, `RateIntervalChart`, `GameTable`, `LogViewer`, `CardInspector`, `GameView`, `DecisionPanel`, `FilterChips`, `EmptyState`, `FieldErrors`, `ArtifactExport`. Each receives typed view data and emits intent. It does not perform its own hidden backend query.

## Navigation and state

Use stable internal routes: `/decks/:id`, `/experiments/:draft_id`, `/runs/:id?tab=summary`, `/runs/:id/games/:config/:index`, `/sessions/:id`, `/judge/:draft_id`. Query state may include viewer handle, selected choice offset and filters, but never credentials. Keep run/game selection when switching between summary and logs. Back restores filters and scroll position.

Server owns jobs, revisions, statistics and live decisions. UI owns panel layout, selection, focus, scroll, unsaved form fields and chart presentation. Autosave drafts through a workspace draft store after a short debounce; drafts are distinct from immutable submitted inputs. A late response for an old filter/draft revision cannot replace newer content. Do not optimistically apply game choices or increment committed-game counts.

Global shortcuts: Cmd/Ctrl+K opens command search, Cmd/Ctrl+S saves an editable draft, Escape closes the topmost transient panel and returns focus. No global Space-to-pass or Enter-to-submit when an editor/search field is focused. All shortcuts have visible menu equivalents.

## Screen contracts

### 1. Workspace setup and connections

First launch offers Open workspace and Create workspace. Then show engine availability, card DB readiness, format capabilities and writable storage. Missing card data offers Configure data / Fetch data; offline users can select an existing DB. Fetch is cancellable and never blocks reading existing artifacts.

Connections lists external terminal clients with a chosen display label, workspace, connection state, client version when known, and billing evidence (`unknown`, `user confirmed`, or `official status checked at…`). Initial actions: Show setup commands, Copy prompt, Refresh, Disconnect observer. Disconnecting an observer does not stop its jobs. Do not offer a nonfunctional in-app chat box in the external-only release; a terminal agent's conversation is not available merely because it called MCP.

Setup copies absolute-path registration commands generated by Kiln, with the chosen workspace and managed mode. After registration, a read-only `workspace.get`/tools availability check marks **Connected to this workspace**. It proves tool connectivity, not subscription entitlement. User confirms billing in the vendor client when official status is unavailable. Show no fabricated quota meter.

API setup is a separately named route with provider, credential reference and budgets. Subscription setup does not request an API key. An imported spec containing `kind: llm` receives a clear API-pilot label and validation cannot run it under a local/external profile.

### 2. Deck library

Toolbar: Import text/file, Search, format filter. Table: name, commander(s), card count, legality, verified/parsed/unsupported counts, updated time. Select a deck to see list grouped by type and mana cost, with a coverage inspector. Each issue links to the exact card and reason. Verified is evidence status, not a promise of tournament-grade pilot quality.

Import opens a form with name and source. Parse errors keep the original input and identify line/card. Duplicate import with identical content offers use-existing or save-labelled-copy. Import creates an immutable version; editing creates a new draft/version so existing runs retain the original deck. URL input is disabled until a supported importer is implemented; offer paste export text.

### 3. Experiment builder

Use one page with four collapsible sections and a fixed footer: **Decks and mode**, **Pilots**, **Sampling and metrics**, **Review and run**. Simple controls appear first; an Advanced section exposes limits and seeds. Raw YAML is a sibling tab with parse validation, not a separate incompatible editor.

| Control | Mapping / behavior |
|---|---|
| Mode | Actual `pod`, `goldfish`, `ab`, `opening_hands` values; user labels explain each |
| Format | Advertised capability; currently Commander, no invented M12 support |
| Deck/seat rows | `decks`, policy map; preview seated order and rotations |
| Pilot | Greedy/search/playbook/random/passive; external pilot enters a live session; `llm` is explicitly API |
| Games and seed | Actual spec fields; accept wide integer seed as text, not JS Number |
| Seating | Fixed/random/balanced rotation/all permutations; show rounded effective sample count |
| Variants | Existing `ab` named variants and swaps; show base versus each variant and paired seeds |
| Search budget | Existing iteration/depth options; time cap warns results may vary between runs |
| Metrics | Existing metric flags; unavailable metrics show “not recorded” in later reports |
| Limits | Existing turn/decision/wall limits with units; global turns are not each player's own turns |
| Retention/resources | New workspace execution profile, outside `kiln-spec/1` |

Preserve existing parser defaults. Form edit → typed spec → YAML is a semantic round trip; YAML comments/formatting are not guaranteed preserved, and the UI states that when switching to form editing. Unknown keys stay visible as diagnostics, never silently dropped. Mode changes that discard fields show a diff and keep a restorable draft copy.

Review shows exact engine/data/policy identities, total executions (games × configurations after seating rounding), coverage findings, logging mode/storage estimate, CPU slots, seed and billing route. For 1,000 indices across base plus four variants, display 5,000 games. No runtime estimate until compatible measurements exist. Run action performs validation and submits the pinned input snapshot once; repeated clicks are disabled and retries use the same key. Successful submission navigates to run detail. Validation failure stays on the builder and focuses the first error.

```text
New experiment                         Form | YAML
Mode: [Pod / Goldfish / Compare / Opening hands]
Decks                     Pilots
1  [Kinnan v3]             [Search]  Iterations [32]
2  [Deck B v1]             [Playbook] [Choose script]
3  [Deck C v2]             [Greedy]
4  [Deck D v1]             [Greedy]
Sampling: [1,000] per configuration   Seating [Balanced]
Metrics: [Win rates] [Turns] [Mulligans] [Cards]
Logs: [Detailed]   Workers: [4]   Advanced ▾
Review: 1,000 executions · local Rust pilots · no model calls
Coverage issues [0]                    Save draft  Validate & Run
```

### 4. Run list and detail

List columns: label, mode, pilots, state, committed/total, elapsed, creator (GUI/CLI/agent), logging, warnings. Filters: state/mode/deck. Default newest first with stable ID tiebreaker. The list is virtualized and paginated; selecting a row opens detail.

```text
Kinnan variants                        Running     Pause   Cancel
384 / 5,000 committed · 8 active · 4 CPU slots · Detailed logs
Summary | Games | Activity | Inputs | Artifacts

Win rates [95% intervals]         Paired change [percentage points]
Deck A  ──●──  n=...              Variant B  ──●──  exclusions=...
Deck B   ─●─   n=...              0 reference line

Coverage/pilot validity findings · Preliminary statistics
Game outcomes / turns             Recent game list → Open game
```

Pause label becomes **Pausing after active games** until durable pause. Cancel describes **Stop; keep completed games** and requires a small confirmation because in-flight attempts may be discarded. It does not delete results. Resume shows remaining count and requires matching identities. Report error has Retry report, separate from Resume simulation. Complete with warnings remains readable with visible warnings; warnings never become a generic red screen.

Summary prioritizes validity and requested metrics. Graph/table definitions are fixed in [[Workbench Logs and Reports]]. Games tab provides filters and opens replay/live detail. Inputs is immutable with Duplicate as experiment. Activity distinguishes service/process faults from game events. Artifacts shows sizes, availability and scoped export. Imported direct runs display **Read-only external run** and omit pause/cancel.

Summary's Reference data panel supports US-8: import user-provided observations, inspect provenance/denominators, map deck labels explicitly, and compare observed/simulated counts and intervals. Mismatched populations show a comparability notice. Existing realism target bands are identified as heuristics, not measured observations from the selected run; see the reference schema in the reports spec.

### 5. Game detail and replay

Header: run/config/index or session label, live/recorded state, viewer, turn/step and decider. Main area: board left, stack/choice or inspector right. Footer: choice timeline and searchable log. Board, Log and Table tabs remain usable independently.

```text
Game 27 · Viewer: seat 1 · Turn 9 / Main · Seat 3 deciding
┌ Opponent summaries: life · hand count · library · status ┐
│ Seat 2 board    Seat 3 board     Seat 4 board │ Stack     │
│                                             │ Top first │
│ Your battlefield: lands / creatures / other │ Inspector │
│ Your hand: text cards or optional art       │           │
├─────────────────────────────────────────────┴───────────┤
│ Decision: waiting for seat 3 / your offered choice list │
├─────────────────────────────────────────────────────────┤
│ Replay: previous · next · turn/step · return to live     │
│ Log: search · actor/type filters · follow latest         │
└─────────────────────────────────────────────────────────┘
```

For more than four players, opponent summaries scroll and selected-seat boards take the main area; every seat remains accessible through the table view. A two-player layout uses opponent above and own board below. Team layout groups seats using format metadata when implemented. Groups over 12 similar permanents collapse visually with a count and Expand; targeting opens distinct instances. Do not collapse heterogeneous counters/attachments into a misleading single object.

Replay controls: start, previous choice, next choice, end, play/pause playback speed, jump turn/step. Playback is a viewing operation; it does not advance a live engine or select a choice. In live observation, scrolling back freezes the view and shows **Viewing earlier state — Return to live**. The game continues. For bulk runs, **Watch next game** subscribes to a future game rather than restarting an already finished one.

Log rows show sequence, turn/step, actor, category, sentence and rule link where present. Text search is debounced 200 ms; filters are server-side. User scrolling up disables follow; a new-events chip resumes follow. Selecting a row retains keyboard focus and highlights related visible objects. It opens the recorded decision boundary with the exactness label from the logs spec. Long raw payloads stay collapsed in an owner-only diagnostic panel.

Card inspector shows name, current characteristics, counters, owner/controller, zone, text/coverage and offered legal actions. Hover can preview, but click/focus pins it and works without a mouse. Identical cards still have distinct visible object IDs; hidden objects have no correlatable IDs. Missing art uses a text card with no layout jump.

### 6. Judge, policies and developer/data views

Judge: scenario YAML/editor + board preview + script actions; Validate/Start creates an isolated session. Edit setup is available before start or in a new branch; it never mutates a recorded game. Show source rule for an event and the existing nearby-action explanation; label unsupported explanation types. Branch creates a new session at an original decision boundary and links its parent. Back switches branches, not undoing opponents' actions.

Policies: recipe list, read-only pilot provenance on runs, editable Rhai drafts, explicit Validate and examples. Validation errors point into the script; no “validated” badge based on syntax alone. Search settings reuse spec controls. Comparisons link to experiments and the play-quality diagnostics. Saving a policy never updates an existing run's frozen copy.

Data: source date, DB hash, coverage status and fetch/build progress; selecting a new DB affects future work only. Developer area lists scenario/puzzle/verification tasks and their artifacts. Reuse existing Rust functionality through typed runtime commands; do not execute arbitrary commands pasted into a renderer. Python/WASM consumers get schema/API documentation and export paths here; the GUI is not required to use their bindings.

### 7. Play setup (later capability)

New game offers Goldfish, Play AI, Local table and Join/Host friends when available. Choose format, deck per seat, human/AI/external pilot and visibility. Validate coverage/legality before starting. Lobby displays assigned seat and readiness. Local hot-seat has a concealed handoff screen; it is convenience privacy, not isolation between users sharing one OS account.

Play uses the same `GameView` with a `DecisionPanel` as specified in [[Workbench Play Sessions]]. The persistent primary prompt says who is acting and what the engine is asking. When it is another player, show **Waiting for seat N**. Never display another player's option list.

## Shared exceptional states

| State | Visible behavior | Recovery |
|---|---|---|
| Initial load | Stable skeleton and text; no made-up metrics | Cancel navigation or wait |
| Empty | Specific message: no decks/runs/events/observations | Relevant Import/New run/Clear filters |
| Missing data/unsupported card | Exact readiness/coverage reason | Configure DB/fix deck |
| Parse/validation error | Inline field + summary, retain input | Edit and retry |
| Service disconnected | Stale badge + last update, retained read-only content | Automatic reconnect / retry |
| Protocol/version mismatch | Identities and compatible-artifact actions | Select compatible installed version |
| Agent silent/disconnected | Waiting for controller; no guessed billing reason | Reattach / explicitly hand off |
| Confirmed provider usage limit | Source-reported message and pause | Resume after user resolves; no API fallback |
| Disk pressure | Pausing/failed write state with committed count | Free space or explicit new location/run |
| Missing metric/log | Not recorded under this run's settings | New run with settings; never display zero |
| Replay divergence | First mismatching choice and versions | Inspect log/export reproduction; stop playback |

## Accessibility and observable acceptance

Use semantic headings and landmarks. Native table for report values; only use ARIA grid when implementing full arrow-key/roving-focus behavior. Charts have a caption, units, interval/sample explanation and equivalent table. Focused virtual rows stay mounted or focus moves to a documented stable container before recycling. Row counts/indexes describe the full result where known. For long logs provide a paginated accessible reading mode.

All drag gestures have click controls; ordering offers Move up/down, target selection offers source→target clicks. Do not rely on hover, art, color or animation for decisions. Reduced motion suppresses card travel and chart animation. Status announcements are polite for progress (at most once per five seconds) and immediate for errors/your decision; do not steal focus. Modal dialogs restore focus to their trigger. Escape cannot implicitly concede or choose pass.

Acceptance walkthroughs: import invalid deck and repair without retyping; create paired experiment entirely by keyboard; follow chart→game→log→board and Back with filters preserved; close/reopen GUI during a run; view all-capped results; use the UI at 200% zoom; complete a local game with art and animation disabled once play ships. Record task completion, focus errors and latency; screenshots alone cannot establish usability.

Research: [[Visual Workbench Design Research]]. Execution order: [[Workbench Implementation Guide]].


## Implemented internal view navigation — 2026-11-08

The packaged preview uses hash routes so no HTTP server is needed. These are
internal links; no operating-system `kiln://` handler or remote sharing service
is implemented. Use **Copy view link** in the top bar, then **Workspace settings
→ Open a saved view** to paste a link. The workspace must already be open.
Back/Forward buttons and browser history traverse entries. Links never perform
submissions, session choices, policy publication or other mutations.

| Destination | Hash path | Supported query fields besides `w` |
| --- | --- | --- |
| Queue | `#/runs` | `state` |
| Run | `#/runs/:run_id` | `tab`, `config`, `outcome`, `chart` |
| Original game | `#/runs/:run_id/games/:config_id/:game_index` | `choice`, `search`, `category`, `step`, `speed`, `turn`, `jump_step` |
| Experiment editor | `#/experiments/draft` | None; existing workspace draft storage owns source/receipts |
| Deck library | `#/decks` | `search` |
| Play list | `#/play` | None |
| Local session | `#/sessions/:session_id` | None; always concealed on restoration |
| Owner tools | `#/tools` | `tab` (`card`, `scenario`, `policy`, `reference`, `data`) |
| Agent setup / settings | `#/agents`, `#/settings` | None |

`w` is the canonical workspace UUID, inserted when connected. Mismatched workspace
links show an error before querying the target run/game. UUIDs and exact unsigned
64-bit game/choice strings are validated. Global turns are u32. Speed is a minimum
delay in milliseconds (`250`, `500`, `1000`). Unknown/duplicate parameters, invalid
enums, noncanonical integers, hashes over 8192 characters and query values over
256 UTF-8 bytes fail validation. Credentials, filesystem paths, draft source,
private hands, revealed seat and owner traces are excluded from route state.

Run/tool tab changes create history entries. Filter edits and replay progression
replace the current entry, avoiding one Back press per replay choice. Every entry
also stores bounded JSON snapshots in `history.state`: queue/game cursor stacks,
selected chart/filter, replay choice and timing controls, and scroll position.
At most 64 entries are cached in memory; each snapshot is limited to 256 KiB and
restored cursor stacks to 2048 entries. Evicted entries can still restore from
browser history. Malformed pagers reset to page one; expired service cursors do
the same. A new history branch discards cached forward entries.

Replay restoration is paused. Play restoration remounts the seat projection
concealed and discards hands/options/owner traces, including delayed replies.
Pending mutation receipts remain in existing durable workspace draft/receipt
storage and take precedence over a different session route until recovered.
Routing generations ignore late run/game responses after another destination or
workspace is chosen. Old components cannot save state into a newer route.

Implementation seams: `ui/src/workbench/navigation.ts` owns parse/serialize,
history entries, generations and scroll; `Workbench.svelte` resolves jobs and
exact `games.get`; RunDetail/GameView/Tools/DeckLibrary own small view snapshots;
Play owns concealment and durable receipts. `tools/workbench-smoke/navigation.cjs`
checks pure parsing/history and `dom.cjs` covers real Rust IPC restoration.

Named deck/draft/judge identifiers, resizable-panel state, arbitrary expanded
inspector sections, native focus/zoom/VoiceOver acceptance and external deep-link
registration remain separate work. Existing local drafts continue to persist;
this slice does not create a multi-draft store.


## Implemented original artifact export controls — 2026-11-08

Run **Inputs & export** contains **Export original run artifacts**; the original
game screen contains **Export complete original game**. The user enters a new
absolute directory, selects frozen inputs and (for complete ready runs) reports,
then reviews the current revision/counts and explicitly acknowledges owner-only
information before writing. The selected table/log filters are explicitly excluded
from these complete-bundle scopes. These files are written by Rust, not downloaded
through a browser Blob.

`ArtifactExport.svelte` owns the reviewed snapshot and one saved receipt per
workspace/run-or-game selection. It persists the exact request/key before sending;
uncertain replies expose **Recover artifact export request** using that same body.
Acknowledged operations poll their durable ID. Navigation never cancels accepted
work or moves to a different destination on a late reply. A late acknowledgement
may save its operation ID only while the same receipt remains current. A newer
window/view receipt cannot be overwritten or cleared by an older one.

The panel shows operation ID, status, copied byte/file/game progress, destination,
manifest/checksum on completion, structured failure and a cooperative cancel action.
Closing and reopening the selection restores status. A completed/failed attempt
can prepare another request with a fresh destination/key. Service restart preserves
completed receipts and explicitly labels interrupted partial output. An older
service without `artifacts.export:owner_originals` disables the action and explains
that its work should drain before upgrading. Page-only report/log JSON downloads
remain labelled separately.

Paths and export receipts are not put in hash routes/history snapshots. Private
source/setup/seed content remains owner-only. Native save-location pickers, export
history browsing without a receipt, filtered/seat/public bundles and graphical/
VoiceOver/zoom acceptance are still pending.
