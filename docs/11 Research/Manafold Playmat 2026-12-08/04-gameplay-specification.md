# 04 — Gameplay coverage and interaction contracts

This is the central functional specification. Every current `DecisionKind` in `crates/kiln-engine/src/decision.rs` is covered below. All controls are views over original legal option indices. **A selection in the browser is not a completed game action.** Only authoritative acknowledgement advances the game.

## Universal interaction model

1. User selects an object, player, zone or stack entry. Selection is local and reversible.
2. Adapter requests options filtered by that structured reference and current decision/revision. Selecting a card never casts, taps or activates it by itself.
3. Decision dock explains the prompt and presents relevant offered options. If several abilities, costs or targets apply, display separate exact choices. Do not guess the intended action.
4. User activates a labeled option/confirm button. Capture immutable session/viewer/generation/revision/assignment/decision/index identity.
5. Disable all mutations while the request outcome is pending. Keep read-only inspection available unless privacy changes.
6. On acknowledged success, fetch/accept the new authoritative view; invalidate old options and staged choices. On uncertain outcome, recover the same original request. On stale decision, refresh and require a new user choice.

Graphical selection and generic options must produce identical wire choices. A card highlight indicates an option is present in the **loaded result**, not that all unhighlighted objects are illegal. Before declaring an object unavailable, query its reference or use a server-provided complete eligibility set. Empty filtered pages with `next_offset` are not the end.

Escape closes local menus/selections. It **does not cancel an in-progress spell or roll back accepted cost/target choices**. If Rust has no legal cancel option, show the remaining decision and allow completion. No invented Cancel transaction.

## Exhaustive current decision map

`Dxx` IDs are stable acceptance identifiers. Rust enum names are exact at audit date. Presentation groups are hints; when metadata is incomplete, use full original labels. Rule citations displayed to users come from the engine, not hard-coded UI strings.

| ID | DecisionKind | Required UI | Exact behavior / edge case |
|---|---|---|---|
| D01 | `Mulligan` | Opening-hand sheet with Keep and Mulligan | Display engine mulligan count/rule context; do not hard-code free mulligans or starting life from format name |
| D02 | `BottomCard` | Authorized hand, remaining count | Choose one original card option at a time; never send a client-built array unless future server contract supports it |
| D03 | `Priority` | Cast/play/activate groups and Pass priority | Distinguish active player from priority holder; only offered actions enabled |
| D04 | `ChooseTarget` | Target prompt, valid candidates, numbered slot | Player/object/stack targets; explicit “No more targets” only if offered; source and slot visible |
| D05 | `PayMana` | Complete payment-plan cards + manual choice | Show every source/contribution and pool spend; original option submits plan; no client auto-tapper |
| D06 | `ManaStep` | Source/pool buttons and remaining cost | Each activation/spend is one offered step; colorless differs from generic; no arbitrary tap |
| D07 | `DeclareAttacker` | Current creature, available defenders, Do not attack | Targets may include planeswalkers; one engine choice at a time; no inferential mass attack |
| D08 | `DeclareBlocker` | Current blocker, legal attackers, Do not block | Show existing graph and restrictions from backend; avoid name-only matches |
| D09 | `AssignDamage` | Source, remaining damage, offered recipients | Current engine chooses next point; do not submit an invented allocation vector |
| D10 | `Discard` | Authorized hand with remaining count | Mandatory choice cannot be dismissed to skip; refresh after each accepted discard |
| D11 | `LegendRule` | Candidates with “Keep this permanent” | Explain retained versus removed; selection is the one to keep |
| D12 | `CommanderZone` | Commander and relevant zone, explicit alternatives | Do not auto-return commander; use offered labels for destination/timing |
| D13 | `Optional` | Full effect prompt with explicit accept/decline meaning | May, if-does, unless, kicker, repeat and tap-or-untap; never universal Yes/No without context |
| D14 | `ChooseCard` | Purpose-aware zone chooser | Search, sacrifice, exile, ordering, take, return, battlefield, graveyard, counters, copy, enchant, opening action or tap cost |
| D15 | `ChooseMana` | Mana-symbol choices with text | Distinct outcomes; no color inference from card frame |
| D16 | `ChooseName` | Searchable original name options | Preserve “name not in this game” semantic if offered; arbitrary typed name is not a choice |
| D17 | `ChooseNumber` | Exact integer input and offered range | Parse decimal/BigInt, request Rust numeric mapping, then choose returned index; no JS arithmetic on u64/i64 |
| D18 | `ChoosePlayer` | Seat cards with exact option linkage | Seats can include non-opponents if engine offers; control and ownership remain distinct |
| D19 | `ChooseAttacked` | Defender choice for entering-attacking creature | Separate from declaration; planeswalker references supported where offered |
| D20 | `Vote` | Proposal list, chooser and extra-vote context | Optional extra vote can decline; preserve privacy if future protocol makes votes secret |
| D21 | `ChooseColor` | Symbols + color names | No color-only labels; use engine options |
| D22 | `ChooseMode` | Mode text and selected/remaining context | One choice at a time; “Done” only if offered; options may change after each choice |
| D23 | `OrderTriggers` | Pending triggers + projected stack order | Explicitly show “next placed on stack”; last placed resolves first; do not reverse labels blindly |
| D24 | `ProposeShortcut` | Offered loop counts and continue normally | Never invent infinity, run an unbounded client loop or treat suggestion as consent |
| D25 | `RespondShortcut` | Proposal, accept or offered shorter count | Mandatory endless-loop wording from engine; no frontend draw declaration |
| D26 | `ChangeTarget` | Current target and replacement candidates | Keep target is an explicit option; copied spell is distinct from original |
| D27 | `ChooseReplacement` | Effect source, description, choose next | Refresh after each application; don't pre-sort based on a guessed benefit |
| D28 | `ChooseCost` | Normal/alternative costs with full text | Show cast source zone and cost choice; never combine mutually exclusive alternatives locally |
| D29 | `ChooseSymbolPay` | Symbol and legal payment alternatives | Mana, two generic, or life as offered; do not treat Phyrexian life payment as always legal |

