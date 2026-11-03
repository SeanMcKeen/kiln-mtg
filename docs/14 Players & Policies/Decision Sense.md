---
type: design
status: implemented
tags: [policies, search, play-quality]
updated: 2026-11-03
---

# Decision Sense

**What it fixes.** The first US-6 games (an LLM piloting Najeela against three search seats) found the AI making plays no competent player makes: Dismember on its own Rograkh, Deadly Rollick on its own Avacyn's Pilgrim, Dispel on its own Cyclonic Rift, four mana to untap an already untapped Grim Monolith, Dramatic Reversal with nothing tapped, Angel's Grace at 38 life, Dark Ritual in the upkeep, a 0-power Rograkh attacking into blockers. Two root causes:

- **Greedy scored every legal action as positive.** Any activated ability scored 50 and any castable spell 100+, with no notion of whether it did anything or whom it touched. Greedy plays the baseline seats, answers the search AI's skipped decisions, and pilots every playout.
- **Search explored every option** with 32 noisy playouts. When the playouts can't tell a self-harming target from a good one (they often can't: a 0/1 Rograkh is worth little either way), noise picks.

So the fix is a shared judgment of options, not per-card patches: `kiln_policy::sense`.

## The model

`sense::judge(view, decision, depth)` marks each option of a priority, target or attack decision as a **folly** or not:

