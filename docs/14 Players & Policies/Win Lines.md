---
type: design
status: implemented
tags: [policies, search, cedh, combos]
updated: 2026-11-03
---

# Win Lines

**What it is.** The policies' knowledge of what a deck is trying to do: sets of cards that win together, which greedy and search play toward ([[M13 Goal-Directed Play]] 13.3, [[ADR-0015 Goal-Directed Play]]). Before them, tutors knew one line (the empty-library win), mulligans and casting knew none, and the evaluation scored "fair Magic" ([[Decision Model R&D]]).

## The library
`crates/kiln-policy/lines.yaml`, embedded in the crate (`kiln_policy::lines`). A line is a list of **slots**, each a set of interchangeable cards:
- `one_shot`: the slot's cards that do their part once, as they're cast or enter (Demonic Consultation, Thassa's Oracle). Cast them only once the line's other slots are ready.
- `imprint`: the permanent the card is exiled onto, not cast (Dramatic Reversal on Isochron Scepter).
- `nonland_mana`: mana the player's nonland permanents must make together (Isochron Scepter with Dramatic Reversal needs three).
- `puzzle`: a position in `tests/puzzles/` the line wins. `every_win_line_has_a_solved_puzzle` (kiln-search) proves each one in the engine with search.

The lines are facts about card interactions written for Kiln: no Oracle text and no third-party combo data ([[ADR-0002 Licensing and Card Data Distribution]]). The first six cover the fixture decks:
- the empty-library win: Oracle, Laboratory Maniac or Jace with Consultation or Tainted Pact
- Aetherflux Reservoir with Exquisite Blood
- Isochron Scepter with Dramatic Reversal and Aetherflux
- Kiki-Jiki with Deceiver Exarch, Pestermite or Zealous Conscripts
- Heliod with Walking Ballista
- Kinnan with Basalt Monolith and Walking Ballista

`kiln deck lines` (13.4) is to discover more with the engine itself.

## What a player knows
A line applies to a player who owns a card for every slot: on the battlefield, in hand, or in their library (`PlayerView::own_library_contents`: a player knows their deck list, not its order, CR 401.2). Each slot's state is the best of `Missing`, `Library`, `Hand` and `Battlefield`.

## Who uses it
- **Tutors** (greedy's card choice for Search and Take) value a card by what it does for the player's closest live line: 2,000 plus 1,000 a slot it brings the line to, and 6,000 when it completes it. The empty-library special case (5,000) stays.
- **Casting.** A one-shot piece waits until its line's other slots are ready, unless a dry run shows it wins now. A permanent piece of a live line gets +300 (deployed before other spells of its cost).
- **Imprint.** Isochron Scepter exiles the line's instant, not the least valuable one.
- **Search** inherits all of it through its guide (the prior and the decisions it skips) and its playouts (greedy for every seat).

## Measurement
Blunder positions: `tutor-the-kiki-jiki-half` and `consultation-waits-for-its-outlet` fail with the 2026-11-02 greedy and pass now. Pod results are in [[M13 Goal-Directed Play]].

## Open
- Archenemy (Q46): a threat score from opponents' public line progress.
- Holding up interaction when an opponent's line is near.
- Mulligans that value line access.
- Protection: casting the line with a counterspell held.

## Related
[[Decision Sense]] · [[Play Quality Audit]] · [[D - Search AI]] · [[A - Baseline Policies]] · [[Measuring Play Quality]]
