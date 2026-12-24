# 08 — Acceptance suite and evidence requirements

This suite is **specified, not executed**. Documentation checks for this dossier do not establish application correctness. Test fixtures must use the actual Rust runtime for rules/authorization/recovery claims; synthetic DTO fixtures are appropriate for visual and layout states only.

## Test layers

1. Rust engine scenarios establish legal decisions and deterministic outcomes.
2. Rust runtime/protocol tests establish projection, authorization, exact identity and recovery.
3. Pure TypeScript adapter/controller tests establish mapping and request race handling.
4. Existing DOM/native-bridge workflows establish UI events reaching the real service.
5. Browser/native graphical tests establish layout, focus, keyboard, touch and art failure.
6. Manual assistive-technology and cross-device checks establish claims automation cannot prove.

Do not replace layer 1–4 tests with snapshots of mocked data. Do not infer screen-reader acceptance from an empty accessibility-error report.

## Functional scenarios

| ID | Setup and action | Required result |
|---|---|---|
| A01 | Four-seat opening, human seat reveals hand | Only authorized hand visible; Keep/Mulligan match Rust options; no mutation on reveal |
| A02 | Take mulligan then bottom required cards | Remaining count updates from server; each chosen card maps to original index; no client batch |
| A03 | Two identical named cards in hand | Inspect/cast selects correct occurrence; no name-key collision |
| A04 | Cast instant during opponent priority window | Active and priority seats differ visibly; legal response uses correct decision |
| A05 | Spell needing modes, X, targets and costs | UI follows actual engine order; no assumed wizard sequence; final trace matches chosen indices |
| A06 | Payment with pool mana and two source activations | Full plan displayed; accepted plan matches sources/spend; no independent UI tapping |
| A07 | Manual payment and hybrid/Phyrexian alternatives | Only offered steps selectable; life/colorless/generic accurately labeled; remaining cost updates |
| A08 | Multiple targets including stack ability/player/object | Correct typed refs, slot count, optional stop only when offered; duplicate source abilities separate |
| A09 | Copy spell then change/keep targets | Copied occurrence distinct; retained target choice explicit |
| A10 | Search hidden library, choose, then end search | Only authorized results shown; temporary identities removed from inspector/DOM/cache afterward |
| A11 | Scry/order top/bottom with three cards | Displayed final ordering agrees with Rust replay; no inversion from UI order |
| A12 | Mandatory discard, sacrifice, legend choice | Correct purpose and keep/remove semantics; Escape cannot bypass decision |
| A13 | Commander moves zones and later recasts | Optional movement honored; tax and damage use projected commander rules identity, not transient ref |
| A14 | Attack two opponents and a planeswalker | Text and lines identify exact defenders; sequential original choices; no arrows falsely targeting controller |
| A15 | Multiple blockers and blocker leaving combat | Current graph and blocked state match engine; removed blocker doesn't imply unblocked |
| A16 | First/double strike and trample assignment | Exact engine recipients/remaining values shown; no JS damage calculation |
| A17 | Simultaneous triggers, then replacement choices | Placement and resolution order clear; options refresh between accepted decisions |
| A18 | Optional repeat, vote, choose color/name/player | Full context; every current family usable; decline only where offered |
| A19 | Numeric range near i64 limits, option count >2^53 | Exact decimal preserved; Rust resolves index; no precision loss/exponent acceptance |
| A20 | Loop proposal and response | Counts are offered values; consent explicit; no local infinite execution |
| A21 | Attachments and control change | Owner/controller distinct; all objects independently inspectable/targetable; relation follows current view |
| A22 | Face-down card and hidden exile | Public back/count only; authorized identity never leaks to other viewer or image request |
| A23 | Elimination, concession, draw/complete result | Engine outcome shown; close/disconnect does not concede; confirmation names correct seat |
| A24 | Replay seek across cast/combat/elimination | Correct immutable boundary; mode label; no mutation; original artifacts unchanged |
| A25 | Every current DecisionKind and CardPurpose fixture | Specialized or generic chooser present; each can submit an offered option; no unreachable branch |
| A26 | New compatible unknown decision kind | Full generic labels usable; unknown wire schema instead fails closed |
| A27 | No projection capability / old service | Usable current-protocol text board; unavailable values not zero; no speculative API call |
| A28 | No card images or fonts network access | Layout stable, cards/actions/text complete; no retry storm |
| A29 | Board exceeding runtime bound | Explicit resource-limit error; no silent omissions or false game result |
| A30 | Rust-policy/external-agent seat and hot-seat handoff | Correct controller label, explicit bounded automation, private purge before reveal |

Some fixtures require engine work absent today. Mark these blocked by engine/projection; do not replace them with fabricated successful mocks and report gameplay support.

## Race, recovery and privacy scenarios

