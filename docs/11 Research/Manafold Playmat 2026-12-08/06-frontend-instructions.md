# 06 — Frontend construction instructions

This is a file/component plan, not implemented code. All new files below are **proposed**. Preserve existing parent screen lifecycle until each replacement has parity tests.

## Proposed directory

```text
ui/src/workbench/playmat/
  model.ts                   read-only display model and local UI types
  normalize-owner.ts         SessionView -> display model
  normalize-friend.ts        FriendView -> display model
  normalize-replay.ts        ReplaySeekView -> display model
  owner-controller.ts        owner reads/mutations/recovery integration
  guest-controller.ts        native guest adapter, never owner access
  option-query.ts            current-context paging/filter state
  selection.ts               local selection + validity checks
  layout.ts                  deterministic seat/lane ordering
  TableShell.svelte          layout and landmarks
  TableHeader.svelte         session/mode/connection summary
  PhaseRail.svelte           informational current step
  PlayerMat.svelte           player resources, zones, lanes
  PlayerResources.svelte     life/mana/commander damage
  PermanentCard.svelte       visible card and state badges
  HandDock.svelte            authorized hand
  ZoneButton.svelte          labeled count and open action
  ZoneDrawer.svelte          ordered/paged visible zone
  StackRail.svelte           top-first entries and target text
  CombatOverlay.svelte      decorative SVG + text relation list
  CardDetail.svelte          current object + printed-data inspector
  DecisionDock.svelte        prompt and chooser dispatch
  ChoiceList.svelte          wrapper/reuse of existing ChoiceOptions
  ChoiceTargets.svelte      structured target choices
  ChoicePayment.svelte      complete plans/manual mode
  ChoiceCombat.svelte       attacker/blocker/damage prompt
  ChoiceCards.svelte        authorized selection/order/search
  ChoiceNumber.svelte       exact integer editor
  ChoiceModes.svelte        modes/order/replacement choices
  TableRecovery.svelte      pending/uncertain/disconnected states
  table.css                  scoped tokens, layout, responsive rules
```

Do not create all files as empty stubs. Add each when its work package needs it. Co-locate tiny presentation helpers when that avoids unnecessary indirection. Do not create a general-purpose component library, new router or global state framework.

## Component contracts

| Component | Inputs | Events | Must not do |
|---|---|---|---|
| `TableShell` | view model, local layout state, current decision state | open zone/inspect/change layout | Fetch engine data or select actions on mount |
| `PermanentCard` | visible object, selected/focused/offered marks | inspect, focus reference | Tap/cast from artwork click; parse rules |
| `PlayerMat` | player, ordered visible objects, resources | inspect/open zone/focus player | Infer shared life or attack legality |
| `HandDock` | authorized hand, counts, selected object | inspect/focus reference | Render hidden placeholders with actual private metadata |
| `StackRail` | ordered entries and selected reference | inspect entry/focus target | Reverse backend order without adapter contract; resolve automatically |
| `ZoneDrawer` | authorized current page, count, order description | page/filter/select/close | Fetch arbitrary libraries or sort intrinsic order silently |
| `DecisionDock` | coherent decision + option state + canAct reason | choose original option | Compute legal options or translate labels into actions |
| `ChoiceNumber` | min/max strings, entered text, resolved option | query exact number, choose resolved option | Derive index in JS or accept exponent notation |
| `TableRecovery` | adapter lifecycle and pending receipt status | recover/reconnect/conceal | Delete original receipt, issue new intent or concede |

Use explicit typed props/callbacks, Svelte 5 runes and keyed `{#each}`. No `any` casts to bridge generated type gaps. Exhaustive discriminated unions for internal lifecycle states. Card elements should be an `article` with separate buttons, never nested buttons or a clickable div containing competing click handlers.

## Normalization rules

1. Normalize only the supplied authorized DTO. Pure functions: no network, localStorage or side effects.
2. Preserve source order of stack and zones according to audited runtime contract. Add tests proving top-of-stack mapping for each adapter.
3. Normalize refs as typed keys; preserve original wire ref beside display label.
4. Map absent new projection fields to explicit unavailable state. Do not fill guessed values to make the new layout look complete.
5. Share safe primitive mapping, not a raw owner-to-friend conversion.
6. Preserve zero values distinctly from absence: zero life, zero counters, no priority and empty stack are legitimate.
7. Deep-frozen fixture inputs in tests detect accidental mutation. Production need not deep-freeze every large snapshot if it harms performance.

## Controller integration sequence

First keep `Play.svelte` as source of truth for session ID, viewer concealment, creation, automation and pending envelope. Render a read-only `TableShell` from its current view. Once parity holds, move read/query/mutation lifecycle into an owner controller without changing method names. Add guest controller independently around existing native functions. Integrate replay last.

Avoid two simultaneous pollers. The adapter owns read refresh scheduling and cleans up timers/subscriptions on dispose. Preserve native heartbeat lifecycle rather than using UI timers to substitute for it. Leaving a table must not cancel already committed Rust work or drop unresolved recovery state.

Recommended controller interface in documentation terms: `getView`, `getLifecycle`, `queryOptions`, `chooseOriginalOption`, `recoverPending`, `conceal`, `dispose`. Owner-only methods for handoff/automation/pause stay on owner controller, not the common renderer. Replay interface contains no mutation member at all.

## Choosing an option: required algorithm

```text
on explicit choose(index, capturedContext):
  reject if lifecycle is not ready or another mutation is pending
  reject unless capturedContext matches current authority/revision/decision
  verify index belongs to current returned options or resolved numeric result
  capture immutable wire payload using original index
  persist recovery identity through the mode's existing durable path
  set mutation mutex and pending UI before awaiting transport
  send once
  if acknowledged: retain receipt until recovery path marks it complete; reload view
  if definitively rejected: show reason and refresh; never auto-select replacement
  if outcome unknown: enter uncertain; retain original payload/key
  release mutex only when a safe next lifecycle state is established
```