CI must compare the actual Rust enum inventory to a maintained decision coverage fixture. A newly added decision fails coverage review until it has a generic fallback fixture and a documented presentation plan. Unknown `kind` with compatible option wire shape renders the universal chooser. Unknown/incompatible wire schema fails closed with an update message; it must not be cast to a familiar kind.

## Card-purpose subcases for D14

Every current `CardPurpose` must have explicit prompt and fixture: `Search`, `Discard`, `Sacrifice`, `Exile`, `PutOnTop`, `PutOnBottom`, `Take`, `ReturnToHand`, `PutOntoBattlefield`, `PutIntoGraveyard`, `PutCounters`, `Copy`, `Enchant`, `BeginOnBattlefield`, `Tap`.

Search results are authorized temporary information. They need not have reusable board references. Render original option identities without inventing library object IDs. On completion, viewer change, reconnect or loss of permission, purge search cards from DOM, inspector, preview, cache and accessibility tree.

For ordering, show placement direction explicitly. A “next card placed on top” sequence can make the last selected card topmost. The service must provide direction/purpose context; if missing, retain the engine's complete labels rather than presenting a potentially reversed drag reorder UI. Drag ordering is enhancement only and must translate to exactly the sequential server decisions, with preview/confirmation at each supported boundary.

## Zones and information

| Zone/surface | Information required | Operations |
|---|---|---|
| Hand | Own/authorized cards, public count for others | Inspect; offered cast/play/choice; local presentation ordering |
| Library | Public count; authorized known top/look/search window | No free draw/shuffle/reorder; reveal only via authorized projection |
| Battlefield | Controller, owner if different, visible current characteristics, counters, tap, damage, relationships | Offered activation/target/combat; local organization only |
| Graveyard | Ordered visible cards per owner; current permissions | Offered casts/targets/choices; filtering cannot change rules order |
| Exile | Visible cards, hidden count, authorized permissions and linked source | Never reveal face-down identities or decode permissions from Oracle text |
| Command | All supported commanders, tax/cast count when projected, other command objects | Offered casts and zone decisions; partner commanders separate |
| Stack | Unique occurrences, source/controller, ordered targets, modes/X where projected | Offered response/target; inspect; no unconditional Resolve |
| Temporary choice window | Authorized looked-at/search options, purpose and remaining | Only current decision actions; purge when authorization expires |
| Player/team resources | Life, poison, mana and supported counters/statuses | Read-only; engine actions update values |

Owner analysis can intentionally inspect more than a player. Display persistent “Owner analysis” identity. Hot-seat concealment prevents accidental shoulder-surfing but is not isolation from the host filesystem. Friend/spectator mode never receives owner analysis data.

## Priority and phases

Display full current step names: Untap, Upkeep, Draw, First main, Beginning of combat, Declare attackers, Declare blockers, First-strike damage, Combat damage, End of combat, Second main, End step, Cleanup. Backend may skip/repeat steps or grant extra turns/combat. Treat this as an observed sequence, not a client timer.

Untap usually is not a normal priority window; cleanup can create additional decisions. Never equate visible current step with permission to act. `priority_seat = null` is meaningful. The deciding player, controlling player and active player can differ. At a mandatory resolution choice, title the dock for that choice instead of saying “Your priority.”

Default pass button submits exactly the offered pass option. “Go to combat/end turn” is not a direct phase setter. Do not add these shortcuts until Rust offers bounded yield semantics that stop for relevant decisions, changed stack, configured stops, permission changes and disconnect. A future yield capability must be visibly armed, cancelable, session-bound and off by default. Selection, hover, tab switching and timeout never pass priority.

