---
type: milestone
status: in-progress
milestone: M13
tags: [milestone, policies, search, evaluation, validity]
updated: 2026-11-03
---

# M13: Goal-Directed Play

**Goal:** simulated cEDH pods that end on realistic turns through the decks' real win lines, show the seat-order edge, and rank cards strong players agree on the right way round. Until then, deck-vs-deck statistics measure the pilots. The evidence and reasoning are in [[Decision Model R&D]]. Scheduled **before M12** (formats and bindings): US-1's statistics depend on it.

## Checklist
- [x] 13.0 Yardstick: playbook string limit fixed; fallback-rate validity gate; realism block in pod reports; known-answer A/B suite; baseline recorded (below)
- [x] 13.1 Repeatable activations (2026-11-03): repeats in the step of the last activation while the player's public position improved (`kiln_policy::repeat`), mana engines (`sense::mana_engine`), X as a key decision for search, and the sense and engine fixes the loop puzzles found; results below (Q49, Q37). Not needed after all: a shortcut summary for the proposer (greedy takes the largest repeat) and a change to search's per-turn cap (search solves every loop puzzle within it)
- [x] 13.2 Known library positions (2026-11-03): `known_in_library` in game state, kept by `determinized()` (Q50; [[Hidden Information & Player Views]]). The exit criterion's blunder position isn't possible as stated: the real game keeps the Sealed card on top whatever search believes, so the effect is in search's valuations. A determinization test covers the contract instead (`a_card_put_on_top_stays_known_to_its_owner`)
- [ ] 13.3 Win lines, hand-written per fixture deck, plus their consumers (tutors, mulligans, "go for it", holding interaction, archenemy, evaluation v2, a scored search prior). Restore the fixture decks' real win conditions (Q46, Q47, Q51)
  - [x] the line library and tutors, one-shot holds, deploys, imprint (2026-11-03, [[Win Lines]])
  - [x] removal aims at opponents' line pieces first (Q46, the removal part)
  - [ ] evaluation v2: tried and not adopted (2026-11-03, results)
  - [ ] mulligans, holding interaction, archenemy for attacks and counters, a scored search prior
  - [ ] realistic decklists: the fixture lists' lines are too slow for the realism targets (results)
- [ ] 13.4 `kiln deck lines`: engine-verified discovery of 2–3-card win lines, cached by deck hash
- [ ] 13.5 Tuned evaluation weights (offline logistic regression, checked-in integer weights; Q52, [[ADR-0015 Goal-Directed Play]])

## Exit criteria
| Phase | Criterion |
|---|---|
| 13.0 | Playbook errors under 1 per 1,000 decisions; realism block and known-answer suite in place with a recorded baseline |
| 13.1 | Greedy and search solve `win-ballista-heliod` and new loop puzzles (the decks' own lines: Kinnan + Basalt Monolith + Walking Ballista, Isochron Scepter + Dramatic Reversal + Aetherflux, Kiki-Jiki + Deceiver Exarch, Aetherflux + Exquisite Blood): greedy ≥ 4/5, search 5/5. Re-fuzz with real decks: 0 violations. Blunders still 15/15. **Met**, except "median game length ≤ 10 rounds", which moves to 13.3: the lines run when assembled, but greedy doesn't assemble them |
| 13.2 | A new blunder position: search keeps the card Imperial Seal put on top. Seal ≥ Diabolic Tutor in the known-answer suite |
| 13.3 | ≥ 5 of 6 known-answer swaps the right way, with intervals excluding zero for the controls; seat 1 − seat 4 ≥ +8 pp with separated intervals; median game length within rounds 3–8 |
| 13.4 | ≥ 90% recall against the hand-written lines; every found line replays to a win; under 20 minutes per deck on one thread |
| 13.5 | Lower held-out log-loss than evaluation v2; v3 ≥ 55% against v2 in mirror pods |

Every phase keeps cost within 1.5× of the 2026-11-02 baseline per game (`m6-ab` 22.5 s for 800 games on 2 threads; the 20-game search ladder 137 s).

## Plan
### Design decisions
| # | Decision | Why |
|---|---|---|
| G1 | **Execution before knowledge.** Unblock repeated activations (13.1) and known positions (13.2) before any goal model | They are hard blocks: no amount of evaluation lets a pilot run a line the policy can't take twice |
| G2 | **A budget, not a ban.** An ability may repeat within a step while each repeat improves the player's public position (own pool, counters, opponents' total life, own life or cards) and isn't a [[Decision Sense]] folly; zero-change loops end by the budget | Keeps Q37's no-progress loops bounded without blocking real combos |
| G3 | **Win lines are data, verified by the engine.** A line is a set of cards with the zones they must be in, the mana and colors to execute, and what it does (win, unbounded damage, mill or life). Hand-written files come first; discovery (13.4) reproduces them; each line has a scenario that replays to a win | Policies get goal knowledge without card-specific code; engine verification keeps the knowledge honest |
| G4 | **Threat from public information only.** The archenemy score reads the battlefield, graveyards, exile, the stack, revealed cards, cast and tutor events, open mana, hand counts and open decklists as priors | [[Policy Interface]]: policies never read hidden information |
| G5 | **Features before learning.** Tune evaluation weights only after evaluation v2 has mana, line and threat terms | Tuning today's evaluation would only rescale life and cards |
| G6 | **Measure every phase with the same yardstick**: realism block, known-answer suite, puzzles, blunders, ladder | So "better" is a number, not a claim |