| ID | Fault injection | Required result |
|---|---|---|
| A31 | Double-click/hold Enter on a choice | One durable gameplay intent; no second request after rerender |
| A32 | Drop response after service commits choice | New choices disabled; recovery uses identical request/key; choice applied once |
| A33 | Lose request before service receives it | Same original recovery request eventually commits or definitively rejects; no new intent |
| A34 | Change revision while option query in flight | Late result ignored; new context queried; no stale enabled choice |
| A35 | Search A slow, search B fast | B stays visible; A cannot replace it |
| A36 | Page filter yields zero rows and next cursor | Continue possible; not labeled as zero legal moves |
| A37 | Refresh/reopen while pending receipt exists | Recovery shown first; no silent deletion or duplicate action |
| A38 | Owner receipt storage failure before send | No new action sent without durable recovery guarantee; actionable error |
| A39 | Guest native pending/staged storage state | Mutation blocked; native recovery path preserved |
| A40 | Change workspace/session/viewer while requests pending | Old replies cannot populate new board; unresolved receipt retained in correct context |
| A41 | Revoke friend membership or replace seat assignment | Immediate concealment; old actor cannot act; reconnect reauthorizes |
| A42 | Spectator crafts owner method or seat override | Rust transport rejects; frontend omission alone insufficient |
| A43 | Hidden opponent card has unique canary name/art URL | Canary absent from wire/DOM/ARIA/logs/storage/image requests/errors |
| A44 | Gain control of player after earlier private event | Earlier event-time hidden log remains inaccessible unless explicit policy allows it |
| A45 | Card blinks or token replaced with same name | Old selected reference cannot act on new occurrence |
| A46 | Source leaves but triggered ability remains | Stack entry persists with safe last-known source description and unique identity |
| A47 | Window hidden, reconnecting or orientation changes | No action automatically chosen; local presentation stable; native heartbeat unchanged |
| A48 | Service restart with prepared choice | Runtime reconstructs/reconciles; UI cannot issue conflicting choice until resolved |

## Visual fixture catalogue

Create deterministic synthetic **visible** DTO fixtures named `opening-four`, `priority-response`, `target-player-object-stack`, `payment-many-sources`, `combat-multi-defender`, `trigger-order`, `graveyard-long`, `hand-twenty`, `attachments-control`, `face-down-public`, `commander-partners`, `spectator`, `hotseat-concealed`, `uncertain-recovery`, `ended`, `dense-1000`, `old-capabilities` and `text-only`.

Capture each relevant fixture at 1440×900, 1280×800, 1024×768, 800×600, 640×500, 390×844 landscape/portrait equivalent, and 320×568. At minimum capture opening, combat, payment, zone drawer and recovery at all sizes; other fixtures at desktop and phone. Test 200% text zoom and 400% browser zoom/reflow. Use dark/light and reduced motion for representative captures.

Visual checklist:

- Table dominates the screen; local hand and current decision are easy to locate.
- Seat order stable; active, priority, deciding and controlling roles distinguishable.
- No content overlaps or hides primary choice, stack count, confirmation or error.
- Cards remain upright/readable; tap transformation does not rotate text or enlarge hitboxes unpredictably.
- Compact objects can be inspected without hover. Selected/focused/targeted states are distinct without color dependence.
- Long names, negative/large life values, multiple counters and 30 stack entries do not break layout.
- Safe areas and virtual keyboard don't obscure input or submit.
- Scrolling a mat/zone does not accidentally move whole page or change selection.
- Low density feels intentional; dense boards scroll rather than shrink into illegibility.
- No reference logo/fonts/ornamental branding copied; colors and layout match 03.

Save captures plus viewport/device/theme/fixture/build metadata. Reference image comparison is qualitative inspiration only, never a pixel-similarity objective.

## Accessibility tasks

Using keyboard alone: reveal own hand, inspect a card, choose an offered cast, select target, pay cost, pass priority, inspect stack, navigate opponent graveyard, recover uncertain action, and close a drawer with focus restored. Repeat a complete decision using touch without dragging.

Using VoiceOver on native macOS: identify whose turn and priority it is, distinguish two identical cards, hear current card stats/tapped/damage, navigate stack resolution order, understand a mandatory choice, and verify concealed information is not announced. On another supported platform, test an appropriate screen reader when that platform ships. Record exact OS/webview/AT versions and actual task outcomes. Test reduced motion, high contrast/forced colors where available, and text-only art failure.

## Meaningful checks and commands

From repository root, use existing tooling after inspecting its current arguments and prerequisites:

```sh
cargo run --offline -p kiln-protocol --example export_workspace -- --check
npm run check --prefix ui
npm run build --prefix ui
cargo test --offline -p kiln-protocol -p kiln-runtime -p kiln-service -p kiln-friends
cargo test --offline --workspace
```

Protocol generation (without `--check`) is a deliberate implementation step when Rust DTOs change. Do not hand-edit generated TypeScript to make checks pass.

Existing targeted UI scripts include `tools/workbench-smoke/choice-presentation.cjs`, `board.cjs`, `dom.cjs` and `desktop.cjs`. Read invocation conventions first. `desktop.cjs NEW_OUTPUT_DIRECTORY` exercises the browser plus real native bridge/service and requires built artifacts, card DB and installed browser. Use a unique private output directory. Native build command from current documentation:

```sh
cargo build --offline --release --manifest-path ui/desktop/Cargo.toml
```

Tests may be expensive; run focused tests during each task and required broad checks at integration boundaries. A failure due to missing dependency/database/platform is recorded as blocked, never transformed into passing evidence. Do not replace normal TLS or OS security to force a visual test.

## Evidence record and gates

Each result records scenario ID, code revision/dirty diff, engine/data identity, fixture seed/setup, platform, command/steps, expected result, actual result, pass/fail/blocked and artifact path. A renderer screenshot proves appearance at one state, not a legal transition. A passing simulated game proves its covered rules, not the whole card pool.

R1 requires A01–A12/A17–A20/A23–A30 wherever engine-supported, all A31–A48 applicable to shipped modes, current fields parity, all decision fallback fixtures and basic device/accessibility checks. R2 additionally requires rich projection-dependent scenarios A13–A16/A21–A22 and their security tests. Missing engine support remains explicitly blocked even if R1 is released.

Final full-target acceptance requires the long-tail ledger in 04 with all in-scope mechanics either verified or a user-accepted scope exception. Performance targets from 06 must have measured evidence. Cross-device friend play and native screen-reader tests cannot be waived by a DOM pass.
