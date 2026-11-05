---
type: milestone
status: in-progress
milestone: M15
tags: [milestone, cards, cedh, coverage]
updated: 2026-11-05
---

# M15: Tournament Meta Decks

**Goal:** the 30 real tournament lists in `tests/fixtures/meta/2026-11/` play full games.
- The lists are the top 30 cEDH commanders by EDHTop16 meta share, about 59% of the field ([[cEDH Meta Snapshot 2026-11]]).
- They are measured by the same verified-card standard as every other card.
- The work is ordered so the engine features with the most leverage come first. They are also the base for every other card.

This is [[M11 Full Card Pool]]'s continuous card work, pointed at real lists. M11's exit criterion is now measured on this corpus (Q43). M15 runs alongside [[M13 Goal-Directed Play]] and feeds it real win lines (13.3).

## Checklist
- [x] 15.0 Corpus, research note, per-deck readiness on the dashboard, `ready.list` ratchet test
- [ ] 15.1 Override-only staples: cards in two or more lists that need no new engine feature, most-played first (City of Traitors in 17 lists, Emergence Zone, Starting Town, Talon Gates of Madara, Vexing Bauble, Hexing Squelcher, Ranger-Captain of Eos…)
- [ ] 15.2 Feature pack A (done 2026-11-04: Sagas, cast/play permissions, modal double-faced cards, mandatory target change; left: transform DFCs, split/adventure, battles, control of a spell): multi-face cards (split CR 709, double-faced CR 712, adventurer CR 715, battles CR 310), cast/play permissions, stack manipulation (CR 115.7, 707.10), Sagas (CR 714)
- [ ] 15.3 Feature pack B:
  - cost keywords (evoke, bargain, gift, harmonize, spree, buyback, splice, entwine, escalate, casualty, cleave, plot, improvise; cycling)
  - extra turns
  - as-enters choices; mana restrictions
  - hybrid/Phyrexian mana outside casting
  - clone exceptions
  - vehicles
  - prowess/exalted/battle cry/magecraft; undying/persist/modular
  - energy; more predefined tokens
- [ ] 15.4 The long tail, deck by deck, closest to fully verified first (dashboard order). Ready: 04-rograkh-silas
- [ ] 15.5 Validation: all 30 decks fuzzed with 0 violations, a meta pod spec, dashboard regenerated, lists handed to M13 13.3

## Exit criteria
- **All 30 lists fully verified:** `kiln deck check` reports `experiment_ready` for every deck, and every deck is listed in `ready.list`.
- **Fuzz:** `kiln dev fuzz --verified --decks tests/fixtures/meta/2026-11/*.txt --policy mixed --games 2000 --commander` gives 0 invariant violations.
- **Pod spec:** a 4-deck pod spec of real lists runs, with its realism block recorded.
- **No regressions:** blunders and puzzles hold. Cost stays within M13's 1.5× budget.

## Plan
### Design decisions
| # | Decision | Why |
|---|---|---|
| T1 | **Dated corpus folders** (`tests/fixtures/meta/<yyyy-mm>/`). Each file holds card names and a header naming the event, date, finish, EDHTop16 page and TopDeck original. No player names. | Reproducible and attributable. Later snapshots sit beside it. No Oracle text (ADR-0002). |
| T2 | **Order engine work by slots unlocked**; author the long tail deck by deck, closest first. | Each feature pack moves many lists at once. Finishing decks one at a time makes "decks playable" climb steadily. |
| T3 | **A ratchet, not a target list:** `ready.list` names the fully verified decks. `crates/kiln-testkit/tests/meta_corpus.rs` keeps them verified, keeps every list legal, and fails when a newly verified deck isn't listed. | Progress is recorded in the repository and can't silently regress. |
| T4 | **Per-deck readiness on the dashboard:** the "Decklist corpus: decks" section of `kiln data coverage --dashboard --decklists DIR` (`DeckReadiness`). | The work queue for 15.4 comes from the tool, not a hand-kept list. |
| T5 | **Same card standard:** an override or parser template, plus a CR-cited real-card scenario (ADR-0007). Rust escapes only for truly unique cards. | No second tier of "good enough" cards. Q53 asks whether all 32k cards need a different tier. |

