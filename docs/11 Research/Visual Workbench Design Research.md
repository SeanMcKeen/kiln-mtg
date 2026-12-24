---
type: research
status: living
tags: [research, gui, interfaces, architecture]
updated: 2026-11-03
---

# Visual Workbench Design Research

## Method and confidence

This review combines primary documentation, an inspection of Kiln's actual Rust types and execution paths, and a walkthrough of each requested workflow. It is desk research, not a usability study or performance benchmark. No implementation, simulator runs or provider inference calls were performed. Conclusions labelled **choice** are product/engineering recommendations; **observed** means supported by the cited source or repository code. Performance and usability claims require the later validation tasks in [[Workbench Implementation Guide]].

Read [[Visual Workbench Plan]] as the overview. Detailed contracts are in [[Workbench Runtime Contract]], [[Workbench Screens and Interactions]], [[Workbench Logs and Reports]], and [[Workbench Play Sessions]]. These supersede ambiguous sketches in the overview for proposed M14 work, not existing engine APIs or accepted ADRs.

## Audit findings and resolutions

| Finding from repository inspection | Design consequence and resolution |
|---|---|
| `kiln-mcp::KilnServer` owns jobs/live games in process memory | Extract shared orchestration; an MCP process becoming a service client must not own run lifetime |
| `store::write_replays` calls `exp.play` again; `inspect::inspect` calls `play_logged` | GUI replay must consume original choices. Never route replay to these functions for API, human, external-agent or time-budgeted policies. Capture during original play |
| `Replay::walk` validates decision IDs and final hash; `Replay` includes setup, pool hash and choices | Reuse this validation. Package semantic versions AND build/data identity; do not assume all builds labelled 0.1.0 are replay-compatible |
| `Game::state_hash` hashes rules; rules include `log_events` | Do not flip logging flags during reconstruction and then claim a valid original hash. Managed compact mode changes disk retention, not the recorded rules |
| Existing event logs are a growing `Vec<Event>`; full records are read into memory by `read_records` | Million-row paging and bounded log memory need explicit new storage/query work; adding a virtual list alone cannot fix backend memory use |
| `PlayerView` exists; raw `Event::ZoneChange` includes definition and object identities | Raw events/replays are owner-only artifacts. Viewer log projection must redact before serialization and before indexing/search |
| `LiveGame` keeps `shown` and `texts_sent` on the game | Move cursors/cache to each observer; adding a second GUI viewer must not consume the agent's unread events |
| Actual `DecisionKind` is sequential pick-one; older design sketches include other shapes | UI uses actual `Choice { decision, option }`. Multi-select/dragging cannot invent a different engine command |
| Protocol structs use `deny_unknown_fields`; old run status has three variants | Separate `kiln-workspace/1` envelopes from existing v1 artifacts. New fields/enums are not automatically backward compatible |
| `head_to_head` counts pod losses to the winning deck | Label a conditional loss table, not a 1v1 matchup win-rate heatmap |
| `Dist` has summaries, not histogram bins; opening hands use `Outcome::NotPlayed` | Build bins in Rust from records; do not reconstruct them from quantiles. Hide win-rate charts in opening-hand mode |
| Existing reports exclude capped games; A/B pairs exclude either-side caps | Show those exclusions and raw totals next to the estimates. Capped games are unresolved, not ordinary losses |
| MCP import handles file or pasted text; modes are pod/goldfish/ab/opening_hands | Do not promise arbitrary deck URLs or a new `sweep` enum. Named variants cover first-release sweeps |
| Current judge explanation is a rule plus nearby causal action; impossible-state validation is incomplete | UI marks scenario edits and explanation depth honestly; no inferred full causal graph |
| Existing `llm` policy is a paid Anthropic adapter with fallback | External subscription pilots use the live-session boundary. Do not rename `llm` to imply subscription support |

## Research into interface and runtime choices

