---
type: design
status: implemented
tags: [policies, search, play-quality, audit]
updated: 2026-11-02
---

# Play Quality Audit

**What it is.** An audit of the decision-makers (greedy, [[Decision Sense]], [[D - Search AI]]) against what strong players agree on ([[High-Level Play Principles]]). Every finding was reproduced on real cards before it was fixed, and each one is now a position in the **blunder suite** (`tests/blunders/`). The suite fails if a policy makes that decision wrong again.

**Scope, honestly.** "Never a blunder" can't be proven for a game this size (MTG is Turing complete, [[MTG Complexity & Loops]]). What can be done: name each class of blunder, make it impossible or tested, and keep the list growing. The suite holds the decisions strong players agree on. The judgment calls (when to remove a mana dork, who the archenemy is) are listed as open gaps below, not tested as blunders.

## The blunder suite

`kiln-blunder/1` is a scenario board whose script stops at the decision under test, plus `avoid` (labels a policy must not pick) or `pick` (one of which it must pick), and a `why` with the rule or source. A trailing `*` matches a label by prefix.

```bash
kiln dev blunders --policy greedy          # or search (default), --iterations N
```

Tests: `kiln-testkit/tests/blunders.rs` (greedy piloting) and `kiln-search/tests/search.rs` (`search_avoids_every_blunder`). Both need the local card DB (Q25).

## Findings

Before = the code at `19b886b`, measured with the suite (greedy avoided 2 of 15, search 9 of 15). All 15 are avoided by both policies now.