### Feature packs (from [[cEDH Meta Snapshot 2026-11]])
| Pack | Feature | Slots unlocked | Notes |
|---|---|---|---|
| A | Multi-face cards: MDFC, transform, adventure, split, battle | 77 (25 lists) | `CardDef` gets per-face characteristics. Objects carry face state that layers read. Casting and playing choose a face. Remove the `card.rs` and `library.rs` "multi-face layouts" rejections; the data side (`kiln-data` `Layout`, `FaceRecord`) is ready. Commanders Ral, Kefka, Etali and Brigid. Also unblocks 846 pool cards. |
| A | Cast/play permissions | 86 (28 lists) | Generalise `MayCastThisTurn` and `MayCastFromExile` into a permission: zone, duration, who, play vs cast, and cost changes such as granted flashback. |
| A | Stack manipulation | 65 (25 lists) | Single-target change (CR 115.7a), control of a spell (Commandeer), copy an ability (CR 707.10). Builds on `ChangeTargets`, `CopySpell` and `GainControl`. |
| A | Sagas (CR 714) | 13 (13 lists) | Urza's Saga only, but it's in 13 lists. |
| B | Mana restrictions and as-enters choices | 80 (22 lists) | `support.rs` rejects these today: timing-restricted mana abilities, "as this enters, choose", Cavern's uncounterable rider. |
| B | Cost keywords | ~45 (20 lists) | The free Elementals (evoke), Beseech the Mirror (bargain), Into the Flood Maw (gift), Nature's Rhythm (harmonize). |
| B | Extra turns, clone exceptions, hybrid/Phyrexian outside casting, vehicles, minor keywords, energy, tokens | ~150 | Ordered by slots. |
| B | Found in 15.1 | — | ~~Granting abilities~~ and ~~mana spent~~ done (part 2); still open: Enduring Vitality (returns as a noncreature enchantment), Mockingbird (copy filter by mana spent).<br>**Exactly N distinct targets** in one slot ("two target players"): Gleaming Splendor (5).<br>**{X} in activation costs:** Treasure Vault, Candelabra of Tawnos, Magus of the Candelabra.<br>**"Return a permanent you control" as a cost:** Daze. |