A generic exact-index expert control can remain only if its current server validation is retained. The visual path should use fetched original options. No “first option must mean pass” assumption, even if current engine has that convention.

## Local state and persistence

Local ephemeral state: selected ref, hovered ref, open drawer, focused seat, active inspector tab, expanded attachments, scroll anchors and staged noncommitted selection. Clear authorization-sensitive data on concealment. Keep safe preferences: theme, text mode, card density, layout, motion/audio preference and per-user phase-stop settings only after backend support exists.

Never persist private cards, zone searches, option labels, screenshots or guest credentials in localStorage. Existing owner mutation receipts are a separately justified recovery store, not a general view cache. Namespace safe preferences by application version/user profile. Layout preference restoration must never reopen a private hand before explicit reveal.

## Keyboard and pointer behavior

- Tab traverses landmarks/actions in visual order: header → player summaries/board → hand → decision dock → stack/inspector. Provide “Skip to decision” and “Skip to hand.”
- Use a roving tab stop inside large card collections. Arrows move by visual row/column; Home/End move within collection; Page Up/Down scroll. Enter opens card actions/inspection; it does not cast automatically.
- Enter/Space activate a focused labeled choice button. No global Space-to-pass; it conflicts with scrolling and dialogs. Cmd/Ctrl+K continues existing command search; do not hijack it.
- Escape closes the innermost local surface and restores focus. It never concedes, passes, cancels paid costs or destroys a receipt.
- No hover-only content. Touch tap opens details/actions. Long press may offer a menu but a visible menu button provides the same functionality.
- Optional drag from hand only opens the same offered-action chooser; drop alone does not fabricate zone movement. Pointer cancel/lost capture must return to selection state.
- Focus never follows autonomous bot activity. Announce a concise new decision through a polite live region; announce errors/recovery promptly without reading every log line.
- If the selected object disappears, clear its actions, keep a plain “Object is no longer here” message if inspector open, and move focus to the nearest surviving object or collection heading.

Dialogs: accessible name, modal semantics, contained tab order, visible close button, inert background, return focus. Destructive confirmation names exact seat/action. Do not use native `title` as the sole explanatory text. Every icon button has a spoken label.

## Art, rendering and density

Reserve image aspect ratio to prevent layout shift. Use lazy loading outside immediate hand/board viewport and bounded prefetch. On error, render text card with name/type/cost/current stats; do not repeatedly refetch a failing URL. A selected card must remain actionable when all images are blocked.

Normal mode uses actual DOM cards. Virtualize large zone drawers and text lists with a tested focus strategy; keep a focused element mounted and expose total/position. For battlefield, begin with bounded visible rows and internal scrolling. Do not add virtualization until stress fixtures demonstrate a need; if added, offscreen targets remain reachable through search/decision list. Never omit objects from the state model merely because they are offscreen.

Grouping identical tokens is optional and presentation-only: group only when complete projected relevant states match, keep a visible count, and expand to individually selectable occurrence refs. Any offered distinct target or differing counters/tap/damage/controller/attachment excludes blind group submission. The safe first release does not group battlefield objects.

Compute relationship geometry in one animation-frame batch following layout changes. Avoid alternating DOM reads/writes per card. Observe container resize, not every animation frame forever. Disable overlay when unneeded. Cache only current authorized art and layout metadata; dispose observers and timers.

## Performance targets (proposed, not measured)

Use a release build on a recorded baseline machine and native webview. Standard fixture: four seats, 120 battlefield objects, 20-card hand, 30 stack entries, 300-card visible zone. Stress fixture: 1000 visible objects and 100 stack entries; larger snapshots must respect server limits.

Targets: p95 local selection-to-visible-feedback ≤100 ms; p95 snapshot-render completion ≤150 ms for standard fixture; drawer scroll has no repeated >50 ms main-thread tasks; 20 repeated open/close cycles show no monotonic retained-memory growth beyond documented image cache. Record sample count (at least 30), warm/cold state and exclusions. These are acceptance budgets, not performance claims. Separate network/engine time from renderer time; browser-only frame measurements do not prove native input-to-photon latency.

No new per-frame engine calls. Search debounce 200 ms. Do not fetch art for hidden or unmounted private objects. No arbitrary CSS `will-change` on every card. Honor reduced motion and inactive-window behavior.

## Error and compatibility behavior

| Condition | Required result |
|---|---|
| Structured presentation unavailable | Existing original-label choice list remains usable |
| New table metadata unavailable | Text/basic card view with unavailable labels |
| Option request fails | Clear loading, retain board, show Retry; no enabled stale options |
| New revision while selecting | Invalidate choices and staged refs; explain refreshed decision |
| Unknown mutation outcome | Block new mutation; recover original action |
| Disconnected | Public board can remain labeled stale; private concealment follows established policy; no queued move |
| Revoked viewer/seat | Immediate private purge; no continued stale inspector |
| Image failure | Text card; gameplay remains usable |
| Resource limit | Show server limit and supported recovery; do not silently truncate |
| Incompatible protocol | Update/reconnect message; fail closed on mutations |

## Review checklist for every component

Is all displayed information authorized? Does it distinguish unavailable from zero? Can keyboard/touch do the same thing? Does it preserve original option identity? Can it render empty, dense, loading, stale, failed and disconnected states? Can it be disposed without leaking timers/private data? Does opening it leave the engine unchanged? Can it work without card art? If any answer is no, the component is incomplete.
