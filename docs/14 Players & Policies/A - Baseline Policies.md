---
type: design
status: proposed
tags: [policies, baseline]
updated: 2026-11-02
---

# A: Baseline Policies

**Purpose:** required infrastructure. They make sims work out of the box, act as fuzzers, set lower bounds for play quality, and serve as fallbacks inside compositions.

| Policy | Behaviour | Speed | Use |
|---|---|---|---|
| `random` | Uniform over legal options, with configurable pass bias (otherwise it passes or acts absurdly) | Fastest | Fuzzing ([[Fuzzing via Random Play]]), engine stress, a lower bound |
| `greedy` | One-ply heuristics: play a land, then mana-positive rocks, then the costliest useful spell, but a dry-run win first; counter only what would lose the game or aims at its own things; attack when "safe"; aim harm at opponents' best permanents. Piloting a seat, it plays rare choices out (X, Ad Nauseam's repeats) and skips follies ([[Decision Sense]], [[Play Quality Audit]]) | Very fast | Default fallback, goldfish speed tests |
| `passive` | Always passes, keeps every hand, no blocks | Fastest | Goldfish opponents |
| `scripted` | Follows a fixed choice list (from a replay or a test) | Fastest | Tests, reproducing bugs |

When `greedy` must name a card (CR 201.4, Demonic Consultation), it names one still in its library (a spell before a land), using the library's contents, which a player can deduce from their deck list (never its order, CR 401.2). When an empty library would win (its Thassa's Oracle trigger on the stack, a Laboratory Maniac or Jace in play), it names a card not in the game. Before the M8 eval it took the first name in the pool, which decked it in a noticeable share of games (`docs/agents/evals/README.md`).

> [!warning] Honest limitation
> Baselines don't plan a turn, don't model turn order or an archenemy, and see wins only one spell deep (an Oracle with an empty library, the Oracle-plus-Consultation response). **cEDH win rates measured with baselines say almost nothing about deck strength.** The report flags runs where any seat uses only baselines ([[Validity & Caveats]]).

## Related
[[Policy Composition]] · [[D - Search AI]]