## Progress
| Phase | Status | Notes |
|---|---|---|
| 15.0 | ✅ 2026-11-03 | 30 lists saved. Research note written. Dashboard "Decklist corpus: decks" section added. `meta_corpus` ratchet test added (`ready.list` empty). Baseline: 1,607 / 3,000 slots verified (53.6% with basics, `kiln deck check`); 52.8% of the 2,941 non-basic copies (dashboard); 728 distinct cards to go; 0 decks fully verified. Closest: Rograkh/Silas, Kefka, Tivit (28 cards each), Malcolm/Vial Smasher (29). |
| 15.1 | in progress (2026-11-03) | **48 cards verified**, 1,607 → 1,846 / 3,000 slots (61.5%; dashboard 60.9% of non-basic copies). Cards:<br>• Lands: City of Traitors, Emergence Zone, Starting Town, Talon Gates of Madara, Tarnished Citadel, Crystal Vein, Great Furnace, Seat of the Synod, Spire of Industry, Geier Reach Sanitarium, Inventors' Fair<br>• Spells: Borne Upon a Wind, Culling the Weak, Infernal Plunge, Sacrifice, Entomb, Unmarked Grave, Noxious Revival, Force of Vigor, Submerge, Grapeshot<br>• Copies: Copy Enchantment, Mirrormade, Clever Impersonator, Copy Artifact, Phyrexian Metamorph<br>• Creatures: Valley Floodcaller, Ranger-Captain of Eos, Spellseeker, Formidable Speaker, Imperial Recruiter, Recruiter of the Guard, Goblin Engineer, Voice of Victory, Deathrite Shaman, Sheoldred the Apocalypse, Elves of Deep Shadow, Ornithopter, Lotho<br>• Artifacts and enchantments: Relic of Legends, Expedition Map, Training Grounds, Earthcraft, Grinding Station, Staff of Domination, Manifold Key, Deafening Silence, Ethersworn Canonist<br>**Engine features:** cast as though it had flash (CR 601.3b; all spells or noncreature only), "when you play a land" triggers (CR 305.1), "your Nth turn of the game" (`Player::turns_taken`), opponents can't cast noncreature spells, one noncreature / one nonartifact spell each turn, power/toughness caps in filters, `all` conditions, tapped and remembered tokens (mobilize).<br>**Bug found by fuzzing:** creating two or more tokens at once could leave the second out of the layer cache (`create_tokens` bumped the epoch before inserting; regression scenario `m15-voice-of-victory-anthem`).<br>Golden replays re-blessed: the state hash now includes `turns_taken`; choices and results are unchanged.<br>**Part 2 (2026-11-04): 22 more cards**, 1,923 / 3,000 slots (64.1%; dashboard 63.5%).<br>• Cards: High Fae Trickster, Sculpting Steel, Sylvan Safekeeper, Clock of Omens, Summoner's Pact, Eladamri's Call, Solve the Equation, Undercity Sewers, Hullbreaker Horror, Tataru Taru, The Cabbage Merchant, Vexing Bauble, Hexing Squelcher, Cryptolith Rite, Paradise Mantle, Rain of Filth, Legolas's Quick Reflexes, …<br>• Engine features: **granting abilities** (`grant_ability` static, `gain_ability` until end of turn; each granted ability is a hidden definition whose abilities layer 6 adds, CR 613.1f); triggers that trigger only once each turn; `triggering_players_turn`; `combat_damage_to_player { what, to }` (CR 510.2); **mana spent to cast** (CR 601.2h; recorded only when a definition asks).<br>• Fixed: Deafening Silence and Ethersworn Canonist now make games record spells cast even in pools with no triggered abilities. |
| 15.2 | in progress (2026-11-04) | **Sagas (CR 714)**: lore counters, `chapter` triggers (714.2b), a lore counter as a Saga enters (714.3a) and as its controller's precombat main phase begins (714.3c), the sacrifice SBA (714.4, 704.5s). Also:<br>• permanent ability grants (`gain_ability` with `permanent`)<br>• token types and abilities (`creature.types`, `creature.abilities`)<br>• `pump_per`, +1/+1 per matching object counted after layer 4 (613.4c)<br>• the `mana_cost_in` filter<br>**Urza's Saga verified** (13 lists): 1,936 / 3,000 slots (64.5%). Closest decks: Rograkh/Silas, Thrasios/Tymna, Tivit, 17 cards each.<br>**Cast/play permissions (2026-11-04):**<br>• permissions say whether lands may be played and whether mana of any type can pay, and last this turn or while the card stays exiled (`may_play`)<br>• granted flashback equal to the mana cost (`gain_flashback`, CR 702.34a), kept as the card moves to the stack<br>• player rules to play from your graveyard and to exile instead of going to your graveyard (Yawgmoth's Will)<br>• `max_if` modal maximums ("choose both if you control a commander")<br>• `cards_in_hand`<br>• **Fixed:** a "you may cast that card" permission (Ragavan) let an exiled land be played; regression `m15-ragavan-exiled-land`<br>Cards: Strike It Rich, Jeska's Will, Flashback, Snapcaster Mage, Past in Flames, Yawgmoth's Will, Mnemonic Betrayal. 1,973 / 3,000 slots (65.8%). Rograkh/Silas is 13 cards from fully verified.<br>Still open: Will of the Jeskai (an empty hand may still "discard" and draw five), Praetor's Grasp (searching an opponent's library), Professional Face-Breaker ("one or more creatures" batch trigger), Sevinne's Reclamation ("if cast from a graveyard").<br>**Extra turns (CR 500.7)** with "at the beginning of that turn's end step" set up as a delayed trigger when the turn begins; Defense Grid (`not_on_controllers_turn`); delirium (`card_types_in_graveyard`); Twincast, Flare of Duplication, Chromatic Star, Final Fortune, Last Chance, Defense Grid, Demonic Counsel verified. **2,001 / 3,000 slots (66.7%).** Rograkh/Silas: 7 cards left (Beseech the Mirror, Birgi, Daze, Into the Flood Maw, Misdirection, Praetor's Grasp, Snap).<br>**2026-11-04, first real deck fully verified: 04-rograkh-silas.txt** (CCS $20k Qualifier #2 winner) is in `ready.list`.<br>Features:<br>• bargain (CR 702.166)<br>• gift (CR 702.174) with conditional target slots (`when`)<br>• **modal double-faced cards** (CR 712): each face is a pooled definition linked to the other; the card is its front face outside the stack and battlefield; cast or play either face (`ChooseFace`)<br>• mana kept until end of turn (Birgi)<br>• mandatory target change (CR 115.7a) and `single_target`<br>• searching another player's library<br>• return-to-hand costs; untap up to N; face-down search exile<br>Cards: Daze, Snap, Beseech the Mirror, Praetor's Grasp, Misdirection, Into the Flood Maw, Birgi // Harnfel.<br>**Fixed:** Sylvan Library skipped a commander's CR 903.9b choice (fuzz invariant 9).<br>**Policy:** greedy cast Final Fortune with no win and lost (111 of 100-game losses by effect → 2); new folly `extra_turn_then_lose` and blunder position `final-fortune-without-a-win`.<br>The real list fuzzed 400 + 100 four-player games: 0 violations.<br>**2026-11-05, second deck fully verified: 18-kefka.txt** (Collectible Ventures 10K, 2nd) is in `ready.list`.<br>Features:<br>• Samut's granted split second (CR 702.61a)<br>• "choose a creature type" (CR 205.3m; options are the pool's creature types) and mana spendable only on a creature spell of the chosen type that can't be countered (Cavern of Souls)<br>• played lands and lands put onto the battlefield by effects ask their "as this enters, choose" (CR 614.12)<br>• gaining control of a spell (CR 110.2) and "exile two blue cards" alternative costs (Commandeer)<br>• "if it's a [type]" on an object followed through a move (Essence Flux)<br>• "as many times as you choose" loops gated by their payment (CR 119.4) and shuffling all but the top N (Lim-Dûl's Vault)<br>• **emblems** (CR 114): objects in the command zone whose triggered abilities function there (CR 114.4); Tezzeret, Cruel Captain<br>• "becomes an artifact creature" with no duration (layer 4 card types, CR 613.1d)<br>• **nonmodal (transforming) double-faced cards** (CR 712.2, 701.27): the back face is never cast or played; `transform` keeps the object (CR 712.18) and follows 701.27c, d and f; Kefka, Court Mage<br>• "card types among cards discarded this way"<br>**Fixed by fuzzing:** a Cavern of Souls put onto the battlefield by an effect asked its creature type but the effect couldn't take the answer (regression `m15-cavern-of-souls-fetched`).<br>**2,082 / 3,000 slots (69.4%).** Kefka fuzzed 400 mixed + 100 greedy four-player games: 0 violations. Closest decks now: Tivit (13 left), Thrasios/Tymna, Nick Fury, Malcolm/Vial Smasher (14 each). |

## After M15: the path to every card
The headline goal is every official card and interaction. After the meta decks:
1. **Drive work by the dashboard's mechanic and keyword slices** across all 32k Commander-legal cards. Prefer parser templates over per-card overrides, since one template covers many cards and the renderer lint keeps it honest.
2. **Finish the multi-face family:** flip, meld, rooms, prototype, class, case, leveler, mutate.
3. **Remaining mechanics from M11's open item:** face-down (morph, disguise, cloak, manifest), day/night, monarch, initiative and dungeons, the Ring tempts you, Attractions and stickers, restart and subgames.
4. **Then [[M12 More Formats & Bindings]].**
5. **Q53:** decide whether one hand-written scenario per card scales to 32k cards, or whether a second trust tier is needed (parsed + renderer lint + generated smoke scenario + fuzz). Any such tier would be a new ADR next to ADR-0007, not a change to it.

## Related
[[cEDH Meta Snapshot 2026-11]] · [[M11 Full Card Pool]] · [[M13 Goal-Directed Play]] · [[Coverage Report]] · [[ADR-0007 Card Definition Approach]] · [[Roadmap]]
