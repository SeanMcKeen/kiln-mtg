---
type: research
status: complete
tags: [research, cedh, data, cards, coverage]
updated: 2026-11-03
---

# cEDH Meta Snapshot 2026-11

## Question
Which real cEDH decks should Kiln support first? How far is the engine from playing them, and what engine work closes the gap? This resolves Q43 (tournament decklists for [[M11 Full Card Pool]]'s exit criterion) and is the evidence behind [[M15 Tournament Meta Decks]].

## Findings

### Where real lists come from
- [[cEDH Ground-Truth Data]] planned to use EDHTop16's GraphQL API. That API now serves only the site's persisted queries (Q43).
- The site's **public rendered pages** have everything needed, through ordinary page views:
  - the meta table: 6 months, events with 50+ players, 20+ entries per commander
  - per-commander result lists
  - per-entry decklist pages listing all 100 cards with a link to the TopDeck.gg original
- EDHTop16 publishes no terms of use (about page, `llms.txt`), and its source repository is no longer public.
- What we keep:
  - card names, quantities and source URLs only
  - no player names (the URLs attribute each list)
  - no Oracle text (ADR-0002)
  - fetched one page at a time

### The meta (EDHTop16, 6 months to 2026-11-03, 50+ player events)
| # | Commander(s) | Meta share | Entries |
|---|---|---|---|
| 1 | Kraum, Ludevic's Opus / Tymna the Weaver | 7.38% | 1,299 |
| 2 | Kinnan, Bonder Prodigy | 6.66% | 1,172 |
| 3 | Rograkh, Son of Rohgahh / Thrasios, Triton Hero | 5.03% | 885 |
| 4 | Rograkh, Son of Rohgahh / Silas Renn, Seeker Adept | 4.40% | 774 |
| 5 | Sisay, Weatherlight Captain | 3.80% | 669 |
| 6 | Thrasios, Triton Hero / Tymna the Weaver | 2.94% | 517 |
| 7 | Ishai, Ojutai Dragonspeaker / Rograkh, Son of Rohgahh | 2.04% | 359 |
| 8 | Dargo, the Shipwrecker / Tymna the Weaver | 2.04% | 359 |
| 9 | Ral, Monsoon Mage // Ral, Leyline Prodigy | 1.99% | 350 |
| 10 | Vivi Ornitier | 1.77% | 311 |
| 11 | Etali, Primal Conqueror // Etali, Primal Sickness | 1.59% | 280 |
| 12 | Magda, Brazen Outlaw | 1.56% | 274 |
| 13 | Thrasios, Triton Hero / Yoshimaru, Ever Faithful | 1.43% | 251 |
| 14 | Nick Fury, Agent of S.H.I.E.L.D. | 1.40% | 246 |
| 15 | Tayam, Luminous Enigma | 1.31% | 230 |
| 16 | Crystal, Inhuman Princess | 1.27% | 223 |
| 17 | Ob Nixilis, Captive Kingpin | 1.19% | 209 |
| 18 | Kefka, Court Mage // Kefka, Ruler of Ruin | 0.95% | 167 |
| 19 | Tivit, Seller of Secrets | 0.87% | 153 |
| 20 | Malcolm, Keen-Eyed Navigator / Vial Smasher the Fierce | 0.80% | 140 |
| 21 | Winota, Joiner of Forces | 0.78% | 138 |
| 22 | Lumra, Bellow of the Woods | 0.77% | 135 |
| 23 | Arcum Dagsson | 0.75% | 132 |
| 24 | K'rrik, Son of Yawgmoth | 0.74% | 131 |
| 25 | Rowan, Scion of War | 0.68% | 119 |
| 26 | Brigid, Clachan's Heart // Brigid, Doun's Mind | 0.66% | 117 |
| 27 | The Cabbage Merchant | 0.61% | 108 |
| 28 | Zirda, the Dawnwaker | 0.61% | 107 |
| 29 | Inalla, Archmage Ritualist | 0.60% | 106 |
| 30 | Glarb, Calamity's Augur | 0.59% | 103 |

- The top 30 cover **≈59% of all entries**. Ranks 31–48 are each 0.3–0.56%: Scion of the Ur-Dragon, Kenrith, Marneus Calgar, Terra, Rocco, Thrasios / Vial Smasher, Aang, Raph & Mikey, Yuriko, Derevi, The Wandering Minstrel, Urza, Leonardo / Michelangelo, Atraxa (Grand Unifier), Malcolm / Tana, Gwenom, The Gitrog Monster, Kediss / Malcolm.
- Other trackers agree on the leaders (Kraum/Tymna, Kinnan, the Rograkh pairs, Sisay):
  - cedhstats.org's monthly totals
  - EDHMeta's 2026 overview, which describes a healthy meta with no deck above about 9%

### The 30 lists chosen
- **Rule:** for each of the top 30 commanders, the best finish (1st preferred) at the largest event dated 2026-05-03 or later.
- **Judgement calls:**
  - **Dargo/Tymna:** the 61-player win was taken over a 2nd place at 91 players.
  - **Ral:** of two 71-player wins, the first one listed.
  - **No win in the window**, so the best 2nd place is used: Ob Nixilis, Kefka, K'rrik, Rowan, Inalla, Glarb.
  - **Winota and Zirda:** only the first rows of their result pages were read, so a larger win further down can't be ruled out.
- The lists are in `tests/fixtures/meta/2026-11/`. Each file's header names the event, date, finish, EDHTop16 page and TopDeck original.
- All 30 are legal 100-card lists. No card is newer than the 2026-10-20 card DB.

| File | Event, date, finish | Verified | Parsed | Unsupported |
|---|---|---|---|---|
| 01-kraum-tymna | Just Jam D-Grid, 2026-05-30, 1st/200 | 68 | 1 | 31 |
| 02-kinnan | SIEGE cEDH 10K, 2026-06-13, 1st/308 | 62 | 2 | 36 |
| 03-rograkh-thrasios | Pittsburgh 2026 t/cEDH, 2026-07-11, 1st/195 | 56 | 2 | 42 |
| 04-rograkh-silas | CCS $20k Qualifier #2, 2026-06-13, 1st/125 | 72 | 0 | 28 |
| 05-sisay | Nacional de CEDH 100K, 2026-08-29, 1st/123 | 62 | 1 | 37 |
| 06-thrasios-tymna | Land, Go Open 10k, 2026-05-23, 1st/212 | 68 | 1 | 31 |
| 07-ishai-rograkh | The Cookout 2026, 2026-08-29, 1st/238 | 65 | 1 | 34 |
| 08-dargo-tymna | MBG Mox Diamond Event, 2026-08-08, 1st/61 | 51 | 5 | 44 |
| 09-ral | CEDH Monthly Dual Land (June), 2026-06-06, 1st/71 | 48 | 4 | 48 |
| 10-vivi | The Bonfire 2, 2026-05-16, 1st/59 | 52 | 2 | 46 |
| 11-etali | The Quest $10k, 2026-05-16, 1st/260 | 53 | 3 | 44 |
| 12-magda | Bonfire 3, 2026-07-18, 1st/70 | 24 | 3 | 73 |
| 13-thrasios-yoshimaru | CIQ East Coast Gaming, 2026-09-19, 1st/63 | 57 | 3 | 40 |
| 14-nick-fury | Ohio cEDH Highlander 3, 2026-09-26, 1st/123 | 65 | 2 | 33 |
| 15-tayam | Commandergeddon 10, 2026-06-05, 1st/173 | 50 | 2 | 48 |
| 16-crystal | cEDH at New City Brewery, 2026-09-05, 1st/64 | 61 | 2 | 37 |
| 17-ob-nixilis | Mulligan Championship (Oct), 2026-10-04, 2nd/69 | 52 | 5 | 43 |
| 18-kefka | Collectible Ventures 10K, 2026-10-10, 2nd/94 | 72 | 0 | 28 |
| 19-tivit | Rule Them All EU Qualifier, 2026-05-17, 1st/61 | 72 | 0 | 28 |
| 20-malcolm-vial-smasher | Land Go Expo Nashville, 2026-05-24, 1st/112 | 71 | 1 | 28 |
| 21-winota | Best in the West Platinum 3K, 2026-07-18, 1st/72 | 39 | 5 | 56 |
| 22-lumra | NJcEDH SINKHOLE 2, 2026-07-19, 1st/137 | 32 | 8 | 60 |
| 23-arcum-dagsson | TM Circuit Verse 1, 2026-05-30, 1st/105 | 36 | 11 | 53 |
| 24-krrik | Nacional de CEDH 100K, 2026-08-29, 2nd/123 | 46 | 7 | 47 |
| 25-rowan-scion-of-war | Win a Badlands CIQ, 2026-07-18, 2nd/60 | 36 | 5 | 59 |
| 26-brigid | K-Town Beatdown #4, 2026-07-11, 1st/56 | 44 | 4 | 52 |
| 27-cabbage-merchant | CEDH Tournament 8, 2026-08-15, 1st/63 | 31 | 4 | 65 |
| 28-zirda | Beyond CEDH August, 2026-08-22, 1st/61 | 42 | 4 | 54 |
| 29-inalla | Mox Mania II, 2026-07-18, 2nd/74 | 58 | 2 | 40 |
| 30-glarb | 802cEDH Hot Heels 2, 2026-06-13, 2nd/58 | 62 | 1 | 37 |

The counts are per card slot, from `kiln deck check`, and include basic lands.

**Totals:**
- 1,607 of 3,000 slots verified (53.6%); no deck is fully verified.
- 728 distinct cards are not verified, filling 1,391 slots. 496 of them appear in only one list.
- 25 of the 32 distinct commander cards aren't verified yet. Only Kraum, Tymna, Kinnan, Thrasios, Rograkh, Silas Renn and Tivit are.

**Most common unverified cards (number of lists):**

| Lists | Cards |
|---|---|
| 17 | City of Traitors |
| 13 | Emergence Zone, Starting Town, Urza's Saga |
| 12 | Borne Upon a Wind, Hexing Squelcher |
| 11 | Talon Gates of Madara, Jeska's Will, Vexing Bauble, Cavern of Souls |
| 10 | Final Fortune, Ranger-Captain of Eos, Redirect Lightning, Valley Floodcaller, Beseech the Mirror |
| 9 | Commandeer, Tarnished Citadel, Misdirection, Nature's Rhythm, Birgi |

### What blocks them
- **Method:** each unverified card's Oracle text was matched against patterns for engine features the IR lacks (`support.rs` rejections; the IR inventory in `crates/kiln-cards/src/ir.rs`). The classification is a heuristic for planning, not a verdict: a card can need more than its patterns show.
- **447 of the 728 cards (823 slots)** match no missing feature. They need only an override plus a scenario, the [[M11 Full Card Pool]] C4 loop.
- The rest:

| Feature | Cards | Slots | Lists | Examples |
|---|---|---|---|---|
| Cast/play from exile, graveyard or library top (beyond today's `MayCastThisTurn`) | 38 | 86 | 28 | Jeska's Will, Strike It Rich, Yawgmoth's Will, Past in Flames, Mnemonic Betrayal |
| Multi-face cards (MDFC, transform, adventure, split, battle), rejected even with an override (`card.rs` "multi-face layouts") | 36 | 77 | 25 | Birgi, Sink into Stupor, Invasion of Ikoria, Shatterskull Smashing; commanders Ral, Kefka, Etali, Brigid |
| Stack manipulation: change a single target, control a spell, copy an ability | 20 | 65 | 25 | Redirect Lightning, Misdirection, Commandeer, Flare of Duplication |
| Mana restrictions and timing-restricted mana abilities; as-enters choices (type, name) | 43 | 80 | 22 | Cavern of Souls, Mount Doom, Metallic Mimic, Disruptor Flute |
| Clones and type changes with exceptions | 23 | 37 | 17 | Mockingbird, Phyrexian Metamorph, Copy Enchantment, Mirrormade |
| Cost keywords: evoke, bargain, gift, harmonize, spree, buyback, splice, entwine, casualty, plot, improvise | ~20 | ~45 | 20 | Endurance, Solitude, Fury, Subtlety, Beseech the Mirror, Into the Flood Maw |
| Extra turns and combats, "lose the game at your next upkeep" | 11 | 21 | 13 | Final Fortune, Last Chance, Alchemist's Gambit |
| Hybrid or Phyrexian mana outside casting costs | 12 | 24 | 13 | Emiel the Blessed, K'rrik, Spellskite |
| Planeswalker templates (loyalty itself works) | 9 | 17 | 14 | Teferi, Time Raveler; Tezzeret, Cruel Captain |
| Sagas (CR 714) | 1 | 13 | 13 | Urza's Saga |
| Vehicles and crew, cycling, prowess, exalted, battle cry, undying, modular, energy, more predefined tokens (Map, Junk, Gold, Powerstone, Blood) | ~35 | ~50 | — | Imposter Mech, Street Wraith, Noble Hierarch, Volatile Stormdrake |

- Several features build on IR that already exists: `ChangeTargets`, `CopySpell { new_targets }`, `GainControl`, `ExchangeControl` and `MayCastThisTurn` in `crates/kiln-cards/src/ir.rs`.
- One-off mechanics appear once each: Attractions (Command Performance), station, speed, companion (Zirda's), background, Doctor's companion, more than meets the eye.

## Implications for us
- **Q43 is resolved:** the M11 exit criterion can be measured on real lists. Run `kiln data coverage --dashboard --decklists tests/fixtures/meta/2026-11`.
- **Engine features in order of leverage:** multi-face cards, cast/play permissions, stack manipulation and Sagas unlock about 240 slots across all 30 lists. Multi-face cards also unblock 846 pool cards and four commanders.
- **Finish decks one at a time**, closest first: the dashboard's "Decklist corpus: decks" section lists them in order. Rograkh/Silas, Kefka and Tivit start 28 cards away.
- **Real lists feed [[M13 Goal-Directed Play]] 13.3** with real win lines (Thassa's Oracle + Demonic Consultation/Tainted Pact, Underworld Breach + Lion's Eye Diamond, Kinnan + Basalt Monolith). Q51 noted that the fixture decks lacked them.

## Open follow-ups
- **Refresh quarterly**, with a new dated folder beside `2026-11`:
  1. Refresh the card DB (`kiln data fetch`, `kiln data build`) so new sets resolve.
  2. Re-read the meta table.
  3. Pick lists by the same rule.
  4. Run `kiln deck check` on each.
- **Second lists for the top six commanders**, to sample build variance.
- **Ranks 31–48** once the top 30 are done.

## Sources
- EDHTop16 meta table (6 months, 50+ players): https://edhtop16.com/
- EDHTop16 commander pages, e.g. https://edhtop16.com/commander/Kinnan%2C%20Bonder%20Prodigy , and entry pages linked in each fixture's header
- EDHTop16 `llms.txt` and about page: https://edhtop16.com/llms.txt , https://www.edhtop16.com/about
- TopDeck.gg original lists, linked in each fixture's header
- cedhstats, cEDH tournament statistics: https://cedhstats.org/
- EDHMeta, "cEDH Metagame State: The BEST cEDH Decks of 2026": https://edhmeta.com/cedh-metagame-state-the-best-cedh-decks-of-2026/
- Scryfall Oracle cards bulk data, 2026-10-20 (local, not committed)
