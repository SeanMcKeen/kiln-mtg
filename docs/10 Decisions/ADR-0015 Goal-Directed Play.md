---
type: adr
status: proposed
decided:
supersedes:
tags: [adr, ai, policies, search, evaluation]
updated: 2026-11-03
---

# ADR-0015: Goal-Directed Play

## Context
[[Decision Model R&D]] measured the pilots against real cEDH:
- Greedy pods run 12 rounds and search pods 8, where real pods mostly end in rounds 3–8.
- No seat-1 edge (real: 35–40% vs 10–15%).
- 85–97% of wins by life.
- 0 of 6 known-answer swaps distinguishable from zero. Demonic Tutor for a basic Swamp measured +2.7 pp.

The causes are in the policies, and two of them are in accepted decisions:
- **[[ADR-0014 Search AI Design]], Guards:** "an ability is activated at most once a turn (as greedy does)". With greedy's identical rule, this blocks every repeated-activation combo the fixture decks carry: Basalt Monolith, Isochron Scepter, Kiki-Jiki, Walking Ballista.
- **ADR-0014, Values:** unfinished positions are scored "by the searcher's share of life, cards, lands, permanents and creature power". That evaluation has no term for mana, win lines or threat (Q47), and it decides most search values, because playouts stop after about 100 choices.

The rest is policy code that no ADR fixes: no goal model, determinization that forgets known library positions, a binary prior.

## Options
1. **Keep the guards, add knowledge.** Win lines and a better evaluation, still once a turn. This doesn't work: a line that needs two activations still can't run.
2. **Replace the guards with a progress budget, add win lines, then tune the evaluation** (this ADR).
3. **Learn the policy end to end.** Self-play reinforcement learning or expert iteration with a network. Premature: the search it would learn from can't execute combos, and the published MTG agents report mixed results ([[Decision Model R&D]]).

## Decision
Option 2, in the phases of [[M13 Goal-Directed Play]]. When the corresponding phase lands, it supersedes these two clauses of ADR-0014; ADR-0014's tree, PUCT, determinization service and budgets stay.
- **Guards.** An ability may be activated repeatedly within a step while each activation improved the player's public position and isn't a folly ([[Decision Sense]]). A per-step budget bounds zero-progress loops (Q37). The per-turn search cap yields to a pending loop shortcut (CR 732.2a). (13.1)
- **Values.** Evaluation v2 adds per-player win-line progress, untapped mana and a concave life term, all from information the evaluating player may see. (13.3)
- **Win lines** are data, verified by the engine: cards, the zones they need, the mana and colors to execute, and the outcome. Hand-written first, then discovered (13.4). Every line has a scenario that replays to a win.
- **Learned weights** (13.5) are fitted offline, where floats are allowed. They are checked in as integers with a version and a content hash and used with integer arithmetic at run time, so runs stay replayable bit for bit ([[ADR-0005 Determinism and Replay]]).

## Consequences
- **Combo turns get longer.** More decisions per turn and more loop shortcuts. Cost must stay within 1.5× of the 2026-11-02 baseline per game, and the fuzz suite must be re-run with the new policies: the 0-violation record was earned on games that never ran these lines.
- **Results change.** Golden replays re-blessed with this ADR as the reason; earlier run reports aren't comparable.
- **The yardstick decides acceptance.** The realism block, the known-answer suite (`examples/specs/known-answers.yaml`), the puzzles and the blunders must show the gains in M13's exit criteria.

**Accept by:** M13 13.1 (guards) and 13.3 (values); learned weights by 13.5.

**Progress.** The guards clause is implemented (13.1, 2026-11-03): repeats need progress in the same step, and search takes X as a key decision. Puzzles: search 13/13 win now, greedy 8/13. The values clause waits for 13.3. Win lines run through the guide and playouts (13.3, part). A hand-weighted evaluation v2 was tried and not adopted: it did worse in a 40-game search ladder, so evaluation weights wait for 13.5's tuning from data.

## Related
[[ADR-0014 Search AI Design]] · [[M13 Goal-Directed Play]] · [[Decision Model R&D]] · [[Measuring Play Quality]]