| Primary evidence | Interpretation for Kiln |
|---|---|
| Tauri describes channels as ordered streaming, while general events are intended for smaller notifications [S1] | **Choice:** commands for requests and scoped channels for paged log/progress streams; no global raw-game broadcast |
| Tauri capabilities scope access by window/webview; remote API access is explicit [S2] | **Choice:** bundled local UI only, narrow domain commands, external links in the system browser; no arbitrary shell command bridge |
| SQLite WAL permits readers alongside a writer, has one writer at a time, and is unsuitable across network filesystems [S3] | **Choice:** service-owned metadata writer, bounded queries, local workspace storage; no browser/direct SQLite access |
| SQLite documents crash assumptions and flushing as part of atomic commit [S4] | **Inference:** SQLite transactions cannot by themselves atomically commit external event files. Define artifact publication and startup reconciliation |
| Svelte supplies compiled components and TypeScript support [S5] | **Choice:** Svelte/TypeScript presentation; no Node server or SSR required for the desktop workbench |
| TanStack Virtual is a headless list virtualizer with Svelte support [S6] | **Choice:** use it for logs/game lists with server paging; accessibility, focus and scroll anchoring remain app responsibilities |
| Vega-Lite separates data from position/mark encodings [S7] | **Choice:** define chart datasets and encodings explicitly. First charts can be small SVG components; defer a general chart dependency until needed |
| Cockatrice documents card context menus, phase navigation, shortcuts and targeting arrows [S8] | **Inference:** discoverable actions and persistent turn context suit a card table. Kiln must derive available actions from engine legality; manual draw/shuffle/life-edit shortcuts belong only in scenario setup |

### Toolkit decision criteria

Tauri/Svelte is the proposed baseline. egui remains a comparison candidate, not a task for every implementer to revisit. Use the same synthetic fixtures, Rust backend and release mode for both: 100,000 log entries, a 1,000,000-row paginated game list, 24 report series, and a board with 1,000 objects. Measure frontend RSS separately from engine workers, cold/warm startup, p95 input latency, throughput overhead and keyboard/screen-reader task completion. Compare macOS first, then Windows and Linux before claiming support. No performance winner has been measured.

Prefer the baseline if it meets budgets and can complete all accessibility tasks. Reconsider only if a measured budget failure remains after eliminating unnecessary payloads/rendering or required platform functionality fails. Record dependency versions and results in this note when that implementation spike is later authorized. Rust-only presentation is not itself a reason to duplicate domain logic.

## Interaction research translated into requirements

W3C distinguishes tables from interactive grids; grids need managed focus and arrow navigation [S9]. Use semantic tables for reports. Use an interactive grid only where editing or card navigation justifies implementing its complete keyboard behavior.

Dragging must have a simple pointer alternative [S10]. Provide click-card → click-target and Move up/Move down controls wherever targeting or ordering can be dragged. Status changes should be announced without stealing focus [S11]; announce completion/errors and throttle progress rather than reading every game event aloud. Target-size and contrast guidance [S12, S13] inform a 24 px minimum target, 32 px normal desktop controls, and 4.5:1 normal text contrast. These requirements need validation on actual colors and UI, not a compliance claim based on this document.

Primary task walkthroughs:

1. **New player:** import deck → see unsupported cards → fix list → select goldfish → review exact sample count → run → inspect turn distribution → replay a slow game.
2. **Terminal-agent user:** choose workspace → register MCP → agent starts a run → GUI shows provenance and progress → close GUI → reopen same job → agent reads final report.
3. **Analyst:** create paired variants → see pairing/exclusion counts → select delta point → inspect paired outcomes → export settings and data.
4. **Rules user:** create scenario → inspect legal choices and rule references → branch from a decision → compare results without mutating original replay.
5. **Player:** select seat/pilot → inspect hand → choose legal action and costs → stop at response → reconnect without duplicate action.
6. **Developer:** open failure → copy engine/data identities → inspect original choices and errors → export reproduction bundle without credentials.

These walkthroughs are hypotheses to test with users; no user interviews are claimed.

## Agent integration research boundaries

Official Codex MCP documentation supports local stdio integration and shared configuration across local clients [S14]. Claude Code provides its own authentication flow [S15]. The initial design lets those official clients authenticate and call Kiln tools. It does not require exposing subscription tokens to Kiln. The prior plan's provider sources remain relevant for billing and embedding; recheck those at release.

An external MCP connection does **not** reveal whether its parent agent is rate limited, authenticated by subscription, or simply idle. Therefore the GUI shows `waiting_for_controller`, and billing status is `unknown` or explicitly user-confirmed unless a supported official adapter provides evidence. Do not infer a quota error from a quiet terminal. This corrects the earlier implication that every external quota exhaustion could be automatically detected.

## Sources

Consulted 2026-11-03. Repository observations reference the named symbols above; they may change as M13 progresses.

