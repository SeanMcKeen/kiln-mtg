---
type: research
status: draft
tags: [research, policies, play-quality, cedh]
updated: 2026-11-02
---

# High-Level Play Principles

## Question
What do strong players, and cEDH players in particular, agree a good decision looks like? Which of those principles can the policies (greedy, decision sense, search) check or follow, and where did they break them? The audit that applies this note is [[Play Quality Audit]].

## Findings

### 1. Interaction is for wins (yours and theirs)
- Counterspells exist to stop a win on the spot or to protect your own. Second-tier counters (Flusterstorm, Red Elemental Blast) mainly protect your win, and "will rarely, if ever, stop a win attempt" (McGuinness, *Interaction in cEDH*). A forum consensus quoted there: counters "are usually held to either stop someone from winning on the spot, or to protect your own win."
- Don't spend spot removal hastily. Holding it back against a Sol Ring-style accelerant is generally right; the exception is a permanent that could lead another player to victory (Kaylani, *cEDH Handbook: Threat Assessment*). In cEDH "the board doesn't often matter nearly as much as the stack" (McGuinness).
- Keep interaction cheap. Three mana is "essentially the most any player should pay" (McGuinness).
- Know a card's targeting rules. An Offer You Can't Refuse can counter your own free spell for Treasures (McGuinness, *Secret Lessons*), so countering your own spell is not automatically self-harm.

### 2. In multiplayer, the stack is a negotiation in turn order
- Priority passes in turn order (CR 117.3d). Using it well "mostly results in us attempting to force the hand of players later in turn order to expend resources so that we don't have to" (Sugihara, *Whose Go Is It Anyway?*).
- "Not losing isn't winning." Spending your counter can save the table without winning you the game (Sugihara).
- Ask who acts before and after you, and whether you'll get another chance: "Will there be another opportunity to interact or will the game be lost by then?" (Kaylani).
- Corollary: interaction that is already stopping another player's win is the table's ally. Countering it is the worst play available, and duplicating it wastes a card.

### 3. Development first, especially mana
- "Mana is our most frequent bottleneck in cEDH." Hands are ranked by their reasons to keep: broken things (Rhystic Study, Mystic Remora, Ad Nauseam) first, then development (mana and critical permanents). Interaction "isn't usually itself a Reason to Keep" (Sperling, *Can I Keep This?*).
- Tutors are worth what they lead to soon. Land + Lotus Petal + Arcane Signet is often a better first turn than land + Petal + Demonic Tutor (Sperling).
- You must outperform three other opening hands, so mulligan more often. The first mulligan in multiplayer is free (CR 103.5c).

### 4. Sequencing
- Plan the whole turn before the first action; think about how opponents can respond (Clark, *Improving Your Sequencing*).
- Cast spells after combat unless they affect combat or give useful information first; play the land before combat to widen the range of plays you represent (Verhey, *The Main Course*). Against an AI that doesn't read bluffs this matters less, but the "affects combat" exception still holds.
- Mana that pays for itself (Sol Ring, Mana Crypt) goes down before what it pays for. This follows from "plan the turn": the other order casts fewer spells.

### 5. Roles and threat assessment
- Identify your role (beatdown or control) and act consistently with it; "the player who misassigns himself is inevitably the loser" (Flores, *Who's the Beatdown?*, quoted by Kaylani). Greed must be balanced against speed (Flores, principle 2).
- The biggest threat isn't necessarily the player with the most interaction, the strongest permanents, or the one who last interacted with you (Kaylani).
- Combat in cEDH mostly slows decks that turn life into resources (Necropotence, Ad Nauseam, Tymna's draws), more than it ends games (Kaylani).

### 6. Card-specific discipline
- Ad Nauseam: keep revealing while it's safe. The combo lines stop on a condition (a card found, cards in hand above an opponent's life), not after one card (Commander Spellbook, combo 1).
- Pact of Negation: its upkeep payment loses the game if you can't pay, unless the game has already ended. That makes it free when protecting your own win and fatal when spent on anything minor.
- Toxic Deluge: X is life (CR 107.3a, 119.4). Pay what kills what matters; X equal to your life total loses (CR 704.5a).
- Brainstorm: put back the cards you need least; the last card placed ends on top.
- Mystic Remora and Smothering Tithe: opponents generally can't afford the tax (Sperling lists Remora as a "truly broken" reason to keep).

## Implications for us
- Most of these are judgments about *when*, which a one-ply baseline can't make exactly. But each principle has a **blunder edge**: a decision where every strong player agrees, such as countering the counter, paying X = your life, or putting Counterspell back with Brainstorm. Those edges are testable, so the audit encodes them as a regression suite (`tests/blunders/`, [[Play Quality Audit]]).
- "Would this lose, or win, if everyone passed?" is computable with a dry run. It turns principles 1 and 2 into rules: counter what would make you lose, protect what would make you win, and leave the rest alone.
- Turn-order negotiation (principle 2) and role assessment (principle 5) need models of other players. They remain open (Q45, Q46).

## Open follow-ups
- Sugihara's priority-order play needs a model of what later players hold (Q45).
- An archenemy model for removal and attack targets (Q46).
- Search's evaluation ignores mana, tempo and assembled combo pieces (Q47).

## Sources
- Matt Sperling, "Can I Keep This? – How to Mulligan in cEDH", TopDeck.gg, 2023-01-06. https://topdeck.gg/articles/can-i-keep-this-how-to-mulligan-cedh
- Kevin Sugihara, "Whose Go Is It Anyway? Priority in Commander", Commander's Herald, 2023-01-19. https://commandersherald.com/whose-go-is-it-anyway-priority-in-commander
- Kaylani (revised by Tabata Marques), "cEDH Handbook – Threat Assessment", Cards Realm, 2020-01-17, updated 2021-01-27. https://mtg.cardsrealm.com/en-us/articles/cedh-handbook-threat-assessment
- Harvey McGuinness, "Interaction in cEDH", EDHREC, 2026-01-13. https://edhrec.com/guides/edhrec-guide-to-interaction-in-cedh
- Harvey McGuinness, "The Secret Lessons of Five cEDH Staples", EDHREC, 2026-09-08. https://edhrec.com/articles/the-secret-lessons-of-five-cedh-staples
- Mike Flores, "Eight Core Principles of 'Who's the Beatdown?'", Star City Games, 2012-03-16. https://articles.starcitygames.com/articles/eight-core-principles-of-whos-the-beatdown/
- Gavin Verhey, "The Main Course", Wizards of the Coast, 2017-08-03. https://magic.wizards.com/en/news/feature/main-course-2017-08-03
- Mason Clark, "Improving Your Sequencing in Magic: The Gathering", Card Kingdom blog, 2021-10-21. https://blog.cardkingdom.com/improving-your-sequencing-in-magic-the-gathering/
- Commander Spellbook, Ad Nauseam + Angel's Grace (combo 1). https://commanderspellbook.com/combo/1
- Magic: The Gathering Comprehensive Rules, effective 2026-06-19 (local copy, `docs/_external/cr-lf.txt`).

The articles were read through a summarizing fetch, not in full; the quotes above are the short excerpts it returned. Reid Duke's sequencing article (TCGplayer, 2023-12-16) turned up only as a stub, and Frank Karsten's mulligan simulations only secondhand, so neither is relied on here.
