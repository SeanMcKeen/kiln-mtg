---
type: adr
status: accepted
decided: 2026-12-29
supersedes: "ADR-0007 (only its rule that every verified card has its own scenario)"
tags: [adr, card-definitions, coverage]
updated: 2026-12-29
---

# ADR-0017: Construct-Level Card Verification

## Status
**Accepted (2026-12-29).** The user asked for a method to reach full card
support far faster. This recommendation comes from
[[Card Long Tail Throughput]] and falls under their standing approval of
researched recommendations. It supersedes one rule of
[[ADR-0007 Card Definition Approach]]: that `verified` needs a scenario naming
the card. The rest of ADR-0007 (hybrid IR, the renderer lint, overrides,
precedence) stands.

## Context
Writing a scenario for every card was the slowest step in M15: about 15 to 20
cards an hour, with about 800 to 1,000 hours left. A parser-built card's IR
has already passed the renderer lint, so it matches the Oracle text. A
scenario adds evidence that the engine runs each IR construct correctly. Cards
that differ only in numbers, names and types run the same engine code.

## Options
1. Keep a scenario per card. Highest assurance per card; doesn't finish.
2. Verify by construct: a card is verified when its IR passed the renderer
   lint and every construct it uses is used by some scenario-verified card.
3. Treat `parsed` as good enough for experiments. Drops the scenario evidence
   entirely.

## Decision
Option 2.

- **Constructs** (`kiln_sim::library::constructs`): the field paths, enum
  variants, `true` flags and identifier values of a card's serialized IR, on
  every face. Numbers and free text (names, types, subtypes, mana symbols)
  are left out.
- Each path names its field with the two fields above it
  (`cost_increase.spells/controller=you`), so the same field under
  another effect is another construct. Adopted 2026-12-29 after a cost
  increase was trusted from cost reductions' scenarios; it demoted 95 cards.
- **Rule** (`Library::promote_by_constructs`): a card with parser provenance
  and coverage `parsed` becomes `verified` when all its constructs are among
  the constructs of the scenario-verified cards. Its `tests` list holds
  `constructs`, and `since` is `ADR-0017`, so reports can tell it from a
  scenario-verified card.
- Override cards still need their own scenario: overrides skip the renderer
  lint, so nothing ties their IR to the text.
- A parser change that introduces a construct no verified card uses still
  needs one scenario for that construct.

## Consequences
- 1,239 of the 1,345 parsed cards were promoted when this was adopted
  (verified 15,226 to 16,465 of 32,199). Later parser work counts every
  unlocked card whose constructs are covered, without per-card scenarios.
- A new combination of known constructs is trusted without a scenario of its
  own. Interaction bugs are left to the fuzzer (invariants, replay checks,
  `--library` pools) and to the scenarios of the constructs themselves.
- The verified count no longer means "has its own scenario". `kiln data
  coverage` shows how many are verified by constructs, and `kiln data
  coverage --constructs` lists the uncovered constructs with the parsed cards
  each would verify.
- **Known limit: a construct's meaning can depend on context.** The first
  scenarios written under this rule found one case. In "Whenever equipped
  creature attacks alone, it gets +1/+1 … for each other creature you
  control" (Sigil of Valor), "other" means other than the equipped creature,
  but the IR said other than the source, the same construct a creature's own
  "other" uses. The fix gave it its own construct (`not_triggering`), so the
  rule can't trust it from another card's scenario. When IR reuses a field
  for a different meaning, the fix is a distinct construct, not a new
  scenario per card.

**Accept by:** M15