### Work items
| # | Item | Test / evidence |
|---|---|---|
| 13.0a | Rhai `max_string_size` 10,000 → 4,000,000 (it bounds all strings in a container) | `big_boards_fit_the_size_limits`; a 600-game playbook sweep with 0 errors |
| 13.0b | Fallback-rate gate: a configuration is called invalid above 1 playbook error per 1,000 decisions | `playbook_errors_above_one_per_thousand_invalidate_a_configuration` |
| 13.0c | Realism block in pod and A/B reports (median rounds, seat 1 vs seat 4, wins by life), plus a notable line when out of range | `long_even_pods_are_out_of_range`, `short_pods_with_a_seat_1_edge_are_in_range` |
| 13.0d | `examples/specs/known-answers.yaml`: six swaps with agreed signs in Najeela, 1,000 paired seeds, greedy (3 minutes on 2 threads) | baseline below |

## Results
### Baseline (2026-11-02, before 13.1)
| Measure | Value |
|---|---|
| Known-answer swaps right with interval excluding zero | **0 / 6** (point estimates wrong for 3: Demonic Tutor → Swamp +2.7 pp, Lotus Petal −2.2, Imperial Seal −0.2) |
| Median game length | 12 rounds (greedy, known-answers base, 1,000 games); 8 rounds (search ladder, 200 games) |
| Seat 1 vs seat 4 | 24.8% vs 23.8% (greedy); 31.0% vs 27.5% (search ladder): no clear edge |
| Wins by life total | 87% (greedy); 97% (search ladder) |
| Puzzles (search) | 8/9 win now, 5/5 stop the win (fails `win-ballista-heliod`) |
| Blunders | 15/15 greedy and search |
| Playbook errors | 0 in a 600-game sweep (US-6b: 14,983 per deck in 2,000 games) |

### 13.1 (2026-11-03)
| Measure | Before | After |
|---|---|---|
| Win-now puzzles, greedy | 4/13 | **8/13** (all loops but Heliod) |
| Win-now puzzles, search | 8/13 | **13/13** |
| Stop-the-win puzzles | 5/5 | 5/5 |
| Blunders, greedy and search | 15/15 | 15/15 |
| Fuzz, 400 real-deck pods (greedy and mixed), invariants and views | — | 0 violations, 0 divergences, 0 panics |
| Known-answer swaps, greedy, 1,000 paired seeds | 0/6 | 0/6 (Sol Ring +3.3 pp [−0.6, +7.2], Seal +0.0, Swan Song +0.0, Oracle +2.1, Petal −1.6, the Swamp control +2.1) |
| Pod shape, greedy (known-answers base) | 12 rounds; seat 1 24.8% vs seat 4 23.8%; 87% of wins by life | 12 rounds; 26.6% vs 22.6%; 83% |
| Cost: 800 greedy games (`m6-ab`, 2 threads, same machine and hour) | 44.2 s | 48.5 s (1.10×) |

**Reading.** The loops run whenever their pieces are on the battlefield, and search finds every loop puzzle. Pods barely move because greedy rarely puts the pieces together: tutors don't fetch the missing piece, mulligans don't keep toward a line, nothing protects the turn it goes off. That is 13.3's job, which makes it the phase that should move the realism block.

### 13.2 and 13.3 so far (2026-11-03)
| Measure | 13.1 | Win lines and removal targeting |
|---|---|---|
| Known-answer swaps, greedy, 400 paired seeds | 0/6 | Oracle for Fabricate **+10.1 pp [+4.3, +16.2]**; Seal −1.0, Sol Ring −1.8, the Swamp control +3.0 (all n.s.). Two first-draft swaps proved not to be known answers (see [[Measuring Play Quality]]) and were replaced |
| Najeela's win rate in that pod | 33.0% | 40.7% |
| Pod shape (greedy) | 12 rounds, no seat edge, 83% by life | 12 rounds, 25.6% vs 24.3%, 81% |
| Najeela goldfish, 400 games | win 78.6%, own turn 10 | win 87.4%, own turn 10 |
| Puzzles, search / greedy | 13/13, 8/13 | 13/13, 8/13 |
| Blunders, greedy and search | 15/15 | 17/17 (two new: tutor the Kiki-Jiki half, Consultation waits for its outlet) |

**Evaluation v2, not adopted.** Concave life (10 a point to 20, 3 above), 15 per untapped mana source, 150 per assembled win-line slot past the first. Same puzzles and blunders as v1, and the noise floor (13.2) fixed the one blunder it exposed. In the search ladder (two search, two greedy Najeela seats, 40 games, seed 9) the search seats won 62.5% with v2 against 75.0% with v1. The intervals are wide (about ±15 points), but the point estimate is worse, and ADR-0015 lets the yardstick decide. Q47 keeps the record; a retry should tune weights from data (13.5) instead of setting them by hand.

**Reading.** Win lines are the first change the known-answer suite can see: the deck plays its Oracle line, and its line pieces now matter. Pods still run 12 rounds, and Najeela still goldfishes to her own turn 10, because the fixture lists' lines are slow (Aetherflux with Exquisite Blood needs 51 life first; Najeela's real kill, infinite combats with Nature's Will, isn't in the list). The realism targets need cEDH lists of verified cards (Q51, Q43).

## Related
[[Decision Model R&D]] · [[M15 Tournament Meta Decks]] · [[Play Quality Audit]] · [[Measuring Play Quality]] · [[ADR-0015 Goal-Directed Play]] · [[ADR-0014 Search AI Design]] · [[Roadmap]]
