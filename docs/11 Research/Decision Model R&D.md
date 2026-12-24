---
type: research
status: draft
tags: [research, policies, search, evaluation, validity, cedh]
updated: 2026-11-03
---

# Decision Model R&D

## Question
After M9–M11 and the [[Play Quality Audit]], what limits Kiln most: the rules engine or the decision model? What is the best way to improve it substantially? The evidence: recent runs, the US-6 and US-6b live notes, the code, and published work on game AI.

## Findings

### 1. The engine isn't the bottleneck for the headline use case
- The fixture decks are 99.9% verified ([[Coverage Report]]). Fuzzing finds 0 violations.
- The fuzz finds since M11 are narrow edge cases: cost payment, owner vs controller, zone-change identity.
- The long tail of the card pool is limited by the Oracle parser: 9.8% of legal cards can run, and "no parser template" is the top reason by far. That limits breadth ([[M11 Full Card Pool]]), not the cEDH pods behind US-1.
- **Caveat.** The fixture decks are "built only from verified card definitions" and aren't competitive lists. Najeela, Thrasios–Tymna and Rograkh–Silas run Demonic Consultation without Thassa's Oracle; only `kinnan.txt`, which isn't the verified list, has Oracle. Realism checks on these decks measure the pilots and the lists together.

### 2. The decision model is the bottleneck: the simulator disagrees with real cEDH

