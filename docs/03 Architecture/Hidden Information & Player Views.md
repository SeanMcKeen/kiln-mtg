---
type: architecture
status: draft
tags: [architecture, hidden-information, policies, fairness]
updated: 2026-11-03
---

# Hidden Information & Player Views

## Why this matters
Simulation results are only valid if no policy can see what its player couldn't see. A search AI that peeks at opponents' hands or library order inflates the results. So does an LLM that's shown the full state. Fairness has to be **enforced by construction**: policies receive only a `PlayerView`.

For the proposed GUI and external terminal agents, this must also cover transport, log search, exports, original replay files and filesystem access. A general coding agent running as the host user can read host artifacts despite a redacted MCP response. [[Workbench Play Sessions]] defines viewer/controller scope and distinguishes unrestricted analysis from isolated seat evaluation; [[Workbench Logs and Reports]] defines projected historical logs. These are additional M14 requirements, not a claim that the current process boundary is a sandbox.

## What a player knows
| Information | Visible to |
|---|---|
| Public zones (battlefield, graveyards, stack, exile face-up, command) | everyone |
| Own hand | owner |
| Others' hands | count only, plus **known cards** (revealed, or tutored to hand while revealed) |
| Libraries | count only, plus known positions (scry, "look at the top", Vampiric Tutor put on top) |
| Face-down permanents and spells (CR 708) | controller can look; others see a 2/2 face-down object |
| Face-down exile (foretell, hideaway, etc.) | per card rules |
| Choices made secretly (CR 101.4a) | hidden until revealed |
| RNG state | nobody |

## Knowledge tracking
The engine maintains, per player, a **knowledge set** over hidden objects: "player P knows object O is card C at location L since event E". Knowledge is created by reveal, look, search-then-reveal, and so on. Knowledge is invalidated by:
- shuffles (CR 701.24 *Shuffle*)
- zone changes into a hidden zone with unknown position
- object identity changes (CR 400.7)

> [!warning] Subtle case
> When a player tutors a card to hand *without* revealing it, opponents know the hand count increased and that a card left the library, but not which card. Search AIs must model this ("one unknown card from the library").

**Cards in front of the deciding player** (as implemented): while a player's own pending `choose_card` decision offers cards (a library they search, CR 701.23a; cards they look at with Brainstorm or a scry), `PlayerView::card` shows those cards to that player, and `determinize` leaves them in place. The option labels name them already. Until 2026-11-02 they were hidden, so every policy chose tutor targets and Brainstorm returns blind ([[Play Quality Audit]]).

## PlayerView API (sketch)
```rust
pub struct PlayerView<'g> { /* borrows GameState, filters on access */ }
impl PlayerView<'_> {
    fn me(&self) -> PlayerId;
    fn object(&self, id: ObjectRef) -> VisibleObject;   // Hidden { zone, owner } or Known { card, characteristics… }
    fn zone(&self, z: ZoneRef) -> ZoneSummary;          // counts + visible contents
    fn known_cards_in(&self, z: ZoneRef) -> Vec<(Position?, CardId)>;
    fn history(&self) -> &PublicLog;                   // public events only
}
```
- The view is **borrowed and lazy**. It doesn't copy the state, so it's cheap enough to build per decision.
- Serialization of a view (for the MCP, LLM, Python or WASM boundaries) is in [[Output Formats & Report Schema]] and [[C - LLM Live Decisions]].

## Determinization (for search)
[[D - Search AI]] samples hidden information consistent with a `PlayerView`:
- opponents' unknown hand cards and library order are drawn from their **decklist minus known locations**
- cards the viewer's pending choice shows them stay as they are
- **library cards the viewer knows stay where they are** (M13 13.2, Q50): a card put on top of a library is known to whoever could see it go there. From a hand or a library (Brainstorm's put-backs, Imperial Seal, Vampiric Tutor, a scry), its owner knows it; from a public zone, everyone does (CR 400.2). The engine records it in `known_in_library` and forgets it when the card leaves the library or the library is shuffled (CR 701.24a, the mulligan's shuffle included). The bottom isn't recorded: cards often go there in a random order nobody sees. Before 13.2 every sample reshuffled the viewer's library except a Citadel-style visible top, so a Sealed card was lost in every dry run and playout.
- this assumes decklists are known (open decklists, which are standard for cEDH testing), or else a configured prior

Whether opponents' decklists are known to a policy is an **experiment-spec flag**, `open_decklists: true|false`. See [[Experiment Spec]].

## Related
[[Randomness]] · [[Policy Interface]] · [[Design Principles]] §5
