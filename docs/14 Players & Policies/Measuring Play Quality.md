---
type: design
status: draft
tags: [policies, evaluation, validity]
updated: 2026-11-02
---

# Measuring Play Quality

Without measurement, "the search AI plays decently" is just a claim ([[Design Principles]] §10).

## Methods
1. **Policy ladders:** round-robin the same decks under different policies (random < greedy < playbook < search < guided search). Expect monotone improvement, and track Elo or TrueSkill per policy.
2. **Puzzle suite ("find the win"):** curated positions with a known winning line, such as:
   - Thoracle + Consultation available with 1 counter held by an opponent
   - Breach + LED in hand
   - "must counter this tutor"

   Measure the solve rate and time. This doubles as a regression test.
3. **Goldfish speed vs. known benchmarks:** compare a deck's simulated goldfish kill turn to community-reported speeds. A rough sanity check.
4. **Ground-truth comparison:** simulated meta win rates vs. real tournament conversion rates ([[cEDH Ground-Truth Data]]). Weak evidence, but useful for directional validation.
5. **LLM or human review:** sample replays and have an LLM or an expert annotate blunders ([[C - LLM Live Decisions]]). MageBench's "blunder index" was found unreliable, so use structured rubrics.
6. **Self-consistency:** more budget should never hurt in expectation. Test with paired seeds.
7. **Blunder suite:** single decisions where strong players agree on what not to do (counter the counter, pay X life equal to your total, Brainstorm the counterspell back). `tests/blunders/*.yaml` (`kiln-blunder/1`), `kiln dev blunders --policy greedy|search`; every policy must avoid all of them. Results and the findings behind them: [[Play Quality Audit]].

## "Good enough" bar for v1 (M9)
- Solves ≥ 80% of the puzzle suite's "win now" puzzles and ≥ 60% of "stop the win" puzzles.
- Beats `greedy` with ≥ 70% head-to-head win share in mirror pods.
- Monotone in budget.

## As implemented (M9)
- Puzzle suite: `tests/puzzles/*.yaml` (`kiln-puzzle/1`: a scenario board plus `kind`, `solver`, `within_turns`, `opponents`), run with `kiln dev puzzles --policy search|greedy [--iterations N]`. Nine "win now" and five "stop the win" puzzles on real cards.
- Ladder: `examples/specs/m9-ladder-najeela.yaml` (two search and two greedy Najeela seats); budget monotonicity: `examples/specs/m9-budget-najeela.yaml`.
- Results against the v1 bar are in [[M9 Search AI]]: 8/9 and 5/5 puzzles, 82% mirror share, monotone in budget.

## Related
[[D - Search AI]] · [[Validity & Caveats]] · [[M9 Search AI]] · [[Play Quality Audit]]