| Signal | Kiln | Real cEDH |
|---|---|---|
| Game length | median 12 rounds with greedy (`m6-ab`, known-answers base); 8 with two search seats (M9 ladder); US-6b live games 27–73 game turns | wins mostly in rounds 3–8 (playgroup.gg trackers' average winning rounds) |
| Seat 1 vs seat 4 | 23.2% vs 24.5% (greedy, 400 games); 24.8% vs 23.8% (greedy, 1,000); 31.0% vs 27.5% (search ladder, 200): no clear edge in any (Q39) | 35–40% vs 10–15% (EDHREC, 2026) |
| Wins by life total | 85% (greedy), 87% (known-answers base), 97% (search ladder) | combo-dominated (no published share) |
| Known-answer swaps (greedy, 1,000 paired seeds) | 0 of 6 distinguishable from zero. Demonic Tutor → Swamp **+2.7 pp** [−1.3, +6.4]; Imperial Seal for Diabolic −0.2 [−1.6, +1.3]; Lotus Petal for Exquisite Blood −2.2 [−6.0, +1.3]; Sol Ring for Divination +2.8 [−1.1, +6.4]; Thassa's Oracle for Fabricate +1.1 [−2.6, +4.9]; Swan Song for Cancel +0.3 [−2.0, +2.7] | each sign is uncontroversial |
| Earlier swaps (playbooks, 2,000 seeds) | Imperial Seal −1.45 pp [−2.30, −0.50] vs Diabolic; US-6b screens invalid (about 15,000 Rhai fallbacks per deck) | staples beat chaff |
| Blunder work | 15/15 blunder positions right, but the sense vs no-sense mirror is 52/48 (noise) | — |

Under greedy pilots the simulator can't tell Demonic Tutor from a basic Swamp. Deck-vs-deck statistics from these pilots measure the pilots.

### 3. Root causes, from the code, by impact
1. **No policy can execute a repeated-activation combo.**
   - Greedy scores an `(source, ability)` it already activated this turn as 0 (`kiln-policy/src/greedy.rs`, `priority`), and clears the list only on a new turn.
   - Search drops those candidates (`kiln-search/src/lib.rs`, `candidates`) and hands the turn to greedy after 40 searched decisions (`SEARCHES_PER_TURN`).
   - So these never run:
     - Kinnan + Basalt Monolith
     - Isochron Scepter + Dramatic Reversal
     - Kiki-Jiki + a Conscripts
     - Heliod + Walking Ballista (the one puzzle search still fails, `win-ballista-heliod`)
   - Loop detection needs 16 priority decisions in one step, so shortcuts (CR 732.2a) are never offered in real games.
   - The lines that do work don't repeat an ability: Oracle + Consultation, and Aetherflux Reservoir under a playbook. Playbooks aren't bound by the guard, and one of them fired "aetherflux kill" 16,421 times in 200 games.
   - With combos dead, tutors and fast mana have nothing to find or speed up, so swaps look inert, games run 12 rounds, and seat order washes out.
2. **Determinization forgets known library positions** (`kiln-engine/src/determinize.rs`).
   - The viewer's library is reshuffled except a Citadel-style visible top card.
   - So a card put on top by Imperial Seal, Vampiric Tutor or Brainstorm is lost in every sample. That includes greedy's own dry runs (`sense::settle`).
   - Search and the dry runs therefore value Seal as "a random card".
3. **The value model is "fair Magic"** (Q47).
   - `eval::evaluate` scores 10 per life point (up to 80), 60 per card in hand, 80 per land, and 40 + 20 × power per creature.
   - It has no term for untapped mana, combo pieces, tutors or threat.
   - Card value is `10 × mana value + power` (`keep_value`).
   - Search playouts stop after about 100 real choices (one or two turn cycles), so this evaluation decides most search values.
4. **No goal model.**
   - Tutors know only "the missing half of an empty-library win".
   - Mulligans count lands and sources, not access to a line.
   - There is no archenemy (Q46).
   - Greedy always taps out (Cast scores 100 + 10 × MV); nothing holds up interaction. Greedy is also every seat's model inside search playouts (ADR-0014).
5. **Search spends its 32 iterations poorly.**
   - The prior is binary: the guide's pick gets 40%, the rest share 60%.
   - Candidates are ordered guide pick, Pass, then raw option index.
   - Priority widening is `max(3, 1 + isqrt(visits))`, so at 32 iterations an option past about index 5 is never tried, however strong.
6. **Validity tooling gaps** (fixed or added in M13 13.0):
   - Rhai's `max_string_size` bounds the total string length inside an array or map, so `view.stack` on a big Najeela board passed 10,000 bytes. Every such decision fell back: 14,983 times per deck in US-6b.
   - Reports had no fallback-rate gate and no realism check.
   - About 30 games in the US-6 sweeps hit the 200,000-decision cap (Q37).

### 4. What the literature suggests, and how it applies
- **Learned evaluation helps search most when budgets are small.** Świechowski et al. (2018) trained simple networks to evaluate Hearthstone states inside MCTS. This "substantially" improved the win rate and cut computation.
  - The classic cheap version is logistic regression of game outcomes on evaluation features: Buro's work on Othello (1995) and the Texel tuning method in chess. It fits hundreds of weights.
  - It needs the features first. Kiln's evaluation has none for mana, combos or threat, so tuning today's evaluation would only rescale life and cards.
- **Learned rollout policies.** Zhang & Buro (2017) used high-level policy networks to guide Hearthstone MCTS rollouts, and bucketed chance events to cut branching. Kiln's equivalent is a better greedy. Its rollouts are greedy for every seat.
- **Expert iteration** (Anthony, Tian & Barber 2017) trains a fast apprentice on a slow search's choices and iterates; it beat MoHex 1.0 at Hex.
  - Kiln has the parts: deterministic replays, `SearchPolicy::last_search()` visit counts.
  - It's premature while the search itself can't execute combos.
- **Few-simulation search.** Danihelka et al. (2022) showed that AlphaZero-style selection can fail to improve the policy when not every root action is visited. Their fix is Gumbel sampling without replacement plus Sequential Halving at the root, aimed at simple regret, which "significantly improves" planning with few simulations.
  - That matches Kiln's 32-iteration budget and its index-ordered widening.
  - A scored prior plus sequential halving is the principled replacement for the binary prior.
- **Multiplayer backups.** Best-Reply Search (Schadd & Winands 2011) lets only the strongest opponent reply, which buys deeper planning in deterministic multiplayer games. Inside MCTS, though, max^n backups did best overall (Nijssen & Winands).
  - ADR-0014's "opponents as a greedy environment" stays reasonable at tens of iterations.
  - The weak part is the environment model (greedy taps out), not the backup rule.
- **Determinization.** Long et al. (2010) explain when PIMC (sampling then perfect-information search) works well: high "disambiguation", where hidden information resolves quickly. cEDH reveals a lot through tutors, Brainstorm and open decklists.
  - Re-determinizing ISMCTS in Hanabi weighted samples with a simple Bayesian opponent model.
  - Kiln's first step is cheaper: don't throw away positions the viewer already knows (cause 2).
- **Prior art.** Forge's AI rates each playable ability ("should I play this?") and is known to be poor at sequences of decisions. MTG-Causal-RL (2026) reports mixed results for PPO-family agents on MTG.
  - Nothing published makes a learned MTG agent the obvious shortcut. Hand-built goal knowledge plus search remains the practical state of the art.
- **Combo data.** Commander Spellbook's code is open source, but the license of its combo data couldn't be confirmed. It can serve as a local cross-check (like `docs/_external/`, never committed: [[ADR-0002 Licensing and Card Data Distribution]]). Engine-discovered lines are better anyway, because they're proven to work in this engine.

## Implications for us
**Recommendation: [[M13 Goal-Directed Play]], before M12.** Build the order on the evidence: first remove what makes the decks unplayable as designed, then teach the pilots what the decks are for, then tune.

| Phase | Work | Why first |
|---|---|---|
| 13.0 | Yardstick: playbook limit fixed, a fallback-rate validity gate, realism block in pod reports, known-answer A/B suite (`examples/specs/known-answers.yaml`) | Without it, improvement can't be shown. Baseline: 0/6 swaps, 12 rounds, no seat edge |
| 13.1 | **Repeatable activations.** Replace "once a turn" with a per-step budget per ability that continues while the last activation improved the player's public position and isn't a folly; a mana-sink rule; a read-only shortcut summary for the proposer; the same in search | The largest single block: whole decks' win lines can't run |
| 13.2 | **Known library positions** kept per viewer in state and respected by `determinized()` | Cheap; fixes Seal, Vampiric and Brainstorm in search and dry runs |
| 13.3 | **Win lines.** Per-deck lines (pieces, zones, mana and colors to execute), hand-written for the four fixture decks first. Consumers: tutors and mulligans by the closest line, "go for it" when executable, holding interaction when an opponent's line is near, an archenemy score from public information (Q46), evaluation v2 (line progress, untapped mana, concave life), a scored search prior | A goal model is what turns "fair Magic" into cEDH; the features also enable 13.5 |
| 13.4 | **Auto-discovery** (`kiln deck lines`): sandbox boards with ample mana, a prefilter on IR features, a win or an unbounded shortcut delta, cached by deck hash | Scales 13.3 to any deck; every found line is engine-verified |
| 13.5 | **Tuned evaluation weights** (Texel-style logistic regression on self-play features, offline; checked-in integer weights) | Only worth doing once the features exist |
| later | Sequential halving and a Gumbel root; subtree reuse; expert iteration | Matters once the pilots know what to do |

The fixture decks should also get their real win conditions back (Thassa's Oracle in the Consultation decks), or realism checks will keep measuring the lists.

## Open follow-ups
- Q49: the activation guard and combos (13.1).
- Q50: determinization and known positions (13.2).
- Q51: realism targets and their sources. A tournament dataset would replace the trackers' rough ranges (Q43).
- Q52: learned evaluation weights under ADR-0005 (13.5).
- Fixture decks with their real win lines (13.3).

## Update 2026-11-03: first results
What the first M13 phases showed ([[M13 Goal-Directed Play]] has the tables):
- **Execution was a hard block, and lifting it alone changes little in pods.** With repeats allowed (13.1), search solves 13 of 13 win-now puzzles (8 before) and greedy 8 (4). Pods are unchanged (12 rounds, 0 of 6 known-answer swaps), because greedy rarely assembles a line.
- **The loop puzzles exposed four engine bugs** that ordinary play never reached:
  - views gave noncreatures their printed power and toughness (CR 208.3);
  - counters and P/T wrapped past their integer limits after a shortcut (CR 704.5f);
  - the no-effect check hid what an ability did to its own source;
  - sense called copying one's own creature with Kiki-Jiki self-harm.
- **Goal knowledge is what the known-answer suite can see.** With win lines, Thassa's Oracle for a filler card measures +10.1 pp [+4.3, +16.2], the suite's first significant result, and Najeela's win rate in the pod rose from 33% to 41%. The suite also caught two of its own entries: once the pilot plays Najeela's Aetherflux line, Exquisite Blood is a combo piece, not chaff.
- **A hand-weighted evaluation didn't help.** Evaluation v2 did worse in a small search ladder and wasn't adopted. That supports the plan's order: features from lines first, weights from data later (13.5).
- **The fixture lists are now the binding constraint on realism.** Even playing alone, Najeela wins on her own turn 10. Real cEDH pacing needs real cEDH lists, which needs either tournament data (Q43) or lists assembled from the verified pool and reviewed as such.

## Sources
- Baseline runs (local, gitignored): `runs/m6-ab`, `runs/m9-ladder-najeela`, `runs/known-answers` (`examples/specs/known-answers.yaml`, seed 13), `work/us6/summary.md`, `work/us6b/summary.md`, `work/us6b/g00–g19.md`.
- Code: `crates/kiln-policy/src/{greedy.rs,eval.rs,sense.rs}`, `crates/kiln-search/src/lib.rs`, `crates/kiln-engine/src/{determinize.rs,loops.rs}`, `crates/kiln-playbook/src/lib.rs`.
- EDHREC, "Does cEDH Have a Seat Order Problem?", 2026-03-24. https://edhrec.com/articles/does-cedh-have-a-seat-order-problem
- playgroup.gg deck trackers (average game time and winning round per deck; small, self-reported samples). https://playgroup.gg
- M. Świechowski, T. Tajmajer, A. Janusz, "Improving Hearthstone AI by Combining MCTS and Supervised Learning Algorithms", IEEE CIG 2018. https://arxiv.org/abs/1808.04794
- S. Zhang, M. Buro, "Improving Hearthstone AI by Learning High-Level Rollout Policies and Bucketing Chance Node Events", IEEE CIG 2017. https://skatgame.net/mburo/ps/cig17-hsai.pdf
- T. Anthony, Z. Tian, D. Barber, "Thinking Fast and Slow with Deep Learning and Tree Search", NeurIPS 2017. https://arxiv.org/abs/1705.08439
- I. Danihelka, A. Guez, J. Schrittwieser, D. Silver, "Policy Improvement by Planning with Gumbel", ICLR 2022. https://iclr.cc/virtual/2022/poster/6418
- M. Schadd, M. Winands, "Best Reply Search for Multiplayer Games", IEEE TCIAIG 3(1), 2011. https://dke.maastrichtuniversity.nl/m.winands/documents/BestReplySearch.pdf
- J. Nijssen, M. Winands, "An Overview of Search Techniques in Multi-Player Games". https://dke.maastrichtuniversity.nl/m.winands/documents/Multi_Overview.pdf
- J. Long, N. Sturtevant, M. Buro, T. Furtak, "Understanding the Success of Perfect Information Monte Carlo Sampling in Game Tree Search", AAAI 2010. https://ojs.aaai.org/index.php/AAAI/article/view/7562
- J. Goodman, "Re-determinizing Information Set Monte Carlo Tree Search in Hanabi", 2019. https://arxiv.org/abs/1902.06075
- P. Cowling, E. Powley, D. Whitehouse, "Information Set Monte Carlo Tree Search", IEEE TCIAIG 2012. https://eprints.whiterose.ac.uk/75048/
- Chess Programming Wiki, "Texel's Tuning Method". https://www.chessprogramming.org/Texel%27s_Tuning_Method
- Forge AI discussions, slightlymagic.net (2011–2016). https://www.slightlymagic.net/forum/viewtopic.php?p=190653
- "Causal Reinforcement Learning for Complex Card Games: A Magic The Gathering Benchmark", 2026. https://www.alphaxiv.org/abs/2605.06066
- Commander Spellbook backend (open source; data license not confirmed). https://github.com/SpaceCowMedia/commander-spellbook-backend

The papers were read through abstracts and search summaries, not in full. Their numbers here are the authors' own claims.