- S1: [Tauri frontend channels](https://v2.tauri.app/develop/calling-frontend/)
- S2: [Tauri capabilities](https://v2.tauri.app/security/capabilities/)
- S3: [SQLite WAL](https://www.sqlite.org/wal.html)
- S4: [SQLite atomic commit](https://www.sqlite.org/atomiccommit.html)
- S5: [Svelte overview](https://svelte.dev/docs/svelte/overview)
- S6: [TanStack Virtual](https://tanstack.com/virtual/latest/docs/introduction)
- S7: [Vega-Lite encoding](https://vega.github.io/vega-lite/docs/encoding.html)
- S8: [Cockatrice game guide](https://github.com/Cockatrice/Cockatrice/wiki/One-minute-game-guide)
- S9: [W3C grid pattern](https://www.w3.org/WAI/ARIA/apg/patterns/grid/)
- S10: [W3C dragging alternatives](https://www.w3.org/WAI/WCAG22/Understanding/dragging-movements.html)
- S11: [W3C status messages](https://www.w3.org/WAI/WCAG22/Understanding/status-messages.html)
- S12: [W3C minimum targets](https://www.w3.org/WAI/WCAG22/Understanding/target-size-minimum.html)
- S13: [W3C text contrast](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html)
- S14: [Codex MCP](https://learn.chatgpt.com/docs/extend/mcp)
- S15: [Claude Code authentication](https://code.claude.com/docs/en/authentication)


## 2026-11-08 friend credential implementation research

This follow-up informed the durable credential foundation; it is separate from
the initial design-only review above. Primary sources checked on 2026-11-08:

| Source | Implemented consequence |
|---|---|
| [getrandom 0.3.4 fill](https://docs.rs/getrandom/0.3.4/getrandom/fn.fill.html) | Request 32 verifier bytes from the OS source and return an error on randomness failure. Reuse cached supported dependency; no custom RNG. |
| [subtle 2.6.1 ConstantTimeEq](https://docs.rs/subtle/2.6.1/subtle/trait.ConstantTimeEq.html) | Fixed 32-byte verifier-digest comparison. No claim of uniform SQL/request timing. |
| [OWASP single-use token guidance](https://cheatsheetseries.owasp.org/cheatsheets/Forgot_Password_Cheat_Sheet.html) | Random, role-bound, hashed single-use invitation; explicit 15-minute host-clock expiry and revocation. This source concerns reset tokens; applying its bearer-token properties to invitations is an engineering inference. |
| [OWASP server-side session token storage](https://cheatsheetseries.owasp.org/cheatsheets/Session_Management_Cheat_Sheet.html) | Store selector and SHA-256 verifier digest, verify on reconnect and recheck revocation/current assignment on every operation. No raw credential in durable idempotency responses. |

A client creates and saves its reconnect credential before joining; retrying both
exact credentials recovers the same member after a lost reply without storing a
recoverable raw secret on the host. SQLite IMMEDIATE transactions plus a unique
session/seat/assignment index serialize competing joins. Current tests exercise
actual competing local connections, restart and prepared-choice recovery. Those
checks do not prove TLS, rate limits, OS credential-store integration, projected
views or cross-device LAN delivery. These remain explicit W11 gates. See
[[Workbench Play Sessions#Durable friend credentials foundation — 2026-11-08]].


## 2026-11-08 live-view handle implementation research

The live-view slice uses the already cached `ring 0.17.14` implementation of
HMAC-SHA256. Its [primary API documentation](https://docs.rs/ring/0.17.14/ring/hmac/)
and cached crate source document key reuse and multipart contexts; [RFC 2104](https://www.rfc-editor.org/info/rfc2104/)
defines the HMAC construction. One key is prepared per projection and reused for
its current authorized object/stack mappings. Separate independently OS-random
host keys per membership prevent clients deriving mappings from reconnect tokens;
keys persist across reconnects/restart without per-revision retained maps. Handles
remain presentation identifiers: current principal/seat/revision checks authorize
every operation. This applies a standard library primitive to opaque labels;
it is not a TLS/pairing design or a replacement authentication protocol.

Repository inspection found owner snapshots include setup/source/deck metadata,
raw Debug stack targets and retrospective event text. Friend DTOs therefore are
constructed separately; current event/trace/replay owner projections are not
forwarded. Native `PlayerView::option_label` also used unrestricted object naming;
it now uses current native visibility to redact hidden/dead targets while keeping
explicitly authorized search names. Tests cover the changed boundary. These
findings motivate the remaining separate temporal-log and transport privacy gates;
a passing live projection is not an all-card/format/history certification.