| Position | Before: greedy | Before: search | Severity | Fix |
|---|---|---|---|---|
| `deluge-pays-all-life`: Toxic Deluge at 40 life vs a 1/3 | X = 40 (loses the game) | X = 40 (delegated) | Fatal | Greedy plays each X out to resolution and keeps the best position ([[#Look-ahead]]); sense calls X ≥ life `loses the game` |
| `pact-you-cannot-pay`: Pact of Negation on a Brainstorm with two lands | Casts it (loses next upkeep) | Passes | Fatal | Counters only for threats; a counter that can lose the game (Pact) only stops a loss or protects a win |
| `dont-counter-the-counter`: P3 choosing a target while P2 counters P1's winning Oracle | Oracle, by a hair (21 vs 20 points) | Oracle | Fatal | Sense: hitting an opponent's spell that fights another opponent's spell helps that opponent |
| `win-before-value`: Oracle (wins) or Rhystic Study, mana for one | Rhystic Study (higher MV) | Oracle | Fatal | Greedy dry-runs castable cards that can win (`win_game`) and takes a win first |
| `stifle-the-oracle-trigger` | Passes (it only countered spells) | Stifles | Fatal | Abilities count as counter targets |
| `pact-protects-own-win`: Pact to save one's own Oracle | Casts it | Casts it | (a regression the first Pact rule caused, caught by this position) | `Threat::AimsAtMyWin`: Pact is free when the game ends first |
| `force-on-a-cantrip`: Force of Will on Brainstorm | Casts it | Passes | Serious | Counters only for threats ([[#Threat assessment]]) |
| `let-the-counter-resolve`: a second Counterspell after P2's | Casts it | Passes | Serious | Same |
| `ad-nauseam-stops-after-one`: at 40 life | Stops after one card | Stops (delegated) | Serious | Repeat while one more round beats stopping on four sampled library orders and never drops below 5 life |
| `tutor-the-missing-piece`: Demonic Tutor with Oracle in hand | Force of Will (option 0) | Swamp (noise) | Serious | Engine: tutored cards were invisible to the searcher ([[#Engine bugs found]]); greedy finds the other half of a win, then cards castable soon |
| `pay-keeping-colors-open`: paying {1}{B} with both Swamps | Both Swamps | Both Swamps (delegated) | Serious | Payment keeps the most colors available |
| `brainstorm-puts-back-the-counter` | Puts Counterspell back (first card) | Same (delegated) | Serious | Put back the least valuable first (the last placed ends on top, CR 701.22a) |
| `remora-tax`: tapping out for Mystic Remora's {4} while P2 has a win next turn | Pays | Pays (noise: 0.565 vs 0.543) | Serious | Pay an opponent's tax only if what it stops hurts, or it costs at most {1}; search keeps its guide's pick within noise ([[#Search]]) |
| `mana-rock-before-spell`: Sol Ring and Rhystic Study on three lands | Rhystic Study (one spell) | Sol Ring | Moderate | Mana-positive rocks right after the land drop |
| `ritual-with-nothing-to-cast` | Casts Dark Ritual | Passes | Moderate | Sense: a ritual with nothing else to spend on is `wasted mana` |

## What changed

### Threat assessment
`sense::stack_threat` plays the stack out with everyone passing on a determinized copy. `Loses`: an opponent wins or the player is out. `AimsAtMyWin`: it targets the player's own spell or ability that can win. `AimsAtMe`: it harms the player's own permanent, spell or self. `None`: everything else (Sol Ring, a cantrip, someone else's fight). Greedy counters `Loses`, `AimsAtMyWin` and, unless the counter itself can lose the game, `AimsAtMe`. Search's playouts use `sense::text_threat`, the rules-text version (the top object has a `win_game`, or aims harm at the player's things).

### Look-ahead
`sense::settle` plays an option out on a determinized copy with nested greedy pilots (no look-ahead of their own, so dry runs never nest) until the stack is back below a depth, and `eval::evaluate` (moved from `kiln-search`) scores the result.
- **Numbers (X):** the first 25 values and the maximum; the best position wins, ties go to the smallest X. Without look-ahead (sense off, nested pilots): the largest X that isn't a folly.
- **Repeat (Ad Nauseam):** one more round on four sampled library orders; it continues only if none dies or drops below 5 life and the mean beats stopping.
- **Win now:** at priority, piloting greedy dry-runs castable cards that can `win_game` and scores a dry-run win above everything.
- **Empty-library wins:** with one's own Oracle (or its trigger) on top, a library-emptying spell (Consultation, Tainted Pact) is cast in response, and Tainted Pact's "you may put it into your hand" is declined while a win off an empty library is held.

### Development and resources
- Mana-positive rocks (a {T} mana ability that makes at least the card's mana value) are cast right after the land drop.
- Tutors: the missing half of an empty-library win first, a land while short, then cards castable within about a turn over costlier ones.
- Mulligans: keep one to five lands, two to five mana sources counting cheap rocks and dorks, and at least one other spell. After two mulligans, keep anything with a source.
- Payment: among equal plans, the one that leaves the most colors open.
- Taxes: pay an opponent's "unless" or "if you do" only if what it stops is harmful to the player or it costs at most {1} (Rhystic Study yes, Mystic Remora and Smothering Tithe no). One's own "pay or lose" is always paid.
- Blocking counts commander damage (21 from one commander, CR 903.10a) as lethal, in greedy and in sense.

### Search
- **The guide's pick stands within noise.** Search overrules its guide only when the best option's mean beats the guide's by more than one standard error of the difference (playout variance, integer arithmetic). A flat margin was tried first. It cost the alpha-strike puzzle, where "attack now" beats "attack later" by only 33 thousandths, consistently.
- Real-game decisions search skips go to the guide built for piloting (dry runs), while playouts and priors keep the cheap guide (`SearchPolicy::with_guide`).
- Tutor options that are copies of the same card count once, so the eight options search weighs are different cards.

### Engine bugs found
- `PlayerView::card` hid library cards even while the player was searching that library. Tutors, Brainstorm and scry orderings were all chosen blind (greedy took option 0; search's labels were right but every heuristic saw nothing). The cards a viewer's own pending choice offers are now visible (CR 701.23a). The option labels already named them.
- `determinize` redealt those same cards. Offered cards now stay as they are.
- `PlayerView::commander_damage(source, player)` exposes public commander damage (CR 903.10a).

## Measurement

| Check | Before | After |
|---|---|---|
| Blunder suite, greedy piloting | 2/15 | 15/15 |
| Blunder suite, search (32 iterations) | 9/15 | 15/15 |
| Puzzles, search: win now / stop the win | 8/9, 5/5 | 8/9, 5/5 |
| Puzzles, greedy | 2/9, 4/5 | 4/9, 5/5 |
| Fuzz, 200 real-deck pods (mixed and greedy) and 2,000 synthetic, invariants and views | — | 0 violations, 0 divergences, 0 panics |
| Workspace tests | 164 pass | 164 pass |

| Ladder: Najeela mirror, 2 search vs 2 greedy seats, 200 games | 82% search share (M9, 100 games) | 78.5% (43.0% + 35.5%), against a stronger greedy; bar ≥ 70% |
| Cost: 800 greedy games (`m6-ab`, 2 threads) | 17.8 s | 22.5 s (1.26×) |
| Cost: 20-game ladder (2 search seats, 2 threads) | 104 s | 137 s (1.32×) |

The cost is the dry runs: threat checks when a counter is castable, win checks for cards that can win (cached per turn, step and stack depth), and the X and repeat look-aheads.

## Open gaps (not blunders, still weaknesses)
These are judgment calls the sources describe but the policies don't make well. They aren't in the suite because strong players disagree on the exact cases.

| Gap | Principle | Where | Q |
|---|---|---|---|
| Greedy answers threats itself even when a player later in turn order holds an answer | Sugihara: make later players spend first | `sense::stack_threat` assumes everyone passes | Q45 |
| Removal fires at the first opponent creature of the right type; attacks go to the lowest life | Kaylani: hold removal, hit what leads to a win; identify the archenemy | `GreedyPolicy::cast_score`, `attack` | Q46 |
| Search's evaluation scores life, cards and permanents; not mana, tempo or assembled combo pieces | McGuinness: the stack matters more than the board | `eval::evaluate` | Q47 |
| Combat ignores first strike, deathtouch and trample; attacks ignore the crack-back | — | `GreedyPolicy::attack`, `block` | Q48 |
| Greedy picks the first mode, color, player and trigger order | — | `GreedyPolicy::decide` | Q48 |
| Card value is mana value (Force of Will 50, Gaea's Cradle 5) | Sperling: value is what a card leads to | `GreedyPolicy::keep_value` | Q47 |
| Deep combos (Walking Ballista + Heliod) are beyond search's horizon | — | known since M9; playbooks cover them | — |

## Related
[[High-Level Play Principles]] · [[Decision Sense]] · [[Measuring Play Quality]] · [[D - Search AI]] · [[A - Baseline Policies]]