## Casting and costs

A typical sequence may involve priority → cast → alternate cost → X/modes → targets → optional/additional costs → payment → stack. The engine chooses the actual sequence. The UI displays the current step and previously acknowledged public choices; it must not impose a universal wizard order that contradicts Rust.

Support split/adventure/transform/modal faces via engine-offered cast options and visible face metadata. Inspector face browsing is read-only; choosing another image does not transform or choose a spell face. Flashback/escape and casts from exile/library/graveyard use the same legal option path. “Playable” art glow cannot imply legality beyond the current complete data.

Payment presentation must handle hybrid, Phyrexian, generic/colorless distinctions, restrictions, alternative/additional costs, sacrificing/discarding/tapping, convoke/delve/improvise where supported, and X. If the DTO lacks explanatory detail, full original option labels are the authoritative fallback. Mark `details_omitted` honestly; never render a partial plan as complete. Choosing a plan commits only the engine's current offered action, not an invented entire spell transaction.

## Combat

Keep an explicit graph of attacker → defender and blocker → attacker, from the authoritative view. Blocked status persists when blockers leave if engine says so. Multi-block, menace, must-attack/block, costs, vigilance, first/double strike, deathtouch, trample, damage prevention and redirection are rules-engine concerns. Show the resulting legal options and projected state.

Current damage selection can be one point at a time. Provide a clear repeated-choice control with remaining count, but require an acknowledged new decision before the next choice. Do not silently accelerate by sending many old indices. A later bulk-allocation UI needs a new server-validated contract or a user-approved bounded sequence that revalidates every decision; it is not part of the first release.

Attacks at planeswalkers must name the object and its defending player. Battle targeting requires new support if absent. Missing target projection cannot be replaced by an arrow to the controller alone. Combat damage preview, if added, must be labeled a Rust-generated preview with revision; never a JavaScript prediction treated as fact.

## Triggers, replacement effects and special state

Display simultaneous-trigger owner/order context. State-based actions can cause choices with no priority; keep the board and prompt synchronized. Legend choices, commander movement, replacement order and copied target changes must not be hidden inside a generic “Continue.” Counters and continuous effects are reflected from current engine characteristics; no local layer evaluator.

Tokens/copies remain distinct occurrences even if name/art match. Attachments, control changes, phased-out objects, face-down objects, merged/meld objects and transforming cards need explicit projected state. Where support is missing, mark the mechanic as unsupported in the coverage gate. Do not compensate with a manual “fix” button in a rules-enforced match.

## Session lifecycle

- Opening: validate engine/data/deck coverage before start; disclose unsupported cards. Follow current setup flow rather than inventing a new deck service.
- Hot-seat: clear hand, choices, inspector, search, logs and hover state before showing the next seat's reveal screen.
- Human/Rust/external seats: show assigned controller. Existing Rust automation is explicit and bounded; preserve its stop behavior. Never silently substitute a policy after disconnect.
- Concession: available to the authorized seat independent of priority when backend permits; name the seat and confirm. Closing window/disconnecting is not concession.
- Elimination: show authoritative outcome; do not remove a player's objects or end the match based solely on client life math.
- Pause: separate stopping replay animation, pausing local automation and pausing the actual session. Button text must identify which occurs.
- Replay: immutable timeline; no mutation controls. Seeking clears stale selection if references no longer exist. Opening an inspector pauses existing playback as appropriate.
- Undo: first release has no invented match undo. Analysis branches are separate sessions when supported. Future shared rewind requires server policy, consent, hidden-information treatment and journaled outcome.
- Unsupported/loop/resource limits: show exact service reason and recovery/support action. Never claim winner or completed game from a renderer exception.

## Long-tail completeness ledger

Before claiming full Magic gameplay, audit these families against pinned rules/card data: variable/modal and additional costs; alternate zones and permissions; permanent/spell/ability copies; control of another player's turn; revealing/looking/searching and hidden-zone ordering; all counters and player resources; continuous effects/layers; attachments/equipment/auras; face-down and transforming objects; meld/merge; phasing; replacement/prevention/redirection; extra/skipped turns/phases; loops/shortcuts; alternate win/loss/draw; Commander identities/tax/damage/partners; team rules; limited deck rules; mechanics needing secondary boards such as dungeons; new card types and mechanics.

For each family record four independent columns: engine support, projection support, interaction support, verified scenario. “Has a badge” does not satisfy any engine column. The existing repository excludes some casual variants, ante, acorn and digital-only mechanics; preserve those declared exclusions unless scope is explicitly expanded. The UI architecture should allow new counters/zones/decisions without pretending they already exist.