| Folly | Rule |
|---|---|
| Self-harm | A harmful effect (damage, removal, countering, bounce, discard…) aimed at the player's own permanent, spell, ability or self, when another option isn't; also casting or activating one when no opponent's permanent (or, for a counter, no opponent's spell or ability) is there to aim at (Deadly Rollick with only one's own commander in play) |
| Helps an opponent | A clearly helpful effect (cards, life, untapping, keywords, +1/+1 counters, pumps) aimed at an opponent's; or a harmful one aimed at an opponent's spell that is itself fighting another opponent's spell (countering the counter that stops someone's win) |
| No effect | A dry run (below) shows resolving it would change nothing; for a permanent with a replacement on its own entering, that it wouldn't end up on the battlefield (Mox Diamond with no land to discard) |
| Nothing to respond to | A spell that only protects (Angel's Grace, Heroic Intervention, Deflecting Swat) with no opponent's spell or ability on the stack |
| Wasted mana | A ritual (an effect that only makes mana) with an empty stack in the upkeep or draw step, or in an opponent's turn before their end step, or with nothing else to spend mana on (no other nonland card in hand, no commander to cast, no ability with a mana cost): it empties unused (CR 500.4) |
| Pointless attack | Attacking with 0 power when nothing of the player's triggers on attacks |
| Lethal left unblocked | Not blocking while the power of the attackers coming at the player is at least their life, or a commander's would reach 21 combat damage (CR 903.10a) |
| Loses the game | An X paid in life that is at least the player's life total (Toxic Deluge; CR 119.4, 704.5a) |

Effects are classed **harm / help / neutral** (`sense::aim`): neutral ones (looking at a hand, Pestermite's tap-or-untap, milling) are never follies, and greedy aims them at opponents. Polarity is judged only for permanents, stack objects and players: a card in a graveyard is neutral (Animate Dead and Eternal Witness target your own). Harm that pays its target's controller back (An Offer You Can't Refuse's Treasures, Beast Within's Beast, Generous Gift) is neutral too: on one's own spell or permanent it can be a deliberate trade.

**The dry run.** For an activated ability, instant or sorcery: play the option out on a copy of the game consistent with what the player knows (`PlayerView::determinize`), costs and choices by greedy, then everyone passes until it resolves. Compare `Game::effect_digest` before and after resolution (after costs). The digest covers life, poison, mana, zone contents, every object outside the resolving card's slot, counters, continuous effects, player rules, delayed triggers, attachments, combat, extra combats and the rest of the stack (countering an ability changes only the stack). Library order counts, except that a search that found nothing and shuffled is a no-op (a fetchland with nothing to fetch). A tutor to the top, a dig or a scry changes order on purpose.

If every option is a folly, none is singled out.

Redirection (Deflecting Swat's new target, a copy's targets: `ChangeTarget`) follows the same aim: greedy moves harm to an opponent's and help to its own, and keeps the target on a tie. It used to keep it always, and the live pilot wasn't asked.

Beyond follies, `sense` also assesses threats (`stack_threat`: would everyone passing lose the game, or does the top of the stack aim at the player's things or their win?) and plays choices out (`settle`). Greedy uses both to decide when a counter is worth it, which X to pay and whether to repeat; see [[Play Quality Audit]].

## Who uses it

- **Greedy** scores actions best-first and skips follies. Piloting a seat in the real game, it dry-runs only its leading choice, once per action and step (`GreedyPolicy::piloting()`); inside search's playouts it uses the rules-text checks only.
- **Search** drops follies from its candidates (dry runs at the root, text checks in the tree) and vetoes its guide's pick when a dry run shows it's a folly (`veto_folly`). `{ kind: search, budget: { sense: false } }` is M9's search, for comparisons.

## Repeated activations (M13 13.1)

Until 13.1 greedy and search activated each ability at most once a turn. That ended loops that change nothing, but it also blocked every combo that uses an ability twice ([[Decision Model R&D]], Q49).

- **Progress, not a ban** (`kiln_policy::repeat`). An ability's first activation in a turn is free, as before. A repeat is allowed while the player's public position has improved since that ability's last activation (`Progress`), up to 64 activations of one ability a turn. Progress means any of these:
  - an opponent lost the game, life, cards in library or gained poison;
  - the player gained life, mana in the pool, permanents, counters or cards in hand;
  - the player cast another spell (storm, CR 702.40a).

  Basalt Monolith alone, or a free re-equip, makes no progress and stops after one round. Long loops reach the engine's shortcut (CR 732.2a), and greedy takes the largest repeat offered.
- **Mana engines** (`sense::mana_engine`): a permanent with a {T} mana ability and an "untap this" ability is an engine when one cycle (tap it, pay for the untap) ends with more mana in the pool and every other permanent the player controls in the same tapped state. The cycle is dry-run. Basalt Monolith with Kinnan nets one mana a cycle: Kinnan's trigger is a mana ability (CR 605.1b). Grim Monolith's untap paid with Basalt Monolith's mana isn't an engine; it just spends Basalt.
  - A static pre-check skips the dry run unless the source makes more than its untap costs, or the player controls a permanent that triggers on tapping for mana.
  - Greedy runs an engine's next half before anything that spends mana, and stops at a million mana in the pool. X is capped at 1,000, far below the pool's limit.
- **"Untap this" on an untapped permanent is a folly** (no effect). Paying for it with the permanent's own mana only spends what tapping it would have made (Q37).
- **Sacrificing what the effect made isn't harm to its target.** Kiki-Jiki's token copy is sacrificed at the next end step (CR 603.7). Sense used to call copying one's own creature self-harm, so Kiki-Jiki never activated.
- **+1/+1 counters and pumps go on creatures.** On a noncreature they do nothing (CR 208.3). Heliod's counter goes on Walking Ballista, not on Heliod below five devotion.
- **An X is a key decision for search.** Walking Ballista for X = 1 keeps the {1}{W} Heliod's lifelink needs; greedy's "the X that plays out best" picks the largest.

Results: greedy solves 8 of 13 win-now puzzles (4 before), search 13 of 13 (8 before). The five loop puzzles are Kinnan + Basalt + Ballista, Kiki-Jiki + Exarch, Isochron Scepter + Dramatic Reversal + Aetherflux, Aetherflux + Exquisite Blood and Ballista + Heliod. Greedy solves all but the last; search solves all five. Blunders stay 15/15 for both. See [[M13 Goal-Directed Play]].

Engine fixes found on the way:
- `PlayerView::object` reported a noncreature permanent's printed power and toughness (Heliod below five devotion, an uncrewed Vehicle). It has none (CR 208.3).
- Counters, marked damage, commander damage, combat damage assignments and life now saturate. A shortcut that adds a billion counters at a time used to wrap the count, so a huge Walking Ballista lost its counters, and power past `i32::MAX` read as 0, a toughness that kills (CR 704.5f).
- The "does nothing" dry run left an ability's source out of the comparison, so an ability that untaps or pumps its own source looked like it did nothing. `Game::ability_effect_digest` leaves out only the ability's own stack entry.

## Payment

Also from the games: castability ignored Signets and Mana Confluence, and automatic payment ignored floating mana.

- **Plans** now use `{T}` plus a fixed life payment (Mana Confluence) as a source, while the player can pay it (CR 119.4). Sources with a mana cost (Signets' `{1},{T}`) still aren't in plans: a plan would have to pay a nested cost mid-execution (Q44).
- **Greedy's plan choice:** floating mana first (it empties, CR 500.4), then the plan that taps the least flexible sources, makes no mana it won't spend, and taps no creatures. Plan 0 before.
- **Mana lookahead** (piloting greedy): in its own main phase, if a spell in hand isn't castable but could be with all its mana, greedy dry-runs its manual mana sources (Signets, Treasures, Food Chain) and their color choices, and makes the mana first when that unlocks a better spell. Once per source a turn: Food Chain with Eternal Scourge would otherwise loop forever. Negative results are cached until the hand, pool or untapped permanents change.

## Engine fixes found on the way

- Mana pools and the plan search saturate (R17): a loop shortcut could leave a pool near `u32::MAX`, and adding mana overflowed (a panic in debug builds, a wrap in release).
- Restricted mana (CR 106.6) is one record per player, type, source and rider with an amount, not one per unit, and loop shortcuts scale it like the pool (Food Chain's creature-only mana stays creature-only).
- Life costs in plans share one budget (CR 119.4): sources that cost life count only while the life total, less the damage painlands would deal during the payment, covers all of them (fuzzing found a payment that painland damage made impossible).

## Measurement

`kiln dev audit SPEC [--games N] [--no-sense]` plays a spec's games and judges every policy decision with dry runs, per deck, with the most frequent follies. `--no-sense` plays with the policies ignoring sense (the baseline); the same judge counts.

| US-6 pod, search in all seats, 6 games | Decisions | Follies | per 1,000 |
|---|---|---|---|
| Policies ignore sense | 16,036 | 273 | 17.0 |
| Policies use sense | 13,238 | 0 | 0.0 |

Before, the follies were mostly Basalt and Grim Monolith untaps while untapped (161), Rograkh's 0-power attacks (37), Isochron Scepter with nothing imprinted, and fetchlands with nothing to find.

**Strength.** A Najeela mirror, two search seats with sense against two without (M9's search), 200 games with balanced rotation: the sense seats won 52.0% of the games (29.5% + 22.5%), M9's 48.0%. Within noise (about ±7 points): sense removes follies without measurably changing win rate in this mirror. An earlier version that also called Animate Dead on one's own graveyard "self-harm", rituals in combat "wasted mana", and countering cheap spells a folly lost 44.5% to 55.5%; those rules were wrong and are gone. Puzzles are unchanged (search 8/9 win-now, 5/5 stop-the-win; greedy 2/9, 4/5).

Cost: greedy bulk runs are about 2.7× slower (the m6 A/B example: 104 games in 3.8 s instead of 1.4 s on two threads), still thousands of games a minute.

## Related
[[A - Baseline Policies]] · [[D - Search AI]] · [[Measuring Play Quality]] · [[C - LLM Live Decisions]]
