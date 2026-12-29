---
type: research
status: done
tags: [research, card-definitions, coverage]
updated: 2026-12-29
---

# Card Long Tail Throughput

## Question
At M15 part 387, 15,628 Commander-legal cards are unsupported. Verification
has run at about 15 to 20 cards an hour, so the rest would take about 800 to
1,000 hours. Where does the time go, and what method could finish in about a
day? The user's target is under 24 hours of continuous work.

## Findings
Measured on the parser probe of 2026-12-29 (17,902 card faces probed; tools in
the session's scratch directory, numbers reproduced here):

- **The tail is flat.** Of the 15,624 incomplete cards, 12,535 have exactly
  one line the parser can't read. Those 12,535 lines normalize (numbers, mana
  symbols, colors abstracted) to 11,869 distinct patterns, and 11,434 of the
  patterns appear on one card only. The top 100 patterns cover 3% of those
  cards, the top 1,000 cover 13%, and the top 3,000 cover 29%. Split into
  sentences, there are still 21,186 distinct sentences. A whole-line parser
  template therefore unlocks about one card at the tail.
- **Per-card scenarios dominate the time.** Each verified card has had its own
  scenario. Writing it and fixing its decision labels has taken more time than
  the parser change that unlocked the card, and 1,345 cards were already
  parsed (renderer lint passed) but not verified.
- **What the remaining lines need**, classified by hand from a seeded random
  sample of 40 blocked lines:
  - about 45% (18) are new wording for constructs the IR already has (delayed
    triggers, fights, reanimation, conditions);
  - about 38% (15) need a small new IR or engine piece, such as a "same name
    as the target" filter, a conditional keyword, "only your opponents may
    activate", rad counters or protection from a mana value;
  - about 17% (7) need a real new mechanic, such as ripple, damage
    redirection, or playing face-down exiled cards.
- **Verification by construct.** A parsed card's IR already passed the
  renderer lint (ADR-0007), so the IR says what the Oracle text says. What a
  scenario adds is evidence that the engine executes each IR construct
  correctly. That evidence is per construct, not per card: two cards whose IR
  differs only in numbers, names and types exercise the same engine code.
  Defining a card's constructs as the field paths, enum variants, flags and
  identifier values of its serialized IR, and promoting every parser-built
  parsed card whose constructs all appear on some scenario-verified card,
  promotes 1,239 of the 1,345 parsed cards (106 stay parsed: they use a
  construct no scenario covers). Verified goes from 15,226 to 16,465 of
  32,199.

## Implications for us
1. Verify by construct ([[ADR-0017 Construct-Level Card Verification]]). From
   now on a parser change counts every card it unlocks whose constructs are
   covered. A scenario is written only for a construct that no verified card
   uses yet. This removes most of the per-card cost.
2. Even so, parser templates stay at about one card per template at the tail.
   Reaching the whole tail in about a day needs bulk IR generation: a model
   writes each remaining card's IR, and deterministic gates accept it
   (renderer lint against the Oracle text, engine support check, construct
   coverage, fuzzing). That run spends API credit, so it waits for the user's
   go-ahead (see [[12 Open Questions]], Q79).
3. The roughly 55% of the tail that needs new IR or engine pieces is
   engineering work. Its order should come from a list of missing pieces
   ranked by how many cards each unblocks. Under 24 hours for all of it isn't
   realistic.

## Sources
- Parser probe output, 2026-12-29 (`kiln-cards` probe over the Scryfall
  oracle-cards bulk file dated 2026-10-20; local, not committed).
- [[ADR-0007 Card Definition Approach]] (renderer lint, coverage levels).
- `crates/kiln-sim/src/library.rs` (`constructs`, `promote_by_constructs`).
