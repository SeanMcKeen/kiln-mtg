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
8. **Realism checks:** pod and A/B reports compare the median game length (real cEDH: rounds 3–8), seat 1 vs seat 4 (35–40% vs 10–15%) and the share of wins by life total with real pods, and add a notable line when a check is out of range. A long, even pod says the pilots, not the decks, decide its results ([[Validity & Caveats]], Q51).
9. **Known-answer A/B suite:** card swaps whose sign strong players agree on, measured with paired seeds (`examples/specs/known-answers.yaml`: Imperial Seal for Diabolic Tutor, Mana Drain for Cancel, Lotus Petal for Exclude, Sol Ring for Divination, Thassa's Oracle for Fabricate, and Demonic Tutor for a Swamp as a negative control). A swap is a known answer only if its sign holds in that deck and pod: the first draft's Lotus Petal for Exquisite Blood (Blood is half of Najeela's Aetherflux line) and Swan Song for Cancel (it can't counter this pod's creature and planeswalker wins) didn't. A pilot good enough for card choices to matter gets the signs right. Baseline 2026-11-02 with greedy: 0 of 6 distinguishable from zero ([[M13 Goal-Directed Play]]).

## "Good enough" bar for v1 (M9)
- Solves ≥ 80% of the puzzle suite's "win now" puzzles and ≥ 60% of "stop the win" puzzles.
- Beats `greedy` with ≥ 70% head-to-head win share in mirror pods.
- Monotone in budget.

## As implemented (M9)
- Puzzle suite: `tests/puzzles/*.yaml` (`kiln-puzzle/1`: a scenario board plus `kind`, `solver`, `within_turns`, `opponents`), run with `kiln dev puzzles --policy search|greedy [--iterations N]`. Thirteen "win now" and five "stop the win" puzzles on real cards; five of the win-now puzzles are loops that use an ability many times (M13 13.1: search 13/13, greedy 8/13).
- Ladder: `examples/specs/m9-ladder-najeela.yaml` (two search and two greedy Najeela seats); budget monotonicity: `examples/specs/m9-budget-najeela.yaml`.
- Results against the v1 bar are in [[M9 Search AI]]: 8/9 and 5/5 puzzles, 82% mirror share, monotone in budget.

## Related
[[D - Search AI]] · [[Validity & Caveats]] · [[M9 Search AI]] · [[Play Quality Audit]]
