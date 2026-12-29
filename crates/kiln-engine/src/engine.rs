//! The game: setup, the task-stack loop, and the decision boundary.
//!
//! Rules procedures are a stack of [`Task`]s stored in the state (M2 plan, D3).
//! [`Game::run`] pops and executes tasks until one needs a decision; then
//! [`Game::apply`] hands the choice to the task that asked. Because the whole
//! procedure position is plain data, a game can be cloned or serialized at
//! any decision (ADR-0004).

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use kiln_cards::ir;
use kiln_types::{CardType, CrRef, ObjectId, PlayerId};
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;

use crate::card::{CardDef, CardPool, DefId, Keywords};
use crate::decision::{Action, Choice, ChoiceError, DecisionId, DecisionKind, PendingDecision};
use crate::effects::{AbilityRef, EffectCtx, EffectTask};
use crate::events::Event;
use crate::rng::GameRng;
use crate::state::{
    Arena, Combat, GameObject, LossReason, Player, PlayerStatus, StableHasher, StackItem, Step,
    Target, TurnState, ZoneId,
};

/// Rules and harness options for one game.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GameRules {
    /// CR 103.4 (20), 103.4c (40 in Commander).
    pub starting_life: i64,
    /// CR 103.5: normally seven.
    pub starting_hand_size: u32,
    /// CR 402.2: normally seven.
    pub max_hand_size: u32,
    /// Harness limit, not a rule (M2 plan, D10): the game is aborted after this many turns.
    pub turn_limit: Option<u32>,
    /// Record the event log. Off for maximum throughput.
    pub log_events: bool,
}

impl GameRules {
    /// Commander rules: 40 starting life (CR 103.4c).
    pub fn commander() -> Self {
        Self {
            starting_life: 40,
            ..Self::default()
        }
    }
}

impl Default for GameRules {
    fn default() -> Self {
        Self {
            starting_life: 20,
            starting_hand_size: 7,
            max_hand_size: 7,
            turn_limit: Some(500),
            log_events: true,
        }
    }
}

/// Everything needed to start a game deterministically.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GameSetup {
    pub rules: GameRules,
    /// One deck per seat, in seat order.
    pub decks: Vec<Vec<DefId>>,
    pub seed: u64,
    /// CR 103.1: who plays first. `None` = chosen at random with the game RNG.
    pub first_player: Option<PlayerId>,
    /// Each seat's commanders (CR 903.3), not part of the deck list; empty
    /// outside Commander games.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commanders: Vec<Vec<DefId>>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SetupError {
    #[error("a game needs at least 2 players, got {0}")]
    TooFewPlayers(usize),
    #[error("at most 8 players are supported, got {0}")]
    TooManyPlayers(usize),
    #[error("deck {seat} contains unknown definition {def:?}")]
    UnknownDef { seat: usize, def: DefId },
    #[error("first player {0} isn't a seat in this game")]
    BadFirstPlayer(PlayerId),
    #[error("seat {seat} has {count} commanders; at most 2 are allowed (CR 903.3, 702.124)")]
    TooManyCommanders { seat: usize, count: usize },
}

/// Why a game ended without a rules result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AbortReason {
    TurnLimit,
}

/// How a game ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GameResult {
    /// CR 104.2a
    Win {
        player: PlayerId,
        turn: u32,
    },
    /// CR 104.4a
    Draw {
        turn: u32,
    },
    Aborted {
        reason: AbortReason,
        turn: u32,
    },
}

/// A suspended rules procedure (M2 plan, D3).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) enum Task {
    /// CR 103.5: draw opening hands.
    DrawOpeningHands,
    /// CR 103.5: one round of mulligan declarations.
    MulliganRound,
    MulliganDeclare {
        order: SmallVec<[PlayerId; 8]>,
        next: usize,
        takers: SmallVec<[PlayerId; 8]>,
    },
    MulliganBottom {
        player: PlayerId,
        remaining: u32,
    },
    BeginTurn,
    BeginStep,
    /// CR 117.5: `checked` = SBAs already done for this grant.
    Priority {
        checked: bool,
    },
    EndStep,
    Resolve,
    Cast(crate::cast::CastTask),
    /// CR 614.12: a played land's "as this enters, choose" answer, then the play.
    EnteringLand {
        player: PlayerId,
        card: ObjectId,
    },
    /// CR 712.11, 305.1: which face of a double-faced card is cast or played.
    ChooseFace {
        player: PlayerId,
        card: ObjectId,
        land: bool,
    },
    ManualPay(crate::cast::ManualPayTask),
    DeclareAttackers(crate::combat::AttackTask),
    /// CR 508.1g, 701.43d: the declared attackers still to be offered
    /// "you may exert [it] as it attacks".
    Exert {
        left: SmallVec<[ObjectId; 4]>,
    },
    /// CR 508.1g, 702.154a: the declared attackers with enlist still to be
    /// offered their enlist cost.
    Enlist {
        left: SmallVec<[ObjectId; 4]>,
    },
    DeclareBlockers(crate::combat::BlockTask),
    CombatDamage(crate::combat::DamageTask),
    Cleanup {
        discarded: bool,
    },
    Sba(crate::sba::SbaTask),
    /// CR 502.3: the active player determines which permanents untap;
    /// `asked` were offered "you may choose not to untap", `keep` stay tapped.
    Untap {
        asked: SmallVec<[ObjectId; 2]>,
        keep: SmallVec<[ObjectId; 2]>,
    },
    /// An effect being executed (M3 plan, B-D3).
    Effect(Box<crate::effects::EffectTask>),
    /// CR 608.2n: the last step of an instant or sorcery's resolution.
    FinishSpell {
        object: ObjectId,
    },
    /// Cipher (CR 702.99a-b): whether to encode the card on a creature.
    Cipher {
        object: ObjectId,
    },
    /// The last step of a payment plan: spend mana from the pool (CR 601.2h).
    SpendMana {
        player: PlayerId,
        spend: [u32; 6],
        /// The spell being cast, whose restricted mana may be spent (CR 106.6).
        spell: Option<ObjectId>,
    },
    /// CR 608.2n: the last step of an ability's resolution.
    FinishAbility {
        source: ObjectId,
        ability: u8,
    },
    /// CR 603.3: put pending triggered abilities on the stack.
    StackTriggers(crate::triggers::StackTriggersTask),
    /// Draw a card that a replacement effect may change (CR 614.11).
    Draw(crate::replacement::DrawTask),
    /// Proposing and answering a shortcut for a detected loop (CR 732.2).
    Shortcut(crate::loops::ShortcutTask),
    /// CR 103.6: opening-hand actions, the starting player first, then each
    /// other player in turn order.
    Pregame {
        order: SmallVec<[PlayerId; 8]>,
        next: usize,
    },
}

/// A "next spell you cast this turn" boon (Savage Summoning).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct SpellBoon {
    pub(crate) player: PlayerId,
    pub(crate) filter: ir::ObjectFilter,
    pub(crate) flash: bool,
    pub(crate) uncounterable: bool,
    pub(crate) counter: Option<ir::CounterKind>,
}

/// A game in progress (or finished).
#[derive(Debug, Clone)]
pub struct Game {
    pub(crate) pool: Arc<CardPool>,
    pub(crate) rules: GameRules,
    pub(crate) players: Vec<Player>,
    pub(crate) objects: Arena,
    pub(crate) battlefield: Vec<ObjectId>,
    pub(crate) stack: Vec<StackItem>,
    pub(crate) exile: Vec<ObjectId>,
    pub(crate) turn: TurnState,
    pub(crate) starting_player: PlayerId,
    pub(crate) combat: Option<Combat>,
    pub(crate) rng: GameRng,
    pub(crate) tasks: Vec<Task>,
    pub(crate) pending: Option<PendingDecision>,
    pub(crate) next_decision: u64,
    pub(crate) result: Option<GameResult>,
    pub(crate) events: Arc<Vec<Event>>,
    pub(crate) event_base: u64,
    pub(crate) event_archive: Option<Arc<dyn crate::history::EventArchive>>,
    pub(crate) event_count: u64,
    pub(crate) temporal: crate::temporal::TemporalCapture,
    /// Until-end-of-turn power/toughness changes (layer 7c, CR 613.4c), ended in cleanup (CR 514.2).
    /// Continuous effects from resolved spells and abilities (CR 611.2).
    pub(crate) effects: Vec<crate::layers::ContinuousEffect>,
    /// The latest timestamp handed out (CR 613.7).
    pub(crate) timestamp: u64,
    /// Bumped whenever characteristics may have changed (not hashed).
    pub(crate) layer_epoch: u64,
    /// Computed characteristics for the current epoch (not hashed).
    pub(crate) layer_cache: crate::layers::LayerCache,
    /// "Activate only once each turn" abilities activated this turn (CR 602.5b).
    pub(crate) activated_this_turn: Vec<(ObjectId, u8)>,
    /// Triggered abilities that trigger only once each turn and already did
    /// (source, ability index).
    pub(crate) triggered_this_turn: Vec<(ObjectId, u8)>,
    /// Each resolution of an ability this turn (source, ability index), for
    /// "the second time this ability has resolved this turn".
    pub(crate) resolved_this_turn: Vec<(ObjectId, u8)>,
    /// Batched life-loss triggers waiting for the simultaneous loss to end
    /// ("one or more opponents each lose exactly 1 life", CR 603.2c).
    pub(crate) life_batch: Vec<crate::triggers::PendingTrigger>,
    /// Mana spent to cast each spell on the stack (CR 601.2h), recorded only
    /// when the pool asks for it ([`CardPool::tracks_mana_spent`]).
    pub(crate) mana_spent: Vec<(ObjectId, u32)>,
    /// The same, by mana type (WUBRG, C), when a definition asks
    /// (`mana_spent_of`).
    pub(crate) mana_spent_types: Vec<(ObjectId, [u32; 6])>,
    /// Permanents that entered as resolving spells ("if you cast it"),
    /// recorded only when the pool asks ([`CardPool::tracks_cast`]).
    pub(crate) cast_permanents: Vec<ObjectId>,
    /// Permanents whose evoke cost was paid (CR 702.74a), recorded with
    /// `cast_permanents`.
    pub(crate) evoked: Vec<ObjectId>,
    /// The X each permanent was cast with, for its "when this enters"
    /// abilities (CR 107.3m); recorded only when the pool asks.
    pub(crate) entered_x: Vec<(ObjectId, u32)>,
    /// Counters on objects (CR 122), sorted by object and kind.
    pub(crate) counters: Vec<(ObjectId, ir::CounterKind, u32)>,
    /// Triggered abilities waiting to be put on the stack (CR 603.3).
    pub(crate) pending_triggers: Vec<crate::triggers::PendingTrigger>,
    /// Permanents leaving the battlefield in the current simultaneous batch
    /// (CR 603.10a look-back). Empty except while a batch moves.
    pub(crate) leaving_batch: Vec<(ObjectId, DefId, PlayerId)>,
    /// Nesting depth of a simultaneous move outside the battlefield (a
    /// mill, a discard): zero except while one moves (CR 603.2c).
    pub(crate) move_batch: u8,
    /// Leaves-the-battlefield triggered abilities an effect gave a permanent
    /// (layer 6, e.g. "it gains \"When this token dies, draw a card\""), as
    /// it left: they look back too (CR 603.10a). Kept for the current batch.
    pub(crate) leave_grants: Vec<(ObjectId, AbilityRef)>,
    /// "One or more" triggers that fired in the current leaving batch
    /// (CR 603.2c).
    pub(crate) batch_fired: Vec<(ObjectId, u8)>,
    /// Loop detection (CR 732); not hashed, like the event log.
    pub(crate) loops: crate::loops::LoopTracker,
    /// Objects an ability of a permanent exiled and remembered, linked to
    /// that permanent's other abilities (CR 607.2a): (source, name, objects).
    pub(crate) linked: Vec<(ObjectId, String, SmallVec<[ObjectId; 2]>)>,
    /// The creatures tapped for each spell's convoke this turn (spell,
    /// creature; CR 702.51a), for "each creature that convoked ~".
    pub(crate) convoked: Vec<(ObjectId, ObjectId)>,
    /// Cards exiled "until [source] leaves the battlefield" (CR 610.3):
    /// (source, exiled card).
    pub(crate) exiled_until: Vec<(ObjectId, ObjectId)>,
    /// Which of a spell's "[A] or [B]" additional costs its caster chose
    /// (CR 601.2b): (spell, option).
    pub(crate) cost_choice: Vec<(ObjectId, u8)>,
    /// Energy counters each player has (CR 122.1), sorted by player.
    pub(crate) energy: Vec<(PlayerId, u32)>,
    /// Spells cast at instant speed only because of "as though it had flash
    /// if it targets [filter]": their targets must match (CR 601.3).
    pub(crate) flash_restricted: Vec<ObjectId>,
    /// Permanents whose activated abilities can't be activated this turn
    /// (Trickbind).
    pub(crate) no_activations_eot: Vec<ObjectId>,
    /// Players whose next spell this turn can't be countered (Mistrise Village).
    pub(crate) next_uncounterable: Vec<PlayerId>,
    /// "The next creature spell you cast this turn …" (Savage Summoning):
    /// until used or the turn ends.
    pub(crate) spell_boons: Vec<SpellBoon>,
    /// "Can't be blocked by creatures that player controls this turn" (The
    /// Black Gate): (attacker, player), until cleanup.
    pub(crate) unblockable_by: Vec<(ObjectId, PlayerId)>,
    /// "Target creature can't block ~ this turn" (Spin Engine; CR 509.1b):
    /// (blocker, attacker), until cleanup.
    pub(crate) cant_block_pairs: Vec<(ObjectId, ObjectId)>,
    /// "Target creature blocks ~ this turn if able" (CR 509.1c): (blocker,
    /// attacker), until cleanup.
    pub(crate) must_block_pairs: Vec<(ObjectId, ObjectId)>,
    /// The pairs of `must_block_pairs` that last only this combat (provoke,
    /// CR 702.39a); removed as combat ends.
    pub(crate) must_block_combat: Vec<(ObjectId, ObjectId)>,
    /// Spells that enter with an additional counter from a boon (CR 614.1c).
    pub(crate) boon_counters: Vec<(ObjectId, ir::CounterKind)>,
    /// How each spell's divided damage is split among its targets (CR 601.2d).
    pub(crate) divisions: Vec<(ObjectId, Vec<(Target, u32)>)>,
    /// Tokens that have left the battlefield (CR 704.5d candidates). Derived
    /// from the objects, so not hashed; tokens are only ever created on the
    /// battlefield, so a token elsewhere is always in this list.
    pub(crate) tokens_off_field: Vec<ObjectId>,
    /// Phased-out permanents and who controlled them as they phased out
    /// (CR 702.26): kept out of `battlefield`, so the game treats them as
    /// though they don't exist; their zone is still the battlefield.
    pub(crate) phased_out: Vec<(ObjectId, PlayerId)>,
    /// Player rules until a player's next turn: (affected, rule, ends as this
    /// player's next turn begins).
    pub(crate) player_rules: Vec<(PlayerId, kiln_cards::ir::PlayerRuleKind, PlayerId)>,
    /// Player rules for the rest of the game (Sea Gate Restoration).
    pub(crate) player_rules_forever: Vec<(PlayerId, kiln_cards::ir::PlayerRuleKind)>,
    /// Attachments (CR 303.4, 301.5): (attached object, host, bound to the
    /// object its own effect put onto the battlefield).
    pub(crate) attachments: Vec<(ObjectId, Target, bool)>,
    /// Spells being cast with mana spent as though it were any color
    /// (Opposition Agent).
    pub(crate) any_color_spells: Vec<ObjectId>,
    /// Copies of cards (CR 707.12); they cease to exist outside the stack and
    /// battlefield (CR 704.5e).
    pub(crate) copies: Vec<ObjectId>,
    /// Cards exiled face down (CR 406.3): no player may look at them.
    pub(crate) face_down: Vec<ObjectId>,
    /// Face-down spells and permanents (CR 708) and the cards they are.
    pub(crate) morphed: Vec<(ObjectId, crate::card::DefId)>,
    /// "It doesn't untap … for as long as [source] remains tapped": (the
    /// permanent, the source, the controller the source must keep).
    pub(crate) held_tapped: Vec<(ObjectId, ObjectId, Option<PlayerId>)>,
    /// Mana spent on an activated ability's cost, by source, until the
    /// ability notes it (Jeweled Amulet; tracked only when a definition asks).
    pub(crate) ability_mana: Vec<(ObjectId, [u32; 6])>,
    /// Damage can't be prevented this turn (CR 615.12; Alchemist's Gambit).
    pub(crate) unpreventable: bool,
    /// While combat damage is dealt (CR 510.2, simultaneously): the
    /// permanents a "prevent that damage. remove a counter" effect has
    /// already removed a counter from in this batch. Empty (`None`) at every
    /// decision, so not part of the state hash.
    pub(crate) damage_batch: Option<Vec<ObjectId>>,
    /// Prepared permanents and the copies of their prepare spells in exile
    /// (CR 722.3c).
    pub(crate) prepared: Vec<(ObjectId, ObjectId)>,
    /// Library cards whose identity and place a player knows because they
    /// were put on top where that player could see them (M13 13.2): `None`,
    /// everyone (from a public zone); `Some(p)`, their owner (Brainstorm's
    /// put-backs, Imperial Seal, a scry). Forgotten when the card leaves the
    /// library or the library is shuffled. Determinization keeps them.
    pub(crate) known_in_library: Vec<(ObjectId, Option<PlayerId>)>,
    /// Delayed triggered abilities waiting for their event (CR 603.7).
    pub(crate) delayed: Vec<crate::triggers::DelayedTrigger>,
    /// Spells cast this turn, by caster ("first ... each turn"; tracked only
    /// when the pool has triggers).
    pub(crate) cast_this_turn: Vec<crate::state::CastRecord>,
    /// Spells each player cast last turn (werewolves), by player.
    pub(crate) cast_last_turn: Vec<(PlayerId, u32)>,
    /// Permanents sacrificed this turn: who controlled each, its card types
    /// (`type_mask`) and the spell whose cost it paid, if any (Dargo).
    pub(crate) sacrificed_this_turn: Vec<(PlayerId, u8, Option<ObjectId>)>,
    /// Permanents that went from the battlefield to a graveyard this turn
    /// while creatures, with their controller then (morbid; CR 700.4).
    /// Kept only when the pool asks.
    pub(crate) died_this_turn: Vec<(PlayerId, DefId)>,
    /// The previous turn's active player (CR 731.2).
    pub(crate) last_active: Option<PlayerId>,
    /// Day (`Some(true)`), night (`Some(false)`) or neither (CR 731.1).
    pub(crate) day_night: Option<bool>,
    /// Renowned and monstrous permanents (CR 702.112b, 701.37b); a permanent
    /// that leaves is a new object without them (CR 400.7).
    pub(crate) designations: Vec<(ObjectId, kiln_cards::ir::Designation)>,
    /// Bitmask of players dealt combat damage this turn (tracked only when
    /// the pool has triggers).
    pub(crate) combat_damaged: u8,
    /// Bitmask of players dealt any damage this turn (tracked only when a
    /// definition asks: bloodthirst).
    pub(crate) damaged: u8,
    /// (source, player) pairs: combat damage dealt this turn, recorded only
    /// when a definition asks (Hope of Ghirapur).
    pub(crate) combat_damage_by: Vec<(ObjectId, PlayerId)>,
    /// The creature types of sources that dealt combat damage to a player
    /// this turn, by their controller then (prowl, CR 702.76a).
    pub(crate) prowl_damage: Vec<(PlayerId, String)>,
    /// Counters permanents had as they left, by the old object id (kept
    /// only when a definition asks; cleared each turn).
    pub(crate) left_counters: Vec<(ObjectId, kiln_cards::ir::CounterKind, u32)>,
    /// The active player has drawn in this turn's draw step (tracked only
    /// when the pool has triggers; see `draw`).
    pub(crate) drew_in_draw_step: bool,
    /// Commanders and the command zone (CR 903); empty outside Commander games.
    pub(crate) cmd: crate::commander::CommanderState,
    /// Restricted mana in pools (CR 106.6), and spells made uncounterable by
    /// the mana spent on them.
    pub(crate) restricted: Vec<crate::state::RestrictedMana>,
    pub(crate) uncounterable: Vec<ObjectId>,
    /// Choices made as permanents entered (CR 614.12): (object, name, value;
    /// a color is its index in `Color::ALL`). Recorded for the card about to
    /// enter, then carried to the permanent. A move onto the battlefield
    /// without the choice counts in `unasked_entering` (invariant 11).
    pub(crate) object_vars: Vec<(ObjectId, String, i64)>,
    pub(crate) unasked_entering: u32,
    /// Spells on the stack whose kicker was paid (CR 702.33).
    pub(crate) kicked: Vec<ObjectId>,
    /// Spells cast for their awaken cost (CR 702.113a).
    pub(crate) awakened: Vec<ObjectId>,
    /// (object, times): how often a spell's squad cost was paid, kept by the
    /// permanent it becomes (CR 702.157a).
    pub(crate) squad_paid: Vec<(ObjectId, u32)>,
    /// Spells, then the permanents they became, cast when a sorcery couldn't
    /// have been (CR 307.1), for cards that ask
    /// ([`Condition::CastWhenSorceryCouldnt`](kiln_cards::ir::Condition)).
    pub(crate) instant_cast: Vec<ObjectId>,
    /// Creature spells paid for with mana carrying a haste rider, and
    /// whether that haste lasts only until end of turn (CR 106.6).
    pub(crate) haste_spells: Vec<(ObjectId, bool)>,
    /// Spells on the stack whose buyback was paid (CR 702.27a).
    pub(crate) bought_back: Vec<ObjectId>,
    /// Unearthed permanents: exiled if they would leave (CR 702.84a).
    pub(crate) unearthed: Vec<ObjectId>,
    /// Spells cast from a hand that have rebound (CR 702.88a).
    pub(crate) rebounding: Vec<ObjectId>,
    /// What an attacker returned to hand as a cost was attacking, by the
    /// ability's source (ninjutsu, CR 702.49c).
    pub(crate) returned_attackers: Vec<(ObjectId, PlayerId, Option<ObjectId>)>,
    /// Foretold cards in exile and the turn each was foretold: castable for
    /// their foretell cost on a later turn (CR 702.143a).
    pub(crate) foretold: Vec<(ObjectId, u32)>,
    /// Plotted cards in exile and the turn each became plotted (CR 702.170d).
    pub(crate) plotted: Vec<(ObjectId, u32)>,
    /// Permanents that don't untap during their controller's next untap
    /// step (CR 502.3).
    pub(crate) skip_untap: Vec<ObjectId>,
    /// Prevention for this turn (CR 615.7): the recipient (`None`: any),
    /// the damage still to prevent (`u32::MAX`: all), and whether only
    /// combat damage. Ends in the cleanup step (CR 514.2).
    pub(crate) prevention: Vec<(Option<Target>, u32, bool)>,
    /// Each player's turn before their current one, recorded only when a
    /// definition has echo (CR 702.30a).
    pub(crate) prev_turns: Vec<(PlayerId, u32)>,
    /// Mana in each pool that came from artifacts, by type, recorded only
    /// when a definition asks (Shadow the Hedgehog).
    pub(crate) artifact_mana: Vec<(PlayerId, [u32; 6])>,
    /// Spells some of whose mana came from an artifact.
    pub(crate) artifact_spells: Vec<ObjectId>,
    /// Paired creatures (soulbond, CR 702.95).
    pub(crate) pairs: Vec<(ObjectId, ObjectId)>,
    /// Class levels above 1 (CR 716.2b).
    pub(crate) class_levels: Vec<(ObjectId, u32)>,
    /// How many times each permanent became tapped this turn, recorded only
    /// when a definition asks (`triggering_first_tapped_this_turn`).
    pub(crate) tapped_this_turn: Vec<(ObjectId, u32)>,
    /// Players who attacked with one or more creatures this turn (raid,
    /// CR 207.2c).
    pub(crate) attacked_this_turn: Vec<PlayerId>,
    /// (player, creatures they attacked with this turn), when a card asks
    /// (Minas Tirith; CR 508.1).
    /// Each creature declared as an attacker this turn, once, with its
    /// controller (an extra combat doesn't count it twice).
    pub(crate) attackers_this_turn: Vec<(PlayerId, ObjectId)>,
    /// Players who created a token this turn, when a card asks (Idol of
    /// Oblivion; CR 111.1).
    pub(crate) tokens_created_this_turn: Vec<PlayerId>,
    /// (source, creature) pairs: the source dealt the creature damage this
    /// turn (Sengir Vampire; CR 120.1). Only kept when a card asks.
    pub(crate) damaged_by: Vec<(ObjectId, ObjectId)>,
    /// Each battle's protector (CR 310.8).
    pub(crate) protectors: Vec<(ObjectId, PlayerId)>,
    /// Cards encoded on creatures: (card in exile, creature) (CR 702.99c).
    pub(crate) encoded: Vec<(ObjectId, ObjectId)>,
    /// Regeneration shields, one entry each, until used or the turn ends
    /// (CR 701.19a).
    pub(crate) regen_shields: Vec<ObjectId>,
    /// "Until your next turn, [spells] cost {N} less": (player, source,
    /// spells, amount), ended as that player's next turn begins.
    pub(crate) temp_reductions: Vec<(PlayerId, ObjectId, ir::ObjectFilter, u32)>,
    /// "[spells] you cast this turn cost {X} less" (Rowan, Scion of War):
    /// until cleanup.
    pub(crate) turn_reductions: Vec<(PlayerId, ObjectId, ir::ObjectFilter, u32)>,
    /// Life each player has lost this turn (CR 119.3).
    pub(crate) life_lost_turn: Vec<(PlayerId, u32)>,
    /// Combat phases that ended this turn, counted only when a card asks
    /// (CR 500.8; Raph & Leo).
    pub(crate) combats_ended: u8,
    /// Players with the city's blessing, for the rest of the game (CR
    /// 702.131c).
    pub(crate) city_blessed: Vec<PlayerId>,
    /// Each player's speed, for those who have one, sorted (CR 702.179b).
    pub(crate) speed: Vec<(PlayerId, u8)>,
    /// How many times the Ring has tempted each player, sorted (CR 701.54c).
    pub(crate) ring_tempted: Vec<(PlayerId, u32)>,
    /// Each player's Ring-bearer, sorted by player (CR 701.54a).
    pub(crate) ring_bearer: Vec<(PlayerId, ObjectId)>,
    /// Creatures that attack this combat if able (CR 508.1d).
    pub(crate) must_attack_combat: Vec<ObjectId>,
    /// Permanents that can't be sacrificed this turn (Slicer, Hired Muscle).
    pub(crate) cant_sacrifice: Vec<ObjectId>,
    /// Players who gained life this turn, recorded only when a card asks
    /// (CR 119.3).
    pub(crate) gained_life_turn: Vec<PlayerId>,
    /// "Until your next turn, [spells] cost {N} more" (Tax Collector):
    /// (player, source, spells relative to that player, amount), ended as
    /// that player's next turn begins.
    pub(crate) temp_increases: Vec<(PlayerId, ObjectId, ir::ObjectFilter, u32)>,
    /// Detained permanents (CR 701.35a): (the detaining player, permanent),
    /// ended as that player's next turn begins.
    pub(crate) detained: Vec<(PlayerId, ObjectId)>,
    /// Spells being cast through a "without paying" permission (CR 118.9).
    pub(crate) free_casts: Vec<ObjectId>,
    /// Power-up abilities activated, for good (CR 702.193a).
    pub(crate) activated_ever: Vec<(ObjectId, u8)>,
    /// Permanents that entered this turn, recorded only when a pool
    /// definition has a power-up ability (CR 702.193a).
    pub(crate) entered_this_turn: Vec<ObjectId>,
    /// Abilities that did their "only once each turn" action this turn.
    pub(crate) done_this_turn: Vec<(ObjectId, u8)>,
    /// `(blocker, attacker)` blocks of blockers that left the battlefield
    /// this combat, for last known information (CR 113.7a).
    pub(crate) left_blocks: Vec<(ObjectId, ObjectId)>,
    /// Cards spliced onto each spell, in order: (spell, card, its definition)
    /// (CR 702.47a).
    pub(crate) spliced: Vec<(ObjectId, ObjectId, DefId)>,
    /// Player rules until end of turn (Veil of Summer, Angel's Grace).
    pub(crate) player_rules_eot: Vec<(PlayerId, kiln_cards::ir::PlayerRuleKind)>,
    /// "You may cast/play that card": who may, and how (CR 601.3, 305.1).
    pub(crate) cast_permissions: Vec<crate::state::Permission>,
    /// The conditions of conditional permissions ("if you control a
    /// Wizard"), indexed by [`crate::state::Permission::cond`].
    pub(crate) permission_filters: Vec<ir::ObjectFilter>,
    /// Cards with flashback granted until end of turn, its cost their mana
    /// cost (Snapcaster Mage; CR 702.34a). Follows a card onto the stack.
    pub(crate) granted_flashback: Vec<ObjectId>,
    /// Extra turns to take, the most recently created last (CR 500.7).
    pub(crate) extra_turns: Vec<crate::state::ExtraTurn>,
    /// Spells whose bargain was paid (CR 702.166b).
    pub(crate) bargained: Vec<ObjectId>,
    /// Spells whose gift was promised, and to whom (CR 702.174k).
    pub(crate) gifts: Vec<(ObjectId, PlayerId)>,
    /// Mana each player doesn't lose as steps end this turn (Birgi): at most
    /// this much of each type stays in the pool (CR 500.5).
    pub(crate) kept_mana: Vec<(PlayerId, [u32; 6])>,
    /// Mana types a player doesn't lose as steps and phases end this turn
    /// (The Last Agni Kai; CR 500.5).
    pub(crate) keep_unspent: Vec<(PlayerId, crate::card::ManaType)>,
    /// Spells being cast from a graveyard with escape and the extra cost
    /// their escape grant adds (CR 702.138a; Underworld Breach).
    pub(crate) escaping: Vec<(ObjectId, Vec<ir::CostPart>)>,
    /// Permanents that escaped (CR 702.138c).
    pub(crate) escaped: Vec<ObjectId>,
    /// Spells being cast through a linked-exile permission, with the extra
    /// cost it adds (Dawnhand Dissident; CR 601.2f).
    pub(crate) linked_casting: Vec<(ObjectId, Vec<ir::CostPart>)>,
    /// Cards whose opening-hand action was taken and that stayed in hand
    /// (Chancellor of the Tangle's reveal; CR 103.6): offered once.
    pub(crate) pregame_used: Vec<ObjectId>,
    /// Spells cast with flashback: exiled when they leave the stack (CR 702.34a).
    pub(crate) flashback: Vec<ObjectId>,
    /// Spells exiled instead of being put into a graveyard ("if a spell cast
    /// this way would be put into your graveyard, exile it instead").
    pub(crate) exile_if_graveyard: Vec<ObjectId>,
    /// Objects a spell's cost moved, by name, with last known information:
    /// its effects can find them (CR 400.7j). (spell, name, object).
    pub(crate) cost_paid: Vec<(ObjectId, String, crate::effects::Lki)>,
    /// Exiled cards with suspend, given or printed (CR 702.62b).
    pub(crate) suspended: Vec<ObjectId>,
    /// Creature spells cast with suspend: their permanents have haste (CR 702.62a).
    pub(crate) suspend_haste: Vec<ObjectId>,
    /// Spells being cast from the top of a library with Bolas's Citadel.
    pub(crate) library_casts: Vec<ObjectId>,
    /// Spells cast from exile (Hoarding Broodlord gives them convoke).
    pub(crate) exile_casts: Vec<ObjectId>,
    /// Additional combat phases still to come this turn (CR 500.8; Najeela).
    pub(crate) extra_combats: u8,
    /// Additional combat phases, each followed by an additional main phase,
    /// to come after the current main phase (CR 500.8; Relentless Assault).
    pub(crate) extra_main_combats: u8,
    /// An additional combat phase was put right after the precombat main
    /// phase: the turn's regular combat still follows the additional main
    /// phase (CR 500.8, 505.1a).
    pub(crate) regular_combat_pending: bool,
    /// The monarch's designation object in the command zone (CR 725); the
    /// monarch is its controller.
    pub(crate) monarch: Option<ObjectId>,
    /// Goaded creatures and who goaded them (CR 701.15), until that player's
    /// next turn.
    pub(crate) goaded: Vec<(ObjectId, PlayerId)>,
    /// Creatures that attack a player this turn if able (CR 508.1d; encore).
    pub(crate) must_attack: Vec<(ObjectId, PlayerId)>,
    /// Creatures that attack this turn if able (CR 508.1d).
    pub(crate) must_attack_any: Vec<ObjectId>,
    /// Permanents exiled instead if they would die this turn (CR 614.1a).
    pub(crate) exile_if_dies: Vec<ObjectId>,
    /// What Auras entering without being cast will enchant (CR 303.4f).
    pub(crate) entering_hosts: Vec<(ObjectId, Target)>,
    /// Pending "you control [player] during their next turn" effects:
    /// (controlled player, controller) (CR 723.1).
    pub(crate) player_control: Vec<(PlayerId, PlayerId)>,
    /// Players who take an extra turn after their next (controlled) turn.
    pub(crate) extra_after_control: Vec<PlayerId>,
    /// The player being controlled this turn, and by whom (CR 723.1).
    pub(crate) controlled: Option<(PlayerId, PlayerId)>,
    /// Cards drawn this turn, by player (Faerie Mastermind's "second card",
    /// Sylvan Library's "drawn this turn").
    pub(crate) drawn_this_turn: Vec<(PlayerId, ObjectId)>,
    /// Spells being cast from a graveyard, and whether by a permission (the
    /// mana cost is then allowed, not only escape).
    pub(crate) graveyard_casts: Vec<(ObjectId, bool)>,
}

/// The self "enters with counters" replacements (CR 614.1c) that apply to
/// an object entering: each with its definition and ability index.
pub(crate) type EnteringCounters = Vec<(DefId, usize, ir::CounterKind, ir::Quantity)>;

impl Game {
    /// Sets up a game (CR 103) and runs it to the first decision.
    pub fn new(pool: Arc<CardPool>, setup: &GameSetup) -> Result<Game, SetupError> {
        Self::new_configured(pool, setup, false)
    }

    /// Opt-in host event-time capture starting before setup events. The host
    /// must drain bounded batches and select one audience before transmission.
    pub fn new_with_temporal_capture(
        pool: Arc<CardPool>,
        setup: &GameSetup,
    ) -> Result<Game, SetupError> {
        Self::new_configured(pool, setup, true)
    }

    fn new_configured(
        pool: Arc<CardPool>,
        setup: &GameSetup,
        temporal: bool,
    ) -> Result<Game, SetupError> {
        let n = setup.decks.len();
        if n < 2 {
            return Err(SetupError::TooFewPlayers(n));
        }
        if n > 8 {
            return Err(SetupError::TooManyPlayers(n));
        }
        for (seat, deck) in setup.decks.iter().chain(&setup.commanders).enumerate() {
            if let Some(def) = deck.iter().find(|d| d.0 as usize >= pool.len()) {
                return Err(SetupError::UnknownDef {
                    seat: seat % n,
                    def: *def,
                });
            }
        }
        for (seat, c) in setup.commanders.iter().enumerate() {
            if c.len() > 2 {
                return Err(SetupError::TooManyCommanders {
                    seat,
                    count: c.len(),
                });
            }
        }
        let mut rng = GameRng::new(setup.seed);
        let starting_player = match setup.first_player {
            Some(p) if (p.0 as usize) < n => p,
            Some(p) => return Err(SetupError::BadFirstPlayer(p)),
            // CR 103.1: a random method chooses who plays first.
            None => PlayerId(u8::try_from(rng.index(n)).unwrap_or(0)),
        };
        let mut game = Game {
            pool,
            rules: setup.rules.clone(),
            players: Vec::with_capacity(n),
            objects: Arena::default(),
            battlefield: Vec::new(),
            stack: Vec::new(),
            exile: Vec::new(),
            turn: TurnState {
                number: 0,
                active: starting_player,
                step: Step::Untap,
                priority: None,
                passes: 0,
                extra_cleanup: false,
            },
            starting_player,
            combat: None,
            rng,
            tasks: Vec::new(),
            pending: None,
            next_decision: 0,
            result: None,
            events: Arc::new(Vec::new()),
            event_base: 0,
            event_archive: None,
            event_count: 0,
            temporal: if temporal {
                crate::temporal::TemporalCapture::new(0)
            } else {
                crate::temporal::TemporalCapture::default()
            },
            effects: Vec::new(),
            timestamp: 0,
            layer_epoch: 0,
            layer_cache: crate::layers::LayerCache::default(),
            activated_this_turn: Vec::new(),
            triggered_this_turn: Vec::new(),
            resolved_this_turn: Vec::new(),
            life_batch: Vec::new(),
            mana_spent: Vec::new(),
            mana_spent_types: Vec::new(),
            cast_permanents: Vec::new(),
            evoked: Vec::new(),
            entered_x: Vec::new(),
            exiled_until: Vec::new(),
            cost_choice: Vec::new(),
            energy: Vec::new(),
            flash_restricted: Vec::new(),
            no_activations_eot: Vec::new(),
            next_uncounterable: Vec::new(),
            spell_boons: Vec::new(),
            boon_counters: Vec::new(),
            unblockable_by: Vec::new(),
            cant_block_pairs: Vec::new(),
            must_block_pairs: Vec::new(),
            must_block_combat: Vec::new(),
            divisions: Vec::new(),
            counters: Vec::new(),
            pending_triggers: Vec::new(),
            leaving_batch: Vec::new(),
            move_batch: 0,
            leave_grants: Vec::new(),
            batch_fired: Vec::new(),
            loops: crate::loops::LoopTracker::default(),
            tokens_off_field: Vec::new(),
            any_color_spells: Vec::new(),
            phased_out: Vec::new(),
            player_rules: Vec::new(),
            attachments: Vec::new(),
            linked: Vec::new(),
            convoked: Vec::new(),
            copies: Vec::new(),
            face_down: Vec::new(),
            morphed: Vec::new(),
            held_tapped: Vec::new(),
            unpreventable: false,
            damage_batch: None,
            ability_mana: Vec::new(),
            prepared: Vec::new(),
            known_in_library: Vec::new(),
            delayed: Vec::new(),
            cast_this_turn: Vec::new(),
            sacrificed_this_turn: Vec::new(),
            died_this_turn: Vec::new(),
            cast_last_turn: Vec::new(),
            last_active: None,
            day_night: None,
            designations: Vec::new(),
            combat_damaged: 0,
            damaged: 0,
            combat_damage_by: Vec::new(),
            prowl_damage: Vec::new(),
            left_counters: Vec::new(),
            drew_in_draw_step: false,
            cmd: crate::commander::CommanderState::default(),
            restricted: Vec::new(),
            uncounterable: Vec::new(),
            object_vars: Vec::new(),
            unasked_entering: 0,
            kicked: Vec::new(),
            awakened: Vec::new(),
            squad_paid: Vec::new(),
            instant_cast: Vec::new(),
            haste_spells: Vec::new(),
            bought_back: Vec::new(),
            unearthed: Vec::new(),
            rebounding: Vec::new(),
            foretold: Vec::new(),
            plotted: Vec::new(),
            returned_attackers: Vec::new(),
            skip_untap: Vec::new(),
            prevention: Vec::new(),
            prev_turns: Vec::new(),
            artifact_mana: Vec::new(),
            artifact_spells: Vec::new(),
            player_rules_forever: Vec::new(),
            pairs: Vec::new(),
            class_levels: Vec::new(),
            tapped_this_turn: Vec::new(),
            attacked_this_turn: Vec::new(),
            attackers_this_turn: Vec::new(),
            tokens_created_this_turn: Vec::new(),
            damaged_by: Vec::new(),
            protectors: Vec::new(),
            encoded: Vec::new(),
            regen_shields: Vec::new(),
            temp_reductions: Vec::new(),
            turn_reductions: Vec::new(),
            life_lost_turn: Vec::new(),
            combats_ended: 0,
            city_blessed: Vec::new(),
            speed: Vec::new(),
            must_attack_combat: Vec::new(),
            ring_tempted: Vec::new(),
            ring_bearer: Vec::new(),
            cant_sacrifice: Vec::new(),
            gained_life_turn: Vec::new(),
            temp_increases: Vec::new(),
            detained: Vec::new(),
            free_casts: Vec::new(),
            activated_ever: Vec::new(),
            entered_this_turn: Vec::new(),
            done_this_turn: Vec::new(),
            left_blocks: Vec::new(),
            spliced: Vec::new(),
            player_rules_eot: Vec::new(),
            cast_permissions: Vec::new(),
            permission_filters: Vec::new(),
            granted_flashback: Vec::new(),
            extra_turns: Vec::new(),
            bargained: Vec::new(),
            gifts: Vec::new(),
            kept_mana: Vec::new(),
            keep_unspent: Vec::new(),
            escaping: Vec::new(),
            escaped: Vec::new(),
            linked_casting: Vec::new(),
            pregame_used: Vec::new(),
            flashback: Vec::new(),
            cost_paid: Vec::new(),
            suspended: Vec::new(),
            suspend_haste: Vec::new(),
            graveyard_casts: Vec::new(),
            drawn_this_turn: Vec::new(),
            library_casts: Vec::new(),
            exile_if_graveyard: Vec::new(),
            exile_casts: Vec::new(),
            extra_combats: 0,
            extra_main_combats: 0,
            regular_combat_pending: false,
            monarch: None,
            goaded: Vec::new(),
            must_attack: Vec::new(),
            must_attack_any: Vec::new(),
            exile_if_dies: Vec::new(),
            entering_hosts: Vec::new(),
            player_control: Vec::new(),
            extra_after_control: Vec::new(),
            controlled: None,
        };
        // CR 903.6: each commander starts the game in the command zone.
        for (seat, defs) in setup.commanders.iter().enumerate() {
            let owner = PlayerId(u8::try_from(seat).unwrap_or(0));
            for &def in defs {
                let id = game.objects.alloc(GameObject {
                    def,
                    owner,
                    controller: owner,
                    zone: ZoneId::Command,
                    tapped: false,
                    damage: 0,
                    deathtouch_damage: false,
                    control_since: 0,
                    timestamp: 0,
                });
                game.cmd.zone.push(id);
                game.cmd.commanders.push(crate::commander::Commander {
                    owner,
                    def,
                    object: Some(id),
                    casts: 0,
                    damage: vec![0; n],
                });
            }
        }
        for (seat, deck) in setup.decks.iter().enumerate() {
            let id = PlayerId(u8::try_from(seat).unwrap_or(0));
            // CR 103.3: decks are shuffled to become libraries. Objects are
            // allocated in library order so ids don't reveal decklist order.
            let mut cards = deck.clone();
            game.rng.shuffle(&mut cards);
            let mut library = Vec::with_capacity(cards.len());
            for def in cards {
                library.push(game.objects.alloc(GameObject {
                    def,
                    owner: id,
                    controller: id,
                    zone: ZoneId::Library(id),
                    tapped: false,
                    damage: 0,
                    deathtouch_damage: false,
                    control_since: 0,
                    timestamp: 0,
                }));
            }
            game.players.push(Player {
                id,
                life: setup.rules.starting_life,
                poison: 0,
                pool: crate::state::ManaPool::default(),
                library,
                hand: Vec::new(),
                graveyard: Vec::new(),
                lands_played: 0,
                status: PlayerStatus::Playing,
                drew_from_empty: false,
                mulligans: 0,
                kept: false,
                last_turn: 0,
                turns_taken: 0,
            });
        }
        game.log(Event::GameStarted { starting_player });
        game.tasks.push(Task::BeginTurn);
        if game.pool.iter().any(|(_, d)| d.opening_hand().is_some()) {
            let order = game.turn_order_from(starting_player).into_iter().collect();
            game.tasks.push(Task::Pregame { order, next: 0 });
        }
        game.tasks.push(Task::MulliganRound);
        game.tasks.push(Task::DrawOpeningHands);
        game.run();
        Ok(game)
    }

    // ---- public API -------------------------------------------------------

    /// The decision waiting for an answer; `None` once the game is over.
    pub fn pending(&self) -> Option<&PendingDecision> {
        self.pending.as_ref()
    }

    pub fn result(&self) -> Option<&GameResult> {
        self.result.as_ref()
    }

    pub fn is_over(&self) -> bool {
        self.result.is_some()
    }

    pub fn card_pool(&self) -> &CardPool {
        &self.pool
    }

    pub fn rules(&self) -> &GameRules {
        &self.rules
    }

    pub fn events(&self) -> &[Event] {
        assert_eq!(
            self.event_base, 0,
            "archived Game: use visit_event_history or retained_events with absolute cursors"
        );
        &self.events
    }

    pub fn turn(&self) -> &TurnState {
        &self.turn
    }

    pub fn player_count(&self) -> usize {
        self.players.len()
    }

    pub fn starting_player(&self) -> PlayerId {
        self.starting_player
    }

    // Omniscient read access for tests, scenarios and judges. Policies never
    // get a `Game`; they get a `PlayerView` (Design Principle 5).

    /// A player's full state.
    pub fn player_state(&self, p: PlayerId) -> &Player {
        self.player(p)
    }

    /// A live object.
    pub fn object(&self, id: ObjectId) -> Option<&GameObject> {
        self.obj(id)
    }

    /// The definition of a live object.
    pub fn object_def(&self, id: ObjectId) -> Option<&CardDef> {
        self.obj_def(id)
    }

    /// An object's name now: on the battlefield a copy has the copied name
    /// (CR 707.2, 613); elsewhere its printed name.
    pub fn object_name(&self, id: ObjectId) -> Option<&str> {
        let def = self.chars(id)?.name_def();
        Some(self.def(def).name.as_str())
    }

    /// Objects in a zone, in zone order (libraries and graveyards: bottom first).
    /// How many permanents are on the battlefield.
    pub fn permanent_count(&self) -> usize {
        self.battlefield.len()
    }

    pub fn objects_in(&self, zone: ZoneId) -> Vec<ObjectId> {
        match zone {
            ZoneId::Library(p) => self.player(p).library.clone(),
            ZoneId::Hand(p) => self.player(p).hand.clone(),
            ZoneId::Graveyard(p) => self.player(p).graveyard.clone(),
            ZoneId::Battlefield => self.battlefield.clone(),
            ZoneId::Exile => self.exile.clone(),
            ZoneId::Stack => self
                .stack
                .iter()
                .filter(|s| s.is_spell())
                .map(|s| s.object)
                .collect(),
            ZoneId::Command => self.cmd.zone.clone(),
        }
    }

    /// The stack, bottom first.
    pub fn stack_items(&self) -> &[StackItem] {
        &self.stack
    }

    /// Answers the pending decision. The choice is re-validated; anything not
    /// offered is rejected without changing the game.
    pub fn apply(&mut self, choice: Choice) -> Result<(), ChoiceError> {
        let Some(pending) = &self.pending else {
            return Err(ChoiceError::NoDecision);
        };
        if pending.id != choice.decision {
            return Err(ChoiceError::WrongDecision {
                expected: pending.id,
                got: choice.decision,
            });
        }
        let count = pending.option_count();
        if choice.option as usize >= count {
            return Err(ChoiceError::OutOfRange {
                decision: pending.id,
                option: choice.option,
                count,
            });
        }
        let decision = self.pending.take().unwrap_or_else(|| unreachable!());
        self.temporal_selection(&decision, choice.option as usize);
        // A loop of only passes is mandatory (CR 732.4); count everything else.
        // A decision with one option isn't a choice either.
        let pass = matches!(decision.kind, DecisionKind::Priority { .. }) && choice.option == 0;
        if !pass
            && count > 1
            && let Some(c) = self.loops.choices.get_mut(decision.player.0 as usize)
        {
            *c += 1;
        }
        let task = self
            .tasks
            .pop()
            .unwrap_or_else(|| unreachable!("a pending decision always has its task on top"));
        self.answer(task, decision, choice.option as usize);
        self.run();
        Ok(())
    }

    /// Answers the pending decision by option index.
    pub fn apply_option(&mut self, option: u32) -> Result<(), ChoiceError> {
        let Some(pending) = &self.pending else {
            return Err(ChoiceError::NoDecision);
        };
        let decision = pending.id;
        self.apply(Choice { decision, option })
    }

    /// A digest of what effects change, for telling whether resolving
    /// something did anything (the policies' dry runs, `kiln_policy::sense`):
    /// players' life, poison, mana, status and zone contents (library order
    /// only with `library_order`), every object outside
    /// the stack (zone, controller, tapped, damage), counters, continuous
    /// effects, player rules, delayed triggers, attachments, combat and the
    /// result, additional combat phases and the rest of the stack (countering
    /// an ability changes only the stack). Objects in `except`'s arena slot
    /// are left out (the resolving card keeps its slot as it moves, CR
    /// 400.7), as are the procedure, priority and timestamps.
    pub fn effect_digest(&self, except: ObjectId, library_order: bool) -> u64 {
        let keep = |id: &ObjectId| id.index != except.index;
        self.digest_keeping(&keep, &keep, library_order)
    }

    /// [`Self::effect_digest`] for an ability of `source` on the stack: only
    /// the ability's own stack entry is left out, so what it does to its
    /// source counts (Basalt Monolith untapping itself, Walking Ballista
    /// putting a counter on itself).
    pub fn ability_effect_digest(&self, source: ObjectId, library_order: bool) -> u64 {
        let all = |_: &ObjectId| true;
        let others = |id: &ObjectId| id.index != source.index;
        self.digest_keeping(&all, &others, library_order)
    }

    /// The effect digest over the objects `keep` keeps, and the stack
    /// entries whose object `keep_stack` keeps.
    fn digest_keeping(
        &self,
        keep: &dyn Fn(&ObjectId) -> bool,
        keep_stack: &dyn Fn(&ObjectId) -> bool,
        library_order: bool,
    ) -> u64 {
        let mut h = StableHasher::default();
        for p in &self.players {
            (p.life, p.poison, p.pool, p.status).hash(&mut h);
            for (i, zone) in [&p.library, &p.hand, &p.graveyard].into_iter().enumerate() {
                let mut ids: Vec<ObjectId> = zone.iter().copied().filter(keep).collect();
                if i > 0 || !library_order {
                    ids.sort_unstable();
                }
                ids.hash(&mut h);
            }
        }
        self.extra_combats.hash(&mut h);
        if self.extra_main_combats > 0 || self.regular_combat_pending {
            (self.extra_main_combats, self.regular_combat_pending).hash(&mut h);
        }
        for item in self.stack.iter().filter(|i| keep_stack(&i.object)) {
            (item.object, item.ability, item.controller).hash(&mut h);
        }
        for id in self.battlefield.iter().filter(|id| keep(id)) {
            if let Some(o) = self.objects.get(*id) {
                (id, o.def, o.controller, o.tapped, o.damage).hash(&mut h);
            }
        }
        let exiled: Vec<&ObjectId> = self.exile.iter().filter(|id| keep(id)).collect();
        exiled.hash(&mut h);
        let counters: Vec<_> = self.counters.iter().filter(|(o, _, _)| keep(o)).collect();
        counters.hash(&mut h);
        self.effects.len().hash(&mut h);
        self.player_rules.hash(&mut h);
        self.player_rules_eot.hash(&mut h);
        self.delayed.len().hash(&mut h);
        self.attachments.hash(&mut h);
        self.phased_out.hash(&mut h);
        self.combat.hash(&mut h);
        self.result.hash(&mut h);
        h.finish()
    }

    /// Turns the event log on or off (determinized copies start with it off).
    pub fn set_event_log(&mut self, on: bool) {
        self.rules.log_events = on;
    }

    /// Deterministic hash of the game-relevant state (CR-relevant fields, RNG
    /// position, procedure stack, pending decision). Used for replays and the
    /// determinism invariant.
    pub fn state_hash(&self) -> u64 {
        let mut h = StableHasher::default();
        self.rules.hash(&mut h);
        self.players.hash(&mut h);
        self.objects.hash(&mut h);
        self.battlefield.hash(&mut h);
        self.stack.hash(&mut h);
        self.exile.hash(&mut h);
        self.turn.hash(&mut h);
        self.starting_player.hash(&mut h);
        self.combat.hash(&mut h);
        self.rng.draws().hash(&mut h);
        self.tasks.hash(&mut h);
        self.pending.hash(&mut h);
        self.result.hash(&mut h);
        // State added after M2 is hashed only when present, so states that
        // don't use it keep their M2 hashes (golden replays stay comparable).
        if !self.effects.is_empty() {
            self.effects.hash(&mut h);
        }
        self.timestamp.hash(&mut h);
        if !self.activated_this_turn.is_empty() {
            self.activated_this_turn.hash(&mut h);
        }
        if !self.life_batch.is_empty() {
            self.life_batch.hash(&mut h);
        }
        if !self.triggered_this_turn.is_empty() {
            self.triggered_this_turn.hash(&mut h);
        }
        if !self.resolved_this_turn.is_empty() {
            self.resolved_this_turn.hash(&mut h);
        }
        if !self.cast_permanents.is_empty() {
            self.cast_permanents.hash(&mut h);
        }
        if !self.evoked.is_empty() {
            self.evoked.hash(&mut h);
        }
        if !self.entered_x.is_empty() {
            self.entered_x.hash(&mut h);
        }
        if !self.exiled_until.is_empty() {
            self.exiled_until.hash(&mut h);
        }
        if !self.cost_choice.is_empty() {
            self.cost_choice.hash(&mut h);
        }
        if !self.energy.is_empty() {
            self.energy.hash(&mut h);
        }
        if !self.flash_restricted.is_empty() {
            self.flash_restricted.hash(&mut h);
        }
        if !self.no_activations_eot.is_empty() {
            self.no_activations_eot.hash(&mut h);
        }
        if !self.unblockable_by.is_empty() {
            self.unblockable_by.hash(&mut h);
        }
        if !self.cant_block_pairs.is_empty() {
            self.cant_block_pairs.hash(&mut h);
        }
        if !self.must_block_combat.is_empty() {
            self.must_block_combat.hash(&mut h);
        }
        if !self.must_block_pairs.is_empty() {
            self.must_block_pairs.hash(&mut h);
        }
        if !self.spell_boons.is_empty() || !self.boon_counters.is_empty() {
            self.spell_boons.hash(&mut h);
            self.boon_counters.hash(&mut h);
        }
        if !self.next_uncounterable.is_empty() {
            self.next_uncounterable.hash(&mut h);
        }
        if !self.divisions.is_empty() {
            self.divisions.hash(&mut h);
        }
        if !self.mana_spent_types.is_empty() {
            self.mana_spent_types.hash(&mut h);
        }
        if !self.mana_spent.is_empty() {
            self.mana_spent.hash(&mut h);
        }
        if !self.counters.is_empty() {
            self.counters.hash(&mut h);
        }
        if !self.pending_triggers.is_empty() {
            self.pending_triggers.hash(&mut h);
        }
        if self.drew_in_draw_step {
            self.drew_in_draw_step.hash(&mut h);
        }
        if !self.delayed.is_empty() {
            self.delayed.hash(&mut h);
        }
        if !self.face_down.is_empty() {
            self.face_down.hash(&mut h);
        }
        if !self.morphed.is_empty() {
            self.morphed.hash(&mut h);
        }
        if !self.held_tapped.is_empty() {
            self.held_tapped.hash(&mut h);
        }
        if !self.prepared.is_empty() {
            self.prepared.hash(&mut h);
        }
        if self.unpreventable {
            self.unpreventable.hash(&mut h);
        }
        if !self.ability_mana.is_empty() {
            self.ability_mana.hash(&mut h);
        }

        if !self.known_in_library.is_empty() {
            self.known_in_library.hash(&mut h);
        }
        if !self.linked.is_empty() {
            self.linked.hash(&mut h);
        }
        if !self.convoked.is_empty() {
            self.convoked.hash(&mut h);
        }
        if !self.copies.is_empty() {
            self.copies.hash(&mut h);
        }
        if !self.any_color_spells.is_empty() {
            self.any_color_spells.hash(&mut h);
        }
        if !self.attachments.is_empty() {
            self.attachments.hash(&mut h);
        }
        if !self.phased_out.is_empty() {
            self.phased_out.hash(&mut h);
        }
        if !self.player_rules.is_empty() {
            self.player_rules.hash(&mut h);
        }
        if !self.cast_last_turn.is_empty() {
            self.cast_last_turn.hash(&mut h);
        }
        if let Some(d) = self.day_night {
            d.hash(&mut h);
            self.last_active.hash(&mut h);
        }
        if !self.designations.is_empty() {
            self.designations.hash(&mut h);
        }
        if !self.cast_this_turn.is_empty() {
            self.cast_this_turn.hash(&mut h);
        }
        if !self.sacrificed_this_turn.is_empty() {
            self.sacrificed_this_turn.hash(&mut h);
        }
        if !self.died_this_turn.is_empty() {
            self.died_this_turn.hash(&mut h);
        }
        if !self.prowl_damage.is_empty() {
            self.prowl_damage.hash(&mut h);
        }
        if !self.combat_damage_by.is_empty() {
            self.combat_damage_by.hash(&mut h);
        }
        if !self.left_counters.is_empty() {
            self.left_counters.hash(&mut h);
        }
        if self.combat_damaged != 0 {
            self.combat_damaged.hash(&mut h);
        }
        if self.damaged != 0 {
            self.damaged.hash(&mut h);
        }
        if !self.cmd.is_empty() {
            self.cmd.hash(&mut h);
        }
        if !self.restricted.is_empty() {
            self.restricted.hash(&mut h);
        }
        if !self.uncounterable.is_empty() {
            self.uncounterable.hash(&mut h);
        }
        if !self.object_vars.is_empty() {
            self.object_vars.hash(&mut h);
        }
        if !self.spliced.is_empty() {
            self.spliced.hash(&mut h);
        }
        if !self.artifact_mana.is_empty() {
            self.artifact_mana.hash(&mut h);
        }
        if !self.artifact_spells.is_empty() {
            self.artifact_spells.hash(&mut h);
        }
        if !self.player_rules_forever.is_empty() {
            self.player_rules_forever.hash(&mut h);
        }
        if !self.pairs.is_empty() {
            self.pairs.hash(&mut h);
        }
        if !self.class_levels.is_empty() {
            self.class_levels.hash(&mut h);
        }
        if !self.tapped_this_turn.is_empty() {
            self.tapped_this_turn.hash(&mut h);
        }
        if !self.damaged_by.is_empty() {
            self.damaged_by.hash(&mut h);
        }
        if !self.attacked_this_turn.is_empty() {
            self.attacked_this_turn.hash(&mut h);
        }
        if !self.attackers_this_turn.is_empty() {
            self.attackers_this_turn.hash(&mut h);
        }
        if !self.tokens_created_this_turn.is_empty() {
            self.tokens_created_this_turn.hash(&mut h);
        }
        if !self.protectors.is_empty() {
            self.protectors.hash(&mut h);
        }
        if !self.encoded.is_empty() {
            self.encoded.hash(&mut h);
        }
        if !self.regen_shields.is_empty() {
            self.regen_shields.hash(&mut h);
        }
        if !self.turn_reductions.is_empty() || !self.life_lost_turn.is_empty() {
            self.turn_reductions.hash(&mut h);
            self.life_lost_turn.hash(&mut h);
        }
        if self.combats_ended > 0 {
            self.combats_ended.hash(&mut h);
        }
        if !self.cant_sacrifice.is_empty() {
            self.cant_sacrifice.hash(&mut h);
        }
        if !self.ring_tempted.is_empty() {
            self.ring_tempted.hash(&mut h);
            self.ring_bearer.hash(&mut h);
        }
        if !self.speed.is_empty() || !self.must_attack_combat.is_empty() {
            self.speed.hash(&mut h);
            self.must_attack_combat.hash(&mut h);
        }
        if !self.city_blessed.is_empty() || !self.gained_life_turn.is_empty() {
            self.city_blessed.hash(&mut h);
            self.gained_life_turn.hash(&mut h);
        }
        if !self.temp_reductions.is_empty() {
            self.temp_reductions.hash(&mut h);
        }
        if !self.temp_increases.is_empty() {
            self.temp_increases.hash(&mut h);
        }
        if !self.detained.is_empty() {
            self.detained.hash(&mut h);
        }
        if !self.free_casts.is_empty() {
            self.free_casts.hash(&mut h);
        }
        if !self.activated_ever.is_empty() {
            self.activated_ever.hash(&mut h);
        }
        if !self.entered_this_turn.is_empty() {
            self.entered_this_turn.hash(&mut h);
        }
        if !self.done_this_turn.is_empty() {
            self.done_this_turn.hash(&mut h);
        }
        if !self.left_blocks.is_empty() {
            self.left_blocks.hash(&mut h);
        }
        if !self.instant_cast.is_empty() {
            self.instant_cast.hash(&mut h);
        }
        if !self.haste_spells.is_empty() {
            self.haste_spells.hash(&mut h);
        }
        if !self.squad_paid.is_empty() {
            self.squad_paid.hash(&mut h);
        }
        if !self.awakened.is_empty() {
            self.awakened.hash(&mut h);
        }
        if !self.kicked.is_empty() {
            self.kicked.hash(&mut h);
        }
        if !self.bought_back.is_empty() {
            self.bought_back.hash(&mut h);
        }
        if !self.unearthed.is_empty() {
            self.unearthed.hash(&mut h);
        }
        if !self.rebounding.is_empty() {
            self.rebounding.hash(&mut h);
        }
        if !self.foretold.is_empty() {
            self.foretold.hash(&mut h);
        }
        if !self.plotted.is_empty() {
            self.plotted.hash(&mut h);
        }
        if !self.returned_attackers.is_empty() {
            self.returned_attackers.hash(&mut h);
        }
        if !self.skip_untap.is_empty() {
            self.skip_untap.hash(&mut h);
        }
        if !self.prevention.is_empty() {
            self.prevention.hash(&mut h);
        }
        if !self.prev_turns.is_empty() {
            self.prev_turns.hash(&mut h);
        }
        if !self.player_rules_eot.is_empty() {
            self.player_rules_eot.hash(&mut h);
        }
        if !self.permission_filters.is_empty() {
            self.permission_filters.hash(&mut h);
        }
        if !self.cast_permissions.is_empty() {
            self.cast_permissions.hash(&mut h);
        }
        if !self.granted_flashback.is_empty() {
            self.granted_flashback.hash(&mut h);
        }
        if !self.extra_turns.is_empty() {
            self.extra_turns.hash(&mut h);
        }
        if !self.bargained.is_empty() {
            self.bargained.hash(&mut h);
        }
        if !self.gifts.is_empty() {
            self.gifts.hash(&mut h);
        }
        if !self.keep_unspent.is_empty() {
            self.keep_unspent.hash(&mut h);
        }
        if !self.kept_mana.is_empty() {
            self.kept_mana.hash(&mut h);
        }
        if !self.escaped.is_empty() {
            self.escaped.hash(&mut h);
        }
        if !self.escaping.is_empty() {
            self.escaping.hash(&mut h);
        }
        if !self.pregame_used.is_empty() {
            self.pregame_used.hash(&mut h);
        }
        if !self.linked_casting.is_empty() {
            self.linked_casting.hash(&mut h);
        }
        if !self.flashback.is_empty() {
            self.flashback.hash(&mut h);
        }
        if !self.cost_paid.is_empty() {
            self.cost_paid.hash(&mut h);
        }
        if !self.suspended.is_empty() {
            self.suspended.hash(&mut h);
        }
        if !self.suspend_haste.is_empty() {
            self.suspend_haste.hash(&mut h);
        }
        if !self.graveyard_casts.is_empty() {
            self.graveyard_casts.hash(&mut h);
        }
        if !self.drawn_this_turn.is_empty() {
            self.drawn_this_turn.hash(&mut h);
        }
        if !self.library_casts.is_empty() {
            self.library_casts.hash(&mut h);
        }
        if !self.exile_casts.is_empty() {
            self.exile_casts.hash(&mut h);
        }
        if !self.exile_if_graveyard.is_empty() {
            self.exile_if_graveyard.hash(&mut h);
        }
        if self.extra_combats > 0 {
            self.extra_combats.hash(&mut h);
        }
        if self.extra_main_combats > 0 || self.regular_combat_pending {
            (self.extra_main_combats, self.regular_combat_pending).hash(&mut h);
        }
        if let Some(m) = self.monarch {
            m.hash(&mut h);
        }
        if !self.goaded.is_empty() {
            self.goaded.hash(&mut h);
        }
        if !self.must_attack.is_empty() {
            self.must_attack.hash(&mut h);
        }
        if !self.must_attack_any.is_empty() {
            self.must_attack_any.hash(&mut h);
        }
        if !self.exile_if_dies.is_empty() {
            self.exile_if_dies.hash(&mut h);
        }
        if !self.entering_hosts.is_empty() {
            self.entering_hosts.hash(&mut h);
        }
        if !self.extra_after_control.is_empty() {
            self.extra_after_control.hash(&mut h);
        }
        if !self.player_control.is_empty() {
            self.player_control.hash(&mut h);
        }
        if self.controlled.is_some() {
            self.controlled.hash(&mut h);
        }
        h.finish()
    }

    // ---- read helpers ------------------------------------------------------

    pub(crate) fn def(&self, def: DefId) -> &CardDef {
        self.pool.get(def)
    }

    pub(crate) fn obj(&self, id: ObjectId) -> Option<&GameObject> {
        self.objects.get(id)
    }

    pub(crate) fn obj_def(&self, id: ObjectId) -> Option<&CardDef> {
        self.objects.get(id).map(|o| self.pool.get(o.def))
    }

    pub(crate) fn player(&self, p: PlayerId) -> &Player {
        &self.players[p.0 as usize]
    }

    pub(crate) fn player_mut(&mut self, p: PlayerId) -> &mut Player {
        &mut self.players[p.0 as usize]
    }

    pub(crate) fn in_game(&self, p: PlayerId) -> bool {
        self.player(p).in_game()
    }

    pub(crate) fn players_in_game(&self) -> usize {
        self.players.iter().filter(|p| p.in_game()).count()
    }

    /// Seats in turn order starting with `from` (inclusive), in-game players only.
    pub(crate) fn turn_order_from(&self, from: PlayerId) -> SmallVec<[PlayerId; 8]> {
        let n = self.players.len();
        (0..n)
            .map(|i| PlayerId(u8::try_from((from.0 as usize + i) % n).unwrap_or(0)))
            .filter(|p| self.in_game(*p))
            .collect()
    }

    /// The next in-game player after `p` in turn order.
    pub(crate) fn next_in_game(&self, p: PlayerId) -> PlayerId {
        let n = self.players.len();
        (1..=n)
            .map(|i| PlayerId(u8::try_from((p.0 as usize + i) % n).unwrap_or(0)))
            .find(|q| self.in_game(*q))
            .unwrap_or(p)
    }

    /// CR 302.6: under its controller's control continuously since their most recent turn began.
    pub(crate) fn is_summoning_sick(&self, id: ObjectId) -> bool {
        let Some(o) = self.obj(id) else { return true };
        o.control_since >= self.player(o.controller).last_turn
    }

    /// CR 302.6: whether a creature can't use its {T} or {Q} abilities yet: it
    /// hasn't been under its controller's control since their turn began, it
    /// lacks haste, and nothing lets it activate as though it had haste
    /// (Thousand-Year Elixir).
    pub(crate) fn tap_sick(&self, id: ObjectId) -> bool {
        if !self.is_creature(id) || !self.is_summoning_sick(id) {
            return false;
        }
        if self.keywords(id).has(crate::card::Keywords::HASTE) {
            return false;
        }
        let Some(controller) = self.obj(id).map(|o| o.controller) else {
            return true;
        };
        !(self.pool.has_rule_statics()
            && self.active_rule_statics().iter().any(|(_, c, e)| {
                *c == controller
                    && matches!(
                        e,
                        ir::StaticEffect::Rule(ir::RuleMod::AbilitiesAsThoughHaste)
                    )
            }))
    }

    // ---- mutation primitives ----------------------------------------------

    pub(crate) fn log(&mut self, e: Event) {
        self.log_with_visibility(e, None);
    }

    fn log_with_visibility(&mut self, e: Event, old_visibility: Option<u16>) {
        self.capture_temporal(&e, old_visibility);
        self.event_count += 1;
        // CR 700.4: a creature died (morbid counts these this turn).
        if self.pool.tracks_deaths()
            && let Event::ZoneChange {
                from: ZoneId::Battlefield,
                to: ZoneId::Graveyard(_),
                def,
                controller,
                noncreature: false,
                ..
            } = &e
        {
            self.died_this_turn.push((*controller, *def));
        }
        // CR 603.2: events trigger abilities whether or not they're logged.
        if self.pool.has_triggers() {
            self.match_triggers(&e);
        }
        if self.rules.log_events {
            Arc::make_mut(&mut self.events).push(e);
        }
    }

    /// Who makes `p`'s decisions: the player controlling them (CR 723.5),
    /// or `p` (who still acts with their own resources, 723.5a).
    pub fn decider_for(&self, p: PlayerId) -> PlayerId {
        match self.controlled {
            Some((t, c)) if t == p && c != p && self.in_game(c) => c,
            _ => p,
        }
    }

    /// Who makes the pending decision (see [`Game::decider_for`]).
    pub fn decider(&self) -> Option<PlayerId> {
        self.pending.as_ref().map(|d| self.decider_for(d.player))
    }

    /// Whether `me` sees what `p` sees in the game: themselves, or the
    /// player they control (CR 723.4).
    pub(crate) fn sees_as(&self, me: PlayerId, p: PlayerId) -> bool {
        p == me || self.controlled == Some((p, me))
    }

    pub(crate) fn decide(&mut self, player: PlayerId, kind: DecisionKind, cr: &str) {
        let id = DecisionId(self.next_decision);
        self.next_decision += 1;
        let cr: CrRef = cr
            .parse()
            .unwrap_or_else(|e| panic!("engine CR literal {cr:?}: {e}"));
        self.pending = Some(PendingDecision {
            id,
            player,
            kind,
            cr,
        });
    }

    pub(crate) fn zone_vec_mut(&mut self, zone: ZoneId) -> &mut Vec<ObjectId> {
        match zone {
            ZoneId::Library(p) => &mut self.players[p.0 as usize].library,
            ZoneId::Hand(p) => &mut self.players[p.0 as usize].hand,
            ZoneId::Graveyard(p) => &mut self.players[p.0 as usize].graveyard,
            ZoneId::Battlefield => &mut self.battlefield,
            ZoneId::Exile => &mut self.exile,
            ZoneId::Command => &mut self.cmd.zone,
            ZoneId::Stack => unreachable!("the stack is handled separately"),
        }
    }

    /// Removes `id` from its zone list (not from the arena).
    pub(crate) fn detach_object(&mut self, id: ObjectId, zone: ZoneId) {
        self.detach(id, zone);
    }

    fn detach(&mut self, id: ObjectId, zone: ZoneId) {
        if zone == ZoneId::Stack {
            self.stack.retain(|s| !(s.is_spell() && s.object == id));
        } else {
            self.zone_vec_mut(zone).retain(|x| *x != id);
        }
        if zone == ZoneId::Battlefield {
            let track = self.pool.tracks_blocked_by();
            if let Some(c) = &mut self.combat {
                if track {
                    self.left_blocks
                        .extend(c.blocks.iter().copied().filter(|(b, _)| *b == id));
                }
                c.remove(id);
            }
            if !self.phased_out.is_empty() {
                self.phased_out.retain(|(x, _)| *x != id);
            }
        }
    }

    /// The zone-change primitive (CR 400.7): the object leaves its zone and a
    /// new object enters `to`. `top` puts it on top of an ordered zone,
    /// otherwise on the bottom. Returns the new id.
    pub(crate) fn move_object(&mut self, id: ObjectId, to: ZoneId, top: bool) -> Option<ObjectId> {
        let counters = self.entering_counters(id, to);
        self.move_object_with(id, to, top, |g, new| {
            g.add_entering_counters(new, &counters);
        })
    }

    /// Uses up `p`'s first boon matching the spell `spell` (card `def`) as
    /// it's cast (Savage Summoning).
    pub(crate) fn use_spell_boon(
        &mut self,
        p: PlayerId,
        spell: ObjectId,
        def: &crate::card::CardDef,
    ) {
        let Some(i) = self.spell_boons.iter().position(|b| {
            b.player == p && crate::triggers::card_matches(self, def, p, &b.filter, p)
        }) else {
            return;
        };
        let b = self.spell_boons.remove(i);
        if b.uncounterable && !self.uncounterable.contains(&spell) {
            self.uncounterable.push(spell);
        }
        if let Some(k) = b.counter {
            self.boon_counters.push((spell, k));
        }
    }

    /// CR 614.1c: "this enters with N counters" whatever puts it onto the
    /// battlefield (a resolving spell adds them itself, with its X). Every
    /// such replacement applies (CR 616.1): modular and riot both count.
    pub(crate) fn entering_counters(&self, id: ObjectId, to: ZoneId) -> EnteringCounters {
        if to == ZoneId::Battlefield && self.pool.has_replacements() {
            self.obj(id).map_or_else(Vec::new, |o| {
                let def = o.def;
                self.def(def)
                    .abilities
                    .iter()
                    .enumerate()
                    .filter_map(|(i, a)| match a {
                        ir::Ability::Replacement(r) => match (&r.event, &r.instead) {
                            (
                                ir::ReplaceEvent::WouldEnter(f),
                                ir::Effect::EntersWithCounters { counter, amount },
                                // Not cast, so never kicked (CR 702.33d).
                            ) if f.this
                                && match &r.condition {
                                    None => true,
                                    Some(ir::Condition::OpponentDealtDamageThisTurn) => {
                                        self.opponent_damaged(o.controller)
                                    }
                                    Some(ir::Condition::YouAttackedThisTurn) => {
                                        self.attacked_this_turn.contains(&o.controller)
                                    }
                                    // Riot, unleash: the "as this enters" choice
                                    // (CR 614.12), made before it moves.
                                    Some(ir::Condition::ChoiceIn { store, indices }) => {
                                        self.object_vars.iter().any(|v| {
                                            v.0 == id && v.1 == *store && indices.contains(&v.2)
                                        })
                                    }
                                    // "… if a creature died this turn" (CR 614.1c).
                                    Some(c) => self.condition(
                                        &crate::effects::EffectCtx::new(
                                            crate::effects::AbilityRef {
                                                def,
                                                ability: u8::try_from(i).unwrap_or(u8::MAX),
                                            },
                                            id,
                                            o.controller,
                                        ),
                                        c,
                                    ),
                                } =>
                            {
                                Some((def, i, *counter, amount.clone()))
                            }
                            _ => None,
                        },
                        _ => None,
                    })
                    .collect()
            })
        } else {
            Vec::new()
        }
    }

    /// CR 722.3a, 722.3c: `id` becomes prepared: a copy of its prepare spell
    /// is made in exile, which its controller may cast.
    pub(crate) fn make_prepared(&mut self, id: ObjectId) {
        let Some(o) = self.obj(id).copied() else {
            return;
        };
        let d = self.def(o.def);
        let Some(spell) = d.back.filter(|_| d.prepare) else {
            return;
        };
        if o.zone != ZoneId::Battlefield || self.prepared.iter().any(|(m, _)| *m == id) {
            return;
        }
        let timestamp = self.next_timestamp();
        let copy = self.objects.alloc(crate::state::GameObject {
            def: spell,
            owner: o.controller,
            controller: o.controller,
            zone: ZoneId::Exile,
            tapped: false,
            damage: 0,
            deathtouch_damage: false,
            control_since: self.turn.number,
            timestamp,
        });
        self.zone_vec_mut(ZoneId::Exile).push(copy);
        self.prepared.push((id, copy));
        self.cast_permissions.push(crate::state::Permission {
            card: copy,
            player: o.controller,
            lands: false,
            any_mana: false,
            this_turn: false,
            group: None,
            next_turn_after: None,
            until_end_step: false,
            until_upkeep: false,
            free: false,
            owner_draws: false,
            after_turn: None,
            exiled_with: None,
            cond: None,
        });
        self.log(Event::CopyCreated {
            object: copy,
            of: id,
        });
    }

    /// The card a face-down spell or permanent is (CR 708.5).
    pub(crate) fn face_down_card(&self, id: ObjectId) -> Option<crate::card::DefId> {
        self.morphed.iter().find(|(m, _)| *m == id).map(|(_, d)| *d)
    }

    /// Whether an opponent of `p` was dealt damage this turn (CR 702.54a).
    pub(crate) fn opponent_damaged(&self, p: PlayerId) -> bool {
        self.damaged & !(1u8 << p.0) != 0
    }

    /// Adds the counters [`Game::entering_counters`] found, as `new` enters.
    pub(crate) fn add_entering_counters(&mut self, new: ObjectId, counters: &EnteringCounters) {
        for (def, i, kind, amount) in counters {
            let ctx = EffectCtx::new(
                AbilityRef {
                    def: *def,
                    ability: u8::try_from(*i).unwrap_or(0),
                },
                new,
                self.obj(new).map_or(PlayerId(0), |o| o.controller),
            );
            let n = self.amount(&ctx, amount);
            self.add_counters(new, *kind, n);
        }
    }

    /// [`Game::move_object`], running `entering` on the new object before the
    /// zone change is logged (an "enters as a copy" effect must exist as it
    /// enters, CR 614.12, so its abilities can trigger).
    pub(crate) fn move_object_with(
        &mut self,
        id: ObjectId,
        to: ZoneId,
        top: bool,
        entering: impl FnOnce(&mut Self, ObjectId),
    ) -> Option<ObjectId> {
        let new = self.move_object_inner(id, to, top, entering)?;
        // CR 614.1a, 701.24a: bound for a graveyard but put into a library
        // instead (Darksteel Colossus): revealed, then that library is
        // shuffled. Only that replacement makes this move.
        if matches!(to, ZoneId::Graveyard(_))
            && let Some(ZoneId::Library(p)) = self.obj(new).map(|o| o.zone)
        {
            self.log(Event::Revealed {
                player: p,
                objects: vec![new],
            });
            self.shuffle_library(p);
        }
        Some(new)
    }

    fn move_object_inner(
        &mut self,
        id: ObjectId,
        to: ZoneId,
        top: bool,
        entering: impl FnOnce(&mut Self, ObjectId),
    ) -> Option<ObjectId> {
        let old = *self.objects.get(id)?;
        let old_visibility = self.temporal_visibility(id);
        // CR 111.8: a token that has left the battlefield stays where it is.
        if !self.tokens_off_field.is_empty() && self.tokens_off_field.contains(&id) {
            return None;
        }
        // CR 903.9b: the owner may have chosen the command zone instead.
        let to = self.commander_destination(id, to);
        // CR 614.1a: mandatory "exile it instead" replacements.
        let to = self.zone_replacement(id, old.zone, to);
        // CR 702.34a: a spell cast with flashback is exiled instead of going
        // anywhere else as it leaves the stack.
        let to = if old.zone == ZoneId::Stack && self.flashback.contains(&id) {
            ZoneId::Exile
        } else {
            to
        };
        // "If a spell cast this way would be put into your graveyard, exile
        // it instead" (Finale of Promise; CR 614.1a).
        let to = if old.zone == ZoneId::Stack
            && matches!(to, ZoneId::Graveyard(_))
            && self.exile_if_graveyard.contains(&id)
        {
            ZoneId::Exile
        } else {
            to
        };
        // CR 702.84a: an unearthed permanent is exiled instead of leaving
        // the battlefield any other way.
        let to = if old.zone == ZoneId::Battlefield && self.unearthed.contains(&id) {
            ZoneId::Exile
        } else {
            to
        };
        // Last known information (CR 603.10, 608.2h) before the object leaves,
        // including what it was copying (CR 707.2).
        let (power, toughness) = (self.power(id), self.toughness(id));
        let lki_def = self.chars(id).map_or(old.def, |c| c.def_id());
        let noncreature = old.zone == ZoneId::Battlefield
            && self.def(lki_def).is(CardType::Creature)
            && !self.is_creature(id);
        let keywords = (old.zone == ZoneId::Battlefield)
            .then(|| self.keywords(id))
            .filter(|k| *k != self.def(lki_def).keywords);
        if old.zone == ZoneId::Battlefield {
            self.snapshot_leave_grants(id, lki_def);
        }
        self.detach(id, old.zone);
        if old.zone == ZoneId::Exile && !self.face_down.is_empty() {
            self.face_down.retain(|x| *x != id);
        }
        if matches!(old.zone, ZoneId::Library(_)) && !self.known_in_library.is_empty() {
            self.known_in_library.retain(|(x, _)| *x != id);
        }
        let mut was_copy = !self.copies.is_empty() && self.copies.contains(&id);
        if was_copy {
            self.copies.retain(|x| *x != id);
        }
        // CR 722.3c: casting the copy of a prepare spell unprepares its
        // permanent (the copy is a copy on the stack); a prepared permanent
        // leaving takes its copy with it.
        if !self.prepared.is_empty() {
            if let Some(i) = self.prepared.iter().position(|(_, c)| *c == id) {
                self.prepared.remove(i);
                was_copy = true;
            }
            if let Some(i) = self.prepared.iter().position(|(m, _)| *m == id) {
                let (_, copy) = self.prepared.remove(i);
                self.cast_permissions.retain(|x| x.card != copy);
                self.cease_to_exist(copy);
            }
        }
        self.objects.free(id);
        self.drop_counters(id);
        let controller = match to {
            ZoneId::Library(p) | ZoneId::Hand(p) | ZoneId::Graveyard(p) => p,
            _ => old.controller,
        };
        // CR 614.1c-d, 614.12: "enters tapped" modifies the event itself.
        let tapped = to == ZoneId::Battlefield
            && self.pool.has_replacements()
            && self.enters_tapped(old.def, controller, id)
            && !self.enters_untapped(old.def, controller);
        let timestamp = self.next_timestamp();
        self.bump_layers();
        // CR 712.8a, 712.14: a double-faced card is its front face outside
        // the stack and the battlefield.
        // CR 702.103: a bestowed Aura is its card again off the battlefield.
        // CR 708.9: a face-down object leaving the battlefield or the stack is
        // revealed and is its card again, except a face-down spell resolving
        // into a face-down permanent (CR 708.4).
        let mut stays_face_down = None;
        let base = match self.morphed.iter().position(|(m, _)| *m == id) {
            Some(i) => {
                let (_, real) = self.morphed.remove(i);
                if old.zone == ZoneId::Stack && to == ZoneId::Battlefield {
                    stays_face_down = Some(real);
                    old.def
                } else {
                    real
                }
            }
            None => old.def,
        };
        let def = if to == ZoneId::Battlefield
            && old.zone != ZoneId::Battlefield
            && self.day_night == Some(false)
            && self.has_daybound(base)
        {
            self.def(base).back.unwrap_or(base)
        } else if matches!(to, ZoneId::Stack | ZoneId::Battlefield) {
            base
        } else {
            let d = self.def(base);
            d.front.or(d.bestow_of).unwrap_or(base)
        };
        let new = self.objects.alloc(GameObject {
            def,
            owner: old.owner,
            controller,
            zone: to,
            tapped,
            damage: 0,
            deathtouch_damage: false,
            control_since: self.turn.number,
            timestamp,
        });
        if let Some(real) = stays_face_down {
            self.morphed.push((new, real));
        }
        if to != ZoneId::Stack {
            let v = self.zone_vec_mut(to);
            if top { v.push(new) } else { v.insert(0, new) }
        }
        // Put on top of a library: whoever saw it there knows it (M13 13.2).
        // From a public zone, everyone (CR 400.2); from a hand or a library
        // (a put-back, a tutor to the top, a scry), its owner. The bottom
        // isn't recorded: cards often go there in a random order the owner
        // doesn't see ("put the rest on the bottom in a random order").
        if top && let ZoneId::Library(_) = to {
            let who = match old.zone {
                ZoneId::Hand(_) | ZoneId::Library(_) => Some(old.owner),
                _ => None,
            };
            self.known_in_library.push((new, who));
        }
        self.commander_moved(id, Some(new), to);
        if !self.uncounterable.is_empty() {
            self.uncounterable.retain(|x| *x != id);
        }
        if !self.instant_cast.is_empty() {
            self.instant_cast.retain(|x| *x != id);
        }
        // The spell leaves the stack: its rider applies to the permanent only.
        if !self.haste_spells.is_empty() {
            self.haste_spells.retain(|x| x.0 != id);
        }
        if !self.kicked.is_empty() {
            self.kicked.retain(|x| *x != id);
        }
        if !self.awakened.is_empty() {
            self.awakened.retain(|x| *x != id);
        }
        if !self.squad_paid.is_empty() {
            self.squad_paid.retain(|x| x.0 != id);
        }
        if !self.designations.is_empty() {
            self.designations.retain(|x| x.0 != id);
        }
        if !self.bought_back.is_empty() {
            self.bought_back.retain(|x| *x != id);
        }
        if !self.unearthed.is_empty() {
            self.unearthed.retain(|x| *x != id);
        }
        if !self.rebounding.is_empty() {
            self.rebounding.retain(|x| *x != id);
        }
        if !self.foretold.is_empty() {
            self.foretold.retain(|x| x.0 != id);
        }
        if !self.plotted.is_empty() {
            self.plotted.retain(|x| x.0 != id);
        }
        if !self.skip_untap.is_empty() {
            self.skip_untap.retain(|x| *x != id);
        }
        if !self.artifact_spells.is_empty() {
            self.artifact_spells.retain(|x| *x != id);
        }
        // CR 702.95e: leaving the battlefield unpairs.
        if !self.pairs.is_empty() {
            self.pairs.retain(|x| x.0 != id && x.1 != id);
        }
        if !self.class_levels.is_empty() {
            self.class_levels.retain(|x| x.0 != id);
        }
        // CR 400.7d: a permanent knows the mana spent on the spell it was.
        if to == ZoneId::Battlefield && old.zone == ZoneId::Stack {
            for x in &mut self.mana_spent {
                if x.0 == id {
                    x.0 = new;
                }
            }
            for x in &mut self.mana_spent_types {
                if x.0 == id {
                    x.0 = new;
                }
            }
        }
        // CR 310.11a: chosen as it enters, the protector stays with it there.
        if !self.protectors.is_empty() {
            if to == ZoneId::Battlefield {
                for x in &mut self.protectors {
                    if x.0 == id {
                        x.0 = new;
                    }
                }
            } else {
                self.protectors.retain(|x| x.0 != id);
            }
        }
        // CR 702.99c: encoded while the card stays exiled and the creature
        // stays on the battlefield.
        if !self.encoded.is_empty() {
            self.encoded.retain(|(c, k)| *c != id && *k != id);
        }
        if !self.regen_shields.is_empty() {
            self.regen_shields.retain(|x| *x != id);
        }
        if !self.free_casts.is_empty() {
            self.free_casts.retain(|x| *x != id);
        }
        if !self.spliced.is_empty() {
            self.spliced.retain(|x| x.0 != id);
        }
        if !self.cast_permanents.is_empty() {
            self.cast_permanents.retain(|x| *x != id);
        }
        if !self.evoked.is_empty() {
            self.evoked.retain(|x| *x != id);
        }
        if !self.cost_choice.is_empty() {
            self.cost_choice.retain(|(x, _)| *x != id);
        }
        // A permanent's triggered or activated ability keeps its division on
        // the stack after the permanent leaves (CR 113.7a, 603.3d).
        if !self.divisions.is_empty() && old.zone != ZoneId::Battlefield {
            self.divisions.retain(|(x, _)| *x != id);
        }
        if !self.flash_restricted.is_empty() {
            self.flash_restricted.retain(|x| *x != id);
        }
        if !self.entered_x.is_empty() {
            self.entered_x.retain(|(x, _)| *x != id);
        }
        if !self.bargained.is_empty() {
            self.bargained.retain(|x| *x != id);
        }
        if !self.gifts.is_empty() {
            self.gifts.retain(|(x, _)| *x != id);
        }
        // Apple of Eden: playing or casting it this way, its owner draws.
        let owner_draws = matches!(to, ZoneId::Stack | ZoneId::Battlefield)
            && self
                .cast_permissions
                .iter()
                .any(|x| x.card == id && x.owner_draws);
        if !self.cast_permissions.is_empty() {
            // "a spell from among them": casting one ends the others.
            let groups: SmallVec<[u64; 1]> = if to == ZoneId::Stack {
                self.cast_permissions
                    .iter()
                    .filter(|x| x.card == id)
                    .filter_map(|x| x.group)
                    .collect()
            } else {
                SmallVec::new()
            };
            self.cast_permissions
                .retain(|x| x.card != id && !x.group.is_some_and(|g| groups.contains(&g)));
        }
        if !self.granted_flashback.is_empty() && to != ZoneId::Stack {
            self.granted_flashback.retain(|x| *x != id);
        }
        // A triggered ability (it uses the stack): the owner is the
        // triggering player.
        if owner_draws {
            let def = self.obj(new).map_or(old.def, |o| o.def);
            let mut ctx = EffectCtx::new(
                AbilityRef {
                    def,
                    ability: crate::effects::OWNER_DRAWS,
                },
                new,
                old.controller,
            );
            ctx.triggering_player = Some(old.owner);
            self.pending_triggers.push(crate::triggers::PendingTrigger {
                source: new,
                source_def: def,
                ability: crate::effects::OWNER_DRAWS,
                controller: self.obj(new).map_or(old.controller, |o| o.controller),
                info: crate::triggers::TriggerInfo {
                    became: None,
                    object: Some(new),
                    player: Some(old.owner),
                    lki: None,
                    mana: None,
                    stack_ability: None,
                    amount: None,
                },
                delayed: Some(Box::new(crate::triggers::DelayedTrigger {
                    trigger: ir::Trigger::AnyOf(Vec::new()),
                    path: SmallVec::new(),
                    ctx,
                    object: None,
                })),
            });
        }
        if !self.linked_casting.is_empty() {
            self.linked_casting.retain(|(x, _)| *x != id);
        }
        if !self.escaped.is_empty() {
            self.escaped.retain(|x| *x != id);
        }
        if !self.escaping.is_empty() {
            self.escaping.retain(|(x, _)| *x != id);
        }
        if !self.flashback.is_empty() {
            self.flashback.retain(|x| *x != id);
        }
        if !self.cost_paid.is_empty() {
            self.cost_paid.retain(|(x, _, _)| *x != id);
        }
        if !self.suspended.is_empty() {
            self.suspended.retain(|x| *x != id);
        }
        if !self.suspend_haste.is_empty() {
            self.suspend_haste.retain(|x| *x != id);
        }
        if !self.graveyard_casts.is_empty() {
            self.graveyard_casts.retain(|(x, _)| *x != id);
        }
        if !self.library_casts.is_empty() {
            self.library_casts.retain(|x| *x != id);
        }
        if !self.exile_casts.is_empty() {
            self.exile_casts.retain(|x| *x != id);
        }
        if !self.exile_if_graveyard.is_empty() && to != ZoneId::Stack {
            self.exile_if_graveyard.retain(|x| *x != id);
        }
        // CR 614.12: an "as this enters" choice goes with it onto the
        // battlefield; anything else forgets it (CR 400.7).
        if to == ZoneId::Battlefield && self.def(old.def).as_enters().is_some() {
            let mut carried = false;
            for v in &mut self.object_vars {
                if v.0 == id {
                    v.0 = new;
                    carried = true;
                }
            }
            if !carried {
                self.unasked_entering += 1;
            }
        } else if !self.object_vars.is_empty() {
            self.object_vars.retain(|v| v.0 != id);
        }
        // A copy stays a copy as it moves (it's cast from exile, CR 707.12).
        if was_copy {
            self.copies.push(new);
        }
        if to != ZoneId::Battlefield && self.def(old.def).token {
            self.tokens_off_field.push(new);
        }
        if to == ZoneId::Battlefield && self.pool.tracks_power_up() {
            self.entered_this_turn.push(new);
        }
        entering(self, new);
        // CR 614.1c, 614.12: another permanent's "enters with an additional
        // counter" (Metallic Mimic).
        if to == ZoneId::Battlefield && self.pool.has_replacements() {
            self.add_extra_entering_counters(new);
        }
        // CR 722.3a: "enters prepared".
        if to == ZoneId::Battlefield && self.def(def).enters_prepared() {
            self.make_prepared(new);
        }
        // CR 714.3a: a Saga enters with a lore counter (chapter I triggers).
        if to == ZoneId::Battlefield {
            let def = self.chars(new).map_or(old.def, |c| c.def_id());
            if self.def(def).type_line.has_subtype("Saga")
                && self.def(def).final_chapter().is_some()
            {
                self.add_counters(new, kiln_cards::ir::CounterKind::Lore, 1);
            }
        }
        // CR 306.5b: a planeswalker enters with its printed loyalty (a
        // copy's, since the copy effect applies as it enters, CR 707.2).
        if to == ZoneId::Battlefield {
            let def = self.chars(new).map_or(old.def, |c| c.def_id());
            if let Some(n) = self.def(def).loyalty
                && self.def(def).is(CardType::Planeswalker)
            {
                self.add_counters(
                    new,
                    ir::CounterKind::Loyalty,
                    u32::try_from(n.max(0)).unwrap_or(0),
                );
            }
        }
        // CR 310.4b: a battle enters with its printed defense.
        if to == ZoneId::Battlefield {
            let def = self.chars(new).map_or(old.def, |c| c.def_id());
            if let Some(n) = self.def(def).defense
                && self.def(def).is(CardType::Battle)
            {
                self.add_counters(
                    new,
                    ir::CounterKind::Defense,
                    u32::try_from(n.max(0)).unwrap_or(0),
                );
            }
        }
        self.log_with_visibility(
            Event::ZoneChange {
                def: lki_def,
                owner: old.owner,
                controller: old.controller,
                power,
                toughness,
                from: old.zone,
                to,
                old: id,
                new,
                noncreature,
                keywords,
            },
            Some(old_visibility),
        );
        Some(new)
    }

    /// CR 121.1: draw a card. Drawing from an empty library flags the
    /// player for CR 704.5b.
    pub(crate) fn draw(&mut self, p: PlayerId) {
        // "Each player can't draw more than one card each turn" (Spirit of
        // the Labyrinth; CR 101.2): the draw doesn't happen, so an empty
        // library doesn't matter either.
        if self.pool.has_rule_statics()
            && self.drawn_this_turn.iter().any(|(q, _)| *q == p)
            && self
                .active_rule_statics()
                .iter()
                .any(|(_, controller, e)| match e {
                    kiln_cards::ir::StaticEffect::Rule(
                        kiln_cards::ir::RuleMod::OneDrawEachTurn,
                    ) => true,
                    // Narset, Parter of Veils: only its controller's opponents.
                    kiln_cards::ir::StaticEffect::Rule(
                        kiln_cards::ir::RuleMod::OpponentsOneDrawEachTurn,
                    ) => *controller != p,
                    _ => false,
                })
        {
            return;
        }
        let Some(&top) = self.player(p).library.last() else {
            self.player_mut(p).drew_from_empty = true;
            return;
        };
        // Tracked only when something could care ("except the first one they
        // draw in each of their draw steps"), so trigger-free games keep M2 state.
        let first_in_draw_step = (self.pool.has_triggers() || self.pool.has_replacements())
            && p == self.turn.active
            && self.turn.step == Step::Draw
            && !self.drew_in_draw_step;
        if first_in_draw_step {
            self.drew_in_draw_step = true;
        }
        if let Some(new) = self.move_object(top, ZoneId::Hand(p), true) {
            if self.pool.tracks_spells() {
                self.drawn_this_turn.push((p, new));
            }
            self.log(Event::Drew {
                player: p,
                object: new,
                first_in_draw_step,
            });
        }
    }

    /// Returns the life actually lost.
    pub(crate) fn lose_life(&mut self, p: PlayerId, amount: u32) -> u32 {
        if amount == 0 || self.has_player_rule(p, kiln_cards::ir::PlayerRuleKind::LifeCantChange) {
            return 0;
        }
        let pl = self.player_mut(p);
        pl.life = pl.life.saturating_sub(i64::from(amount));
        if self.pool.tracks_life_lost() {
            match self.life_lost_turn.iter_mut().find(|x| x.0 == p) {
                Some(x) => x.1 = x.1.saturating_add(amount),
                None => self.life_lost_turn.push((p, amount)),
            }
        }
        // Statics conditioned on life totals ("as long as you have 30 or
        // more life") may change.
        if self.pool.has_layer_statics() {
            self.bump_layers();
        }
        self.log(Event::LifeLost { player: p, amount });
        amount
    }

    pub(crate) fn gain_life(&mut self, p: PlayerId, amount: u32) {
        // CR 614.1a: "you gain twice that much life instead".
        let amount = if self.pool.has_rule_statics() {
            let factor: u32 = self
                .active_rule_statics()
                .iter()
                .filter_map(|(_, c, e)| match e {
                    ir::StaticEffect::Rule(ir::RuleMod::LifeGainMultiplied(f)) if *c == p => {
                        Some(*f)
                    }
                    _ => None,
                })
                .product();
            amount.saturating_mul(factor)
        } else {
            amount
        };
        if amount == 0
            || !self.in_game(p)
            || self.has_player_rule(p, kiln_cards::ir::PlayerRuleKind::LifeCantChange)
            || self.player_has_rule(p, kiln_cards::ir::PlayerRuleKind::CantGainLife)
        {
            return;
        }
        let pl = self.player_mut(p);
        pl.life = pl.life.saturating_add(i64::from(amount));
        if self.pool.has_layer_statics() {
            self.bump_layers();
        }
        if self.pool.tracks_life_gained() && !self.gained_life_turn.contains(&p) {
            self.gained_life_turn.push(p);
        }
        self.log(Event::LifeGained { player: p, amount });
    }

    /// A player who controls a permanent with ascend and ten or more
    /// permanents but doesn't have the city's blessing yet (CR 702.131b).
    pub(crate) fn city_blessing_due(&self, only: Option<PlayerId>) -> Option<PlayerId> {
        if !self.pool.has_ascend() {
            return None;
        }
        self.players
            .iter()
            .map(|pl| pl.id)
            .filter(|p| only.is_none_or(|o| o == *p) && !self.city_blessed.contains(p))
            .find(|p| {
                let mine: Vec<ObjectId> = self
                    .battlefield
                    .iter()
                    .copied()
                    .filter(|id| self.on_battlefield_now(*id))
                    .filter(|id| self.chars(*id).is_some_and(|c| c.controller() == *p))
                    .collect();
                mine.len() >= 10
                    && mine.iter().any(|id| {
                        self.abilities_of(*id)
                            .iter()
                            .any(|(_, a)| matches!(a, ir::Ability::Keyword(ir::Keyword::Ascend)))
                    })
            })
    }

    /// The object designated `p`'s Ring-bearer, wherever it is now; the
    /// filters check it's still on the battlefield under their control (CR
    /// 701.54e).
    pub(crate) fn ring_bearer_raw(&self, p: PlayerId) -> Option<ObjectId> {
        self.ring_bearer
            .iter()
            .find(|(q, _)| *q == p)
            .map(|(_, id)| *id)
    }

    /// How many times the Ring has tempted `p` (CR 701.54c).
    pub fn ring_tempted(&self, p: PlayerId) -> u32 {
        self.ring_tempted
            .iter()
            .find(|(q, _)| *q == p)
            .map_or(0, |(_, n)| *n)
    }

    /// The Ring tempts `p` (CR 701.54a, 701.54c): they get The Ring emblem
    /// if they have none, and the count goes up. Choosing the Ring-bearer
    /// is the caller's.
    pub(crate) fn ring_tempts(&mut self, p: PlayerId) {
        if let Some(e) = self.ring_tempted.iter_mut().find(|(q, _)| *q == p) {
            e.1 = e.1.saturating_add(1);
        } else {
            self.ring_tempted.push((p, 1));
            self.ring_tempted.sort();
            if let Some(def) = self.pool.ring() {
                let timestamp = self.next_timestamp();
                let id = self.objects.alloc(crate::state::GameObject {
                    def,
                    owner: p,
                    controller: p,
                    zone: ZoneId::Command,
                    tapped: false,
                    damage: 0,
                    deathtouch_damage: false,
                    control_since: self.turn.number,
                    timestamp,
                });
                self.cmd.zone.push(id);
            }
        }
        self.bump_layers();
    }

    /// `bearer` becomes `p`'s Ring-bearer (CR 701.54a), and the Ring has
    /// tempted them (CR 701.54d).
    pub(crate) fn choose_ring_bearer(&mut self, p: PlayerId, bearer: Option<ObjectId>) {
        if let Some(id) = bearer {
            self.ring_bearer.retain(|(q, _)| *q != p);
            self.ring_bearer.push((p, id));
            self.ring_bearer.sort();
            self.bump_layers();
        }
        self.log(Event::RingTempted { player: p, bearer });
    }

    /// Ring-bearers that left the battlefield or their player's control
    /// (CR 701.54a): the designation ends.
    pub(crate) fn lost_ring_bearers(&self) -> Vec<PlayerId> {
        self.ring_bearer
            .iter()
            .filter(|(p, id)| {
                !(self.on_battlefield_now(*id)
                    && self.chars(*id).is_some_and(|c| c.controller() == *p))
            })
            .map(|(p, _)| *p)
            .collect()
    }

    /// `p`'s speed; 0 if they have none (CR 702.179f).
    pub fn speed(&self, p: PlayerId) -> u8 {
        self.speed_of(p)
    }

    /// `p`'s speed; 0 if they have none (CR 702.179f).
    pub(crate) fn speed_of(&self, p: PlayerId) -> u8 {
        self.speed
            .iter()
            .find(|(q, _)| *q == p)
            .map_or(0, |(_, s)| *s)
    }

    /// A player with no speed who controls a permanent with start your
    /// engines! (CR 704.5z).
    pub(crate) fn speed_due(&self) -> Option<PlayerId> {
        self.pool.speed()?;
        self.players
            .iter()
            .filter(|pl| pl.in_game() && !self.speed.iter().any(|(q, _)| *q == pl.id))
            .map(|pl| pl.id)
            .find(|p| {
                self.battlefield.iter().copied().any(|id| {
                    self.on_battlefield_now(id)
                        && self.chars(id).is_some_and(|c| c.controller() == *p)
                        && self.abilities_of(id).iter().any(|(_, a)| {
                            matches!(a, ir::Ability::Keyword(ir::Keyword::StartYourEngines))
                        })
                })
            })
    }

    /// Sets `p`'s speed to `to` (at most 4, CR 702.179d-e). A player who gets
    /// speed gets the designation carrying its inherent trigger.
    pub(crate) fn set_speed(&mut self, p: PlayerId, to: u8) {
        let to = to.min(4);
        if let Some(e) = self.speed.iter_mut().find(|(q, _)| *q == p) {
            e.1 = to;
        } else {
            self.speed.push((p, to));
            self.speed.sort();
            if let Some(def) = self.pool.speed() {
                let timestamp = self.next_timestamp();
                let id = self.objects.alloc(crate::state::GameObject {
                    def,
                    owner: p,
                    controller: p,
                    zone: ZoneId::Command,
                    tapped: false,
                    damage: 0,
                    deathtouch_damage: false,
                    control_since: self.turn.number,
                    timestamp,
                });
                self.cmd.zone.push(id);
            }
        }
        self.bump_layers();
    }

    /// Whether `p` has the city's blessing, or gets it now (CR 702.131b-c).
    pub(crate) fn has_city_blessing(&self, p: PlayerId) -> bool {
        self.city_blessed.contains(&p) || self.city_blessing_due(Some(p)).is_some()
    }

    /// CR 701.19a: uses a regeneration shield on `id` instead of destroying
    /// it: tap it, remove all damage from it, remove it from combat.
    pub(crate) fn try_regenerate(&mut self, id: ObjectId) -> bool {
        let Some(i) = self.regen_shields.iter().position(|x| *x == id) else {
            return false;
        };
        self.regen_shields.remove(i);
        if let Some(o) = self.objects.get_mut(id) {
            o.damage = 0;
            o.deathtouch_damage = false;
        }
        self.tap(id);
        if let Some(c) = &mut self.combat {
            c.remove(id);
        }
        self.bump_state_statics();
        true
    }

    pub(crate) fn tap(&mut self, id: ObjectId) {
        if let Some(o) = self.objects.get_mut(id)
            && !o.tapped
        {
            o.tapped = true;
            self.bump_state_statics();
            if self.pool.tracks_tapped() {
                match self.tapped_this_turn.iter_mut().find(|x| x.0 == id) {
                    Some(x) => x.1 += 1,
                    None => self.tapped_this_turn.push((id, 1)),
                }
            }
            self.log(Event::Tapped { object: id });
        }
    }

    /// Players lose simultaneously (CR 704.3) and leave the game (CR 800.4a).
    /// The game-over check runs once afterwards, so if everyone remaining
    /// loses at once the game is a draw (CR 104.4a).
    pub(crate) fn players_lose(&mut self, losers: &[(PlayerId, LossReason)]) {
        // "You can't lose the game" stops every loss but a concession (CR 104.3a).
        let losers: SmallVec<[(PlayerId, LossReason); 8]> = losers
            .iter()
            .copied()
            .filter(|&(p, reason)| {
                self.in_game(p) && (reason == LossReason::Conceded || self.can_lose(p))
            })
            .collect();
        for &(p, reason) in &losers {
            self.player_mut(p).status = PlayerStatus::Lost(reason);
            self.log(Event::PlayerLost { player: p, reason });
        }
        for &(p, _) in &losers {
            self.remove_from_game(p);
        }
        self.check_game_over();
    }

    /// CR 104.3a: `p` concedes; they leave the game at once and lose. The
    /// pending decision is derived again for the game that remains.
    /// Returns `false` if `p` isn't in the game or the game is over.
    pub fn concede(&mut self, p: PlayerId) -> bool {
        if self.result.is_some() || !self.in_game(p) {
            return false;
        }
        self.pending = None;
        self.players_lose(&[(p, LossReason::Conceded)]);
        // The decision's task is on top of the stack and runs again against
        // the game that remains. A procedure that now needs a player who
        // left, or has no legal option, can't continue (their objects and
        // abilities left the game, CR 800.4a): it ends.
        while self.result.is_none() {
            if let Some(Task::Priority { checked }) = self.tasks.last_mut() {
                // Priority comes after state-based actions and triggers (CR 117.5).
                *checked = false;
            }
            self.run();
            match &self.pending {
                Some(d) if !self.in_game(d.player) || d.option_count() == 0 => {
                    self.pending = None;
                    self.tasks.pop();
                }
                _ => break,
            }
        }
        true
    }

    /// Whether `p` can lose the game now (not under "can't lose").
    pub(crate) fn can_lose(&self, p: PlayerId) -> bool {
        !self.player_has_rule(p, kiln_cards::ir::PlayerRuleKind::CantLose)
    }

    /// Whether `p` can win by an effect: no opponent still in the game has
    /// "your opponents can't win the game".
    pub(crate) fn can_win(&self, p: PlayerId) -> bool {
        !self.players.iter().any(|q| {
            q.id != p
                && q.in_game()
                && self.player_has_rule(q.id, kiln_cards::ir::PlayerRuleKind::OpponentsCantWin)
        })
    }

    /// CR 800.4a: everything the player owns leaves the game. (Spells they
    /// controlled but didn't own, and permanents they controlled but didn't
    /// own, need control-changing effects, which M2 doesn't have.)
    fn remove_from_game(&mut self, p: PlayerId) {
        // CR 725.4: if the monarch leaves, the active player (or, if that's
        // them, the next player in turn order) becomes the monarch.
        if self.monarch_player() == Some(p) {
            let next = if self.turn.active != p && self.player(self.turn.active).in_game() {
                self.turn.active
            } else {
                self.next_in_game(p)
            };
            if next == p {
                self.monarch = None;
            } else {
                self.become_monarch(next);
            }
        }
        let owned: Vec<(ObjectId, ZoneId)> = self
            .objects
            .iter()
            .filter(|(_, o)| o.owner == p)
            .map(|(id, o)| (id, o.zone))
            .collect();
        for (id, zone) in owned {
            self.detach(id, zone);
            self.commander_moved(id, None, zone);
            self.objects.free(id);
            self.drop_counters(id);
        }
        // Phased-out permanents they owned left too (CR 702.26d: still on the battlefield).
        let objects = &self.objects;
        self.phased_out.retain(|(id, _)| objects.get(*id).is_some());
        self.object_vars
            .retain(|(id, _, _)| objects.get(*id).is_some());
        self.bump_layers();
        let pl = self.player_mut(p);
        pl.library.clear();
        pl.hand.clear();
        pl.graveyard.clear();
        pl.pool.clear();
        self.artifact_mana.retain(|x| x.0 != p);
        // Statics that count a zone's cards (delirium) see the emptied zones.
        self.bump_layers();
        self.restricted.retain(|r| r.player != p);
        // CR 800.4a: effects giving them control of a player end.
        self.player_control.retain(|(_, c)| *c != p);
        if self.controlled.is_some_and(|(_, c)| c == p) {
            self.controlled = None;
        }
        // CR 800.4a: effects giving them control of objects end.
        self.end_effects(
            |e| matches!(e.effect, crate::layers::LayerEffect::Control { to, .. } if to == p),
        );
        // CR 800.4a/d: their abilities on the stack and waiting to go on it
        // cease to exist, as do their delayed triggers.
        self.pending_triggers.retain(|t| t.controller != p);
        self.stack.retain(|s| s.is_spell() || s.controller != p);
        self.delayed.retain(|d| d.ctx.controller != p);
        // CR 800.4a: then anything they still control is exiled.
        let controlled: Vec<ObjectId> = self
            .battlefield
            .iter()
            .chain(self.phased_out.iter().map(|(id, _)| id))
            .copied()
            .chain(self.stack.iter().filter(|s| s.is_spell()).map(|s| s.object))
            .filter(|id| self.obj(*id).is_some_and(|o| o.controller == p))
            .collect();
        for id in controlled {
            if self.phased_out.iter().any(|(x, _)| *x == id) {
                self.phased_out.retain(|(x, _)| *x != id);
                self.battlefield.push(id);
            }
            self.move_object(id, ZoneId::Exile, true);
        }
        self.log(Event::PlayerLeft { player: p });
        self.turn.passes = 0;
        // CR 800.4a: if they had priority, it passes to the next player in turn order.
        if self.turn.priority == Some(p) {
            self.turn.priority = Some(self.next_in_game(p));
        }
    }

    /// The monarch, if there is one (CR 725.1).
    pub(crate) fn monarch_player(&self) -> Option<PlayerId> {
        self.monarch
            .and_then(|id| self.obj(id))
            .map(|o| o.controller)
    }

    /// `p` becomes the monarch; the current monarch ceases to be (CR 725.3).
    pub(crate) fn become_monarch(&mut self, p: PlayerId) {
        if self.monarch_player() == Some(p) {
            return;
        }
        if let Some(id) = self.monarch
            && let Some(o) = self.objects.get_mut(id)
        {
            o.controller = p;
            o.owner = p;
            o.control_since = self.turn.number;
        } else {
            let Some(def) = self.pool.monarch() else {
                return;
            };
            let timestamp = self.next_timestamp();
            let id = self.objects.alloc(crate::state::GameObject {
                def,
                owner: p,
                controller: p,
                zone: ZoneId::Command,
                tapped: false,
                damage: 0,
                deathtouch_damage: false,
                control_since: self.turn.number,
                timestamp,
            });
            self.cmd.zone.push(id);
            self.monarch = Some(id);
        }
        self.bump_layers();
        self.log(Event::BecameMonarch { player: p });
    }

    /// CR 104.2a / 104.4a.
    pub(crate) fn check_game_over(&mut self) {
        if self.result.is_some() {
            return;
        }
        let remaining: SmallVec<[PlayerId; 8]> = self
            .players
            .iter()
            .filter(|p| p.in_game())
            .map(|p| p.id)
            .collect();
        let turn = self.turn.number;
        match remaining.as_slice() {
            [] => self.end_game(GameResult::Draw { turn }),
            [winner] => {
                let w = *winner;
                self.player_mut(w).status = PlayerStatus::Won;
                self.end_game(GameResult::Win { player: w, turn });
            }
            _ => {}
        }
    }

    pub(crate) fn end_game(&mut self, result: GameResult) {
        // Players' statuses changed (a winner isn't "in the game" for
        // conditions that name them).
        self.bump_layers();
        self.result = Some(result);
        self.pending = None;
        self.tasks.clear();
        self.log(Event::GameOver);
    }

    // ---- the loop ----------------------------------------------------------

    /// Runs tasks until a decision is needed or the game ends.
    pub(crate) fn run(&mut self) {
        while self.pending.is_none() && self.result.is_none() {
            let Some(task) = self.tasks.pop() else {
                unreachable!("the task stack never empties while the game runs");
            };
            self.execute(task);
        }
    }

    fn execute(&mut self, task: Task) {
        match task {
            Task::DrawOpeningHands => {
                for p in self.turn_order_from(self.starting_player) {
                    for _ in 0..self.rules.starting_hand_size {
                        self.draw(p);
                    }
                }
            }
            Task::MulliganRound => {
                let order: SmallVec<[PlayerId; 8]> = self
                    .turn_order_from(self.starting_player)
                    .into_iter()
                    .filter(|p| !self.player(*p).kept)
                    .collect();
                if !order.is_empty() {
                    self.tasks.push(Task::MulliganDeclare {
                        order,
                        next: 0,
                        takers: SmallVec::new(),
                    });
                }
            }
            Task::MulliganDeclare {
                order,
                next,
                takers,
            } => self.mulligan_declare(order, next, takers),
            Task::MulliganBottom { player, remaining } => {
                let cards = self.player(player).hand.clone();
                if remaining == 0 || cards.is_empty() {
                    return;
                }
                self.tasks.push(Task::MulliganBottom { player, remaining });
                self.decide(
                    player,
                    DecisionKind::BottomCard { remaining, cards },
                    "103.5",
                );
            }
            Task::BeginTurn => self.begin_turn(),
            Task::BeginStep => self.begin_step(),
            Task::Priority { checked } => self.priority(checked),
            Task::EndStep => self.end_step(),
            Task::Untap { asked, keep } => self.untap_step(asked, keep),
            Task::Resolve => self.resolve_top(),
            Task::Cast(t) => self.cast_step(t),
            // Wait for their decisions; answered in `answer`.
            Task::ChooseFace { .. } | Task::EnteringLand { .. } => {}
            Task::ManualPay(t) => self.manual_pay_step(t),
            Task::DeclareAttackers(t) => self.attack_step(t),
            Task::Exert { left } => self.exert_step(left),
            Task::Enlist { left } => self.enlist_step(left),
            Task::DeclareBlockers(t) => self.block_step(t),
            Task::CombatDamage(t) => self.damage_step(t),
            Task::Cleanup { discarded } => self.cleanup(discarded),
            Task::Sba(t) => self.sba_step(t),
            Task::Effect(t) => self.effect_step(t),
            Task::SpendMana {
                player,
                spend,
                spell,
            } => self.spend_mana(player, spend, spell),
            Task::FinishAbility { source, ability } => self.finish_ability(source, ability),
            Task::StackTriggers(t) => self.stack_triggers_step(t),
            Task::Draw(t) => self.draw_task_step(t),
            Task::Shortcut(t) => self.shortcut_step(t),
            Task::Pregame { order, next } => self.pregame_step(order, next),
            Task::FinishSpell { object } => {
                if let Some(o) = self.obj(object).copied()
                    && o.zone == ZoneId::Stack
                {
                    // CR 702.99a-b: a cipher card may be encoded instead.
                    let creatures: Vec<Option<ObjectId>> = if self
                        .def(o.def)
                        .abilities
                        .contains(&ir::Ability::Keyword(ir::Keyword::Cipher))
                        && !self.copies.contains(&object)
                    {
                        self.battlefield
                            .iter()
                            .copied()
                            .filter(|c| {
                                self.on_battlefield_now(*c)
                                    && self.is_creature(*c)
                                    && self.obj(*c).is_some_and(|x| x.controller == o.controller)
                            })
                            .map(Some)
                            .collect()
                    } else {
                        Vec::new()
                    };
                    // CR 715.3d: an Adventure is exiled instead, and may then
                    // be played (cast as the creature, or played as the land:
                    // Lindblum) while it stays exiled.
                    let adventure = !self.copies.contains(&object)
                        && self.def(o.def).front.is_some_and(|f| self.def(f).adventure);
                    if adventure {
                        if let Some(new) = self.move_object(object, ZoneId::Exile, true) {
                            self.cast_permissions.push(crate::state::Permission {
                                card: new,
                                player: o.controller,
                                lands: true,
                                any_mana: false,
                                this_turn: false,
                                group: None,
                                next_turn_after: None,
                                until_end_step: false,
                                until_upkeep: false,
                                free: false,
                                owner_draws: false,
                                after_turn: None,
                                exiled_with: None,
                                cond: None,
                            });
                        }
                    } else if self.rebounding.contains(&object) && !self.copies.contains(&object) {
                        // CR 702.88a: exiled, and castable free at its
                        // controller's next upkeep.
                        if let Some(new) = self.move_object(object, ZoneId::Exile, true) {
                            self.delayed.push(crate::triggers::DelayedTrigger {
                                trigger: ir::Trigger::BeginningOf {
                                    step: ir::StepName::Upkeep,
                                    whose: ir::PlayerRel::You,
                                },
                                path: SmallVec::new(),
                                ctx: crate::effects::EffectCtx::new(
                                    crate::effects::AbilityRef {
                                        def: o.def,
                                        ability: crate::effects::REBOUND_CAST,
                                    },
                                    new,
                                    o.controller,
                                ),
                                object: None,
                            });
                        }
                    } else if self.bought_back.contains(&object) && !self.copies.contains(&object) {
                        // CR 702.27a: bought back, it goes to its owner's hand
                        // (flashback's exile still applies, CR 702.34a).
                        self.move_object(object, ZoneId::Hand(o.owner), true);
                    } else if creatures.is_empty() {
                        self.move_object(object, ZoneId::Graveyard(o.owner), true);
                    } else {
                        let mut cards = creatures;
                        cards.push(None);
                        self.tasks.push(Task::Cipher { object });
                        self.decide(
                            o.controller,
                            DecisionKind::ChooseCard {
                                source: object,
                                purpose: crate::decision::CardPurpose::Encode,
                                cards,
                            },
                            "702.99a",
                        );
                    }
                }
            }
            // Answered in `answer`.
            Task::Cipher { .. } => {}
        }
    }

    fn answer(&mut self, task: Task, decision: PendingDecision, option: usize) {
        match (task, decision.kind) {
            (
                Task::MulliganDeclare {
                    order,
                    next,
                    mut takers,
                },
                DecisionKind::Mulligan { .. },
            ) => {
                let p = order[next];
                if option == 1 {
                    takers.push(p);
                } else {
                    self.player_mut(p).kept = true;
                    let hand_size = u32::try_from(self.player(p).hand.len()).unwrap_or(0);
                    self.log(Event::Kept {
                        player: p,
                        hand_size,
                    });
                }
                self.tasks.push(Task::MulliganDeclare {
                    order,
                    next: next + 1,
                    takers,
                });
            }
            (
                Task::MulliganBottom { player, remaining },
                DecisionKind::BottomCard { cards, .. },
            ) => {
                self.move_object(cards[option], ZoneId::Library(player), false);
                self.tasks.push(Task::MulliganBottom {
                    player,
                    remaining: remaining - 1,
                });
            }
            (Task::Priority { .. }, DecisionKind::Priority { actions }) => {
                self.priority_answer(decision.player, actions[option]);
            }
            (Task::Cast(t), kind) => self.cast_answer(t, kind, option),
            (Task::EnteringLand { player, card }, kind) => {
                self.record_entering_choice(&kind, option);
                self.play_land(player, card);
            }
            (Task::ChooseFace { player, card, land }, DecisionKind::ChooseFace { faces, .. }) => {
                if let Some(o) = self.objects.get_mut(card) {
                    o.def = faces[option];
                }
                // The face is a characteristic the layers read (CR 712.8).
                self.bump_layers();
                if land {
                    self.play_land(player, card);
                } else {
                    self.begin_cast(player, card);
                }
            }
            (Task::ManualPay(t), DecisionKind::ManaStep { steps, .. }) => {
                self.manual_pay_answer(t, steps[option]);
            }
            (
                Task::DeclareAttackers(t),
                DecisionKind::DeclareAttacker {
                    targets,
                    planeswalkers,
                    ..
                },
            ) => match targets.get(option) {
                Some(&target) => self.attack_answer(t, target.map(|p| (p, None))),
                None => {
                    let pw = planeswalkers[option - targets.len()];
                    // CR 310.8d: a battle's defending player is its protector.
                    let controller = self
                        .protector(pw)
                        .or_else(|| self.obj(pw).map(|o| o.controller))
                        .unwrap_or(self.turn.active);
                    self.attack_answer(t, Some((controller, Some(pw))));
                }
            },
            (Task::DeclareBlockers(t), DecisionKind::DeclareBlocker { attackers, .. }) => {
                self.block_answer(t, attackers[option]);
            }
            (
                Task::CombatDamage(t),
                DecisionKind::Optional {
                    source,
                    kind: crate::decision::OptionalKind::AssignAsUnblocked,
                },
            ) => self.unblocked_answer(t, source, option == 1),
            (Task::CombatDamage(t), DecisionKind::AssignDamage { recipients, .. }) => {
                self.damage_answer(t, recipients[option]);
            }
            (
                Task::Enlist { left },
                DecisionKind::ChooseCard {
                    source,
                    purpose: crate::decision::CardPurpose::Enlist,
                    cards,
                },
            ) => {
                if let Some(Some(c)) = cards.get(option) {
                    self.enlist(source, *c);
                }
                self.tasks.push(Task::Enlist { left });
            }
            (
                Task::Exert { left },
                DecisionKind::Optional {
                    source,
                    kind: crate::decision::OptionalKind::Exert,
                },
            ) => {
                if option == 1 {
                    self.exert_attacker(source);
                }
                self.tasks.push(Task::Exert { left });
            }
            (
                Task::Untap { asked, mut keep },
                DecisionKind::Optional {
                    source,
                    kind: crate::decision::OptionalKind::KeepTapped,
                },
            ) => {
                if option == 1 {
                    keep.push(source);
                }
                self.tasks.push(Task::Untap { asked, keep });
            }
            (Task::Cleanup { .. }, DecisionKind::Discard { cards, .. }) => {
                let p = decision.player;
                self.move_object(cards[option], ZoneId::Graveyard(p), true);
                self.tasks.push(Task::Cleanup { discarded: false });
            }
            // CR 704.5w-x: a battle's new protector.
            (Task::Sba(t), DecisionKind::ChoosePlayer { source, players }) => {
                self.protectors.retain(|x| x.0 != source);
                self.protectors.push((source, players[option]));
                self.tasks.push(Task::Sba(t));
            }
            (Task::Sba(t), DecisionKind::LegendRule { candidates }) => {
                self.sba_answer(t, candidates[option]);
            }
            (Task::Sba(t), DecisionKind::CommanderZone { .. }) => {
                self.commander_offer_answer(option == 1);
                self.tasks.push(Task::Sba(t));
            }
            (Task::Draw(t), DecisionKind::CommanderZone { commander, .. }) => {
                self.commander_answer(commander, option == 1);
                self.tasks.push(Task::Draw(t));
            }
            (Task::Effect(t), kind) => self.effect_answer(t, kind, option),
            (Task::StackTriggers(t), DecisionKind::OrderTriggers { .. }) => {
                self.stack_triggers_answer(t, option);
            }
            (
                Task::Shortcut(t),
                kind
                @ (DecisionKind::ProposeShortcut { .. } | DecisionKind::RespondShortcut { .. }),
            ) => self.shortcut_answer(t, kind, option),
            (
                Task::Resolve,
                kind @ (DecisionKind::ChooseColor { .. }
                | DecisionKind::ChooseNumber { .. }
                | DecisionKind::ChooseCreatureType { .. }
                | DecisionKind::ChooseName { .. }
                | DecisionKind::ChoosePlayer { .. }),
            ) => {
                self.record_entering_choice(&kind, option);
                self.tasks.push(Task::Resolve);
            }
            (Task::Cipher { object }, DecisionKind::ChooseCard { cards, .. }) => {
                let Some(o) = self.obj(object).copied() else {
                    return;
                };
                match cards[option] {
                    Some(creature) => {
                        if let Some(new) = self.move_object(object, ZoneId::Exile, true) {
                            self.encoded.push((new, creature));
                        }
                    }
                    None => {
                        self.move_object(object, ZoneId::Graveyard(o.owner), true);
                    }
                }
            }
            (Task::Pregame { order, next }, DecisionKind::ChooseCard { cards, .. }) => {
                self.pregame_answer(order, next, cards[option]);
            }
            (Task::Draw(t), DecisionKind::ChooseReplacement { .. }) => {
                self.draw_task_answer(&t, option);
            }
            (task, kind) => unreachable!("decision {kind:?} answered for task {task:?}"),
        }
    }

    // ---- "as this enters, choose" (CR 614.12) ---------------------------------

    /// The choice `id` needs before it enters under `p`'s control, if its
    /// card has one and it hasn't been made.
    pub(crate) fn entering_question(
        &self,
        id: ObjectId,
        p: PlayerId,
    ) -> Option<(PlayerId, DecisionKind)> {
        let o = self.obj(id)?;
        // CR 310.11a: a Siege's controller chooses an opponent to protect it.
        if self.def(o.def).is(CardType::Battle)
            && !self.protectors.iter().any(|x| x.0 == id)
            && self.def(o.def).as_enters().is_none()
        {
            let players = self.siege_protector_options(p);
            if players.is_empty() {
                return None;
            }
            return Some((
                p,
                DecisionKind::ChoosePlayer {
                    source: id,
                    players,
                },
            ));
        }
        let (spec, store) = self.def(o.def).as_enters()?;
        if self.object_vars.iter().any(|v| v.0 == id && v.1 == store) {
            return None;
        }
        // CR 303.4g: an Aura with nothing to enchant doesn't enter, so it
        // makes no "as this enters" choice.
        if self.aura_hosts(id).is_some_and(|h| h.is_empty()) {
            return None;
        }
        let kind = match spec {
            // One of several named options, stored as its index (Greymond's
            // pairs of abilities).
            ir::ChoiceSpec::Named(names) => DecisionKind::ChooseCreatureType {
                source: id,
                types: names.clone(),
            },
            ir::ChoiceSpec::Color => DecisionKind::ChooseColor {
                source: id,
                colors: kiln_types::Color::ALL.to_vec(),
                colorless: false,
            },
            ir::ChoiceSpec::ColorOrColorless => DecisionKind::ChooseColor {
                source: id,
                colors: kiln_types::Color::ALL.to_vec(),
                colorless: true,
            },
            ir::ChoiceSpec::ColorOtherThan(l) => DecisionKind::ChooseColor {
                source: id,
                colors: kiln_types::Color::ALL
                    .iter()
                    .copied()
                    .filter(|c| !l.starts_with(c.letter()))
                    .collect(),
                colorless: false,
            },
            ir::ChoiceSpec::Number { min, max } => DecisionKind::ChooseNumber {
                source: id,
                min: *min,
                only: Vec::new(),
                max: *max,
            },
            // Rejected by support.rs.
            ir::ChoiceSpec::PlayerMostLife => DecisionKind::ChooseNumber {
                source: id,
                min: 0,
                only: Vec::new(),
                max: 0,
            },
            // Rejected by support.rs; no card pays life as it enters.
            ir::ChoiceSpec::LifeAmount => DecisionKind::ChooseNumber {
                source: id,
                min: 0,
                only: Vec::new(),
                max: 0,
            },
            ir::ChoiceSpec::CreatureType => {
                let types = self.pool.creature_types().to_vec();
                if types.is_empty() {
                    return None;
                }
                DecisionKind::ChooseCreatureType { source: id, types }
            }
            // CR 205.3i: one of the five basic land types (answered like a
            // creature type, by index).
            ir::ChoiceSpec::BasicLandType => DecisionKind::ChooseCreatureType {
                source: id,
                types: ir::BASIC_LAND_TYPES
                    .iter()
                    .map(|t| (*t).to_owned())
                    .collect(),
            },
            ir::ChoiceSpec::CardName => DecisionKind::ChooseName {
                source: id,
                names: self.nameable(),
            },
            ir::ChoiceSpec::NonlandCardName => DecisionKind::ChooseName {
                source: id,
                names: self.nameable_nonland(),
            },
            ir::ChoiceSpec::Opponent => return None,
        };
        Some((p, kind))
    }

    /// Opponents of `p` still in the game: who may protect `p`'s Siege
    /// (CR 310.11a).
    pub(crate) fn siege_protector_options(&self, p: PlayerId) -> Vec<PlayerId> {
        self.players
            .iter()
            .filter(|q| q.in_game() && q.id != p)
            .map(|q| q.id)
            .collect()
    }

    /// The creature `id` is paired with (CR 702.95b): both still creatures on
    /// the battlefield under one controller (CR 702.95e).
    pub(crate) fn partner(&self, id: ObjectId) -> Option<ObjectId> {
        if self.pairs.is_empty() {
            return None;
        }
        let other = self.pairs.iter().find_map(|&(a, b)| {
            if a == id {
                Some(b)
            } else if b == id {
                Some(a)
            } else {
                None
            }
        })?;
        // Printed types: this is read while the layers apply (a granted
        // ability's affected set), so it can't ask them.
        let ok = |x: ObjectId| {
            self.on_battlefield(x) && self.obj_def(x).is_some_and(|d| d.is(CardType::Creature))
        };
        let same = self.obj(id).map(|o| o.controller) == self.obj(other).map(|o| o.controller);
        (ok(id) && ok(other) && same).then_some(other)
    }

    /// A battle's protector (CR 310.8).
    pub(crate) fn protector(&self, battle: ObjectId) -> Option<PlayerId> {
        self.protectors.iter().find(|x| x.0 == battle).map(|x| x.1)
    }

    /// Records the answer to an [`Game::entering_question`].
    pub(crate) fn record_entering_choice(&mut self, kind: &DecisionKind, option: usize) {
        // CR 310.11a: a battle's protector.
        if let DecisionKind::ChoosePlayer { source, players } = kind {
            if let Some(&q) = players.get(option) {
                self.protectors.retain(|x| x.0 != *source);
                self.protectors.push((*source, q));
                self.log(Event::Chose {
                    player: self.obj(*source).map_or(PlayerId(0), |o| o.controller),
                    choice: format!("protector = {q}"),
                });
            }
            return;
        }
        let (id, value) = match kind {
            DecisionKind::ChooseColor { source, colors, .. } => (
                *source,
                colors.get(option).map_or(5, |c| {
                    kiln_types::Color::ALL
                        .iter()
                        .position(|x| x == c)
                        .map_or(0, |i| i as i64)
                }),
            ),
            k @ DecisionKind::ChooseNumber { source, .. } => (*source, k.number_at(option)),
            DecisionKind::ChooseCreatureType { source, .. } => {
                (*source, i64::try_from(option).unwrap_or(0))
            }
            // A card name: its definition, or -1 for "a name not in this game".
            DecisionKind::ChooseName { source, names } => (
                *source,
                names
                    .get(option)
                    .copied()
                    .flatten()
                    .map_or(-1, |d| i64::from(d.0)),
            ),
            _ => return,
        };
        let Some(store) = self
            .obj(id)
            .and_then(|o| self.def(o.def).as_enters())
            .map(|(_, s)| s.to_owned())
        else {
            return;
        };
        self.log(Event::Chose {
            player: self.obj(id).map_or(PlayerId(0), |o| o.controller),
            choice: format!("{store} = {value}"),
        });
        self.object_vars.push((id, store, value));
    }

    // ---- opening-hand actions (CR 103.6) -------------------------------------

    /// Cards in `p`'s hand whose opening-hand action `p` may take.
    fn pregame_candidates(&self, p: PlayerId) -> Vec<ObjectId> {
        self.player(p)
            .hand
            .iter()
            .copied()
            .filter(|id| !self.pregame_used.contains(id))
            .filter(|id| {
                self.obj_def(*id)
                    .and_then(|d| d.opening_hand())
                    .is_some_and(|(_, o)| !o.not_starting_player || p != self.starting_player)
            })
            .collect()
    }

    fn pregame_step(&mut self, order: SmallVec<[PlayerId; 8]>, next: usize) {
        let Some(&p) = order.get(next) else {
            return;
        };
        let candidates = self.pregame_candidates(p);
        if !self.in_game(p) || candidates.is_empty() {
            self.tasks.push(Task::Pregame {
                order,
                next: next + 1,
            });
            return;
        }
        let source = candidates[0];
        let cards = std::iter::once(None)
            .chain(candidates.into_iter().map(Some))
            .collect();
        self.tasks.push(Task::Pregame { order, next });
        // In any order, one at a time; stopping ends this player's actions.
        self.decide(
            p,
            DecisionKind::ChooseCard {
                source,
                purpose: crate::decision::CardPurpose::BeginOnBattlefield,
                cards,
            },
            "103.6",
        );
    }

    fn pregame_answer(
        &mut self,
        order: SmallVec<[PlayerId; 8]>,
        next: usize,
        card: Option<ObjectId>,
    ) {
        let Some(card) = card else {
            self.tasks.push(Task::Pregame {
                order,
                next: next + 1,
            });
            return;
        };
        let p = order[next];
        self.pregame_used.push(card);
        self.tasks.push(Task::Pregame { order, next });
        let Some((ability, def)) = self
            .obj(card)
            .and_then(|o| Some((self.def(o.def).opening_hand()?.0, o.def)))
        else {
            return;
        };
        let ctx =
            crate::effects::EffectCtx::new(crate::effects::AbilityRef { def, ability }, card, p);
        self.tasks
            .push(Task::Effect(Box::new(crate::effects::EffectTask::new(ctx))));
    }

    // ---- mulligans (CR 103.5) ---------------------------------------------

    fn mulligan_declare(
        &mut self,
        order: SmallVec<[PlayerId; 8]>,
        next: usize,
        takers: SmallVec<[PlayerId; 8]>,
    ) {
        if let Some(&p) = order.get(next) {
            // CR 103.5: a player can mulligan until their opening hand would be zero cards.
            let can = self.rules.starting_hand_size > self.bottom_count(self.player(p).mulligans);
            if !self.in_game(p) {
                // A player who conceded makes no more declarations.
                self.tasks.push(Task::MulliganDeclare {
                    order,
                    next: next + 1,
                    takers,
                });
            } else if can {
                let mulligans_taken = self.player(p).mulligans;
                self.tasks.push(Task::MulliganDeclare {
                    order,
                    next,
                    takers,
                });
                self.decide(p, DecisionKind::Mulligan { mulligans_taken }, "103.5");
            } else {
                self.player_mut(p).kept = true;
                self.tasks.push(Task::MulliganDeclare {
                    order,
                    next: next + 1,
                    takers,
                });
            }
            return;
        }
        if takers.is_empty() {
            return;
        }
        // All mulligans happen at the same time, then the round repeats.
        self.tasks.push(Task::MulliganRound);
        let mut bottoms = Vec::new();
        for &p in &takers {
            let hand = self.player(p).hand.clone();
            for c in hand {
                self.move_object(c, ZoneId::Library(p), true);
            }
            let mut lib = std::mem::take(&mut self.player_mut(p).library);
            self.rng.shuffle(&mut lib);
            self.player_mut(p).library = lib;
            self.forget_library(p);
            for _ in 0..self.rules.starting_hand_size {
                self.draw(p);
            }
            self.player_mut(p).mulligans += 1;
            let count = self.player(p).mulligans;
            self.log(Event::Mulligan { player: p, count });
            let k = self
                .bottom_count(count)
                .min(u32::try_from(self.player(p).hand.len()).unwrap_or(0));
            bottoms.push(Task::MulliganBottom {
                player: p,
                remaining: k,
            });
        }
        // Bottoming is sequenced in turn order (CR 101.4).
        for t in bottoms.into_iter().rev() {
            self.tasks.push(t);
        }
    }

    /// Cards to bottom after `mulligans` mulligans; the first is free in
    /// multiplayer (CR 103.5c).
    fn bottom_count(&self, mulligans: u32) -> u32 {
        if self.players.len() > 2 {
            mulligans.saturating_sub(1)
        } else {
            mulligans
        }
    }

    // ---- turns and steps ---------------------------------------------------

    fn begin_turn(&mut self) {
        // CR 500.7: the most recently created extra turn is taken first; one
        // for a player who has left the game is skipped (CR 800.4a).
        let mut extra = None;
        while let Some(x) = self.extra_turns.pop() {
            if self.in_game(x.player) {
                extra = Some(x);
                break;
            }
        }
        let next = if let Some(x) = &extra {
            x.player
        } else if self.turn.number == 0 {
            self.starting_player
        } else {
            self.next_in_game(self.turn.active)
        };
        let skip_untap = extra.as_ref().is_some_and(|x| x.skip_untap);
        // CR 615.12: "during that turn, damage can't be prevented".
        self.unpreventable = extra.as_ref().is_some_and(|x| x.unpreventable);
        if let Some(d) = extra.and_then(|x| x.at_end) {
            self.delayed.push(d);
        }
        if let Some(limit) = self.rules.turn_limit
            && self.turn.number >= limit
        {
            let turn = self.turn.number;
            self.end_game(GameResult::Aborted {
                reason: AbortReason::TurnLimit,
                turn,
            });
            return;
        }
        self.turn.number += 1;
        self.last_active = Some(self.turn.active);
        self.turn.active = next;
        // CR 614.10b: a skipped untap step doesn't happen at all.
        self.turn.step = if skip_untap {
            Step::Upkeep
        } else {
            Step::Untap
        };
        self.turn.priority = None;
        self.turn.passes = 0;
        self.turn.extra_cleanup = false;
        let number = self.turn.number;
        if self.pool.tracks_echo() {
            let before = self.player(next).last_turn;
            self.prev_turns.retain(|x| x.0 != next);
            let i = self.prev_turns.partition_point(|x| x.0 < next);
            self.prev_turns.insert(i, (next, before));
        }
        self.player_mut(next).last_turn = number;
        self.life_lost_turn.clear();
        self.combats_ended = 0;
        self.gained_life_turn.clear();
        self.must_attack_combat.clear();
        self.cant_sacrifice.clear();
        // "Until your next turn" effects end as that turn begins (CR 611.2b).
        if !self.temp_reductions.is_empty() {
            self.temp_reductions.retain(|x| x.0 != next);
        }
        if !self.temp_increases.is_empty() {
            self.temp_increases.retain(|x| x.0 != next);
        }
        if !self.detained.is_empty() {
            self.detained.retain(|x| x.0 != next);
        }
        self.player_mut(next).turns_taken += 1;
        for p in &mut self.players {
            p.lands_played = 0;
        }
        self.activated_this_turn.clear();
        self.entered_this_turn.clear();
        self.tapped_this_turn.clear();
        self.attacked_this_turn.clear();
        self.attackers_this_turn.clear();
        self.tokens_created_this_turn.clear();
        self.damaged_by.clear();
        self.triggered_this_turn.clear();
        self.resolved_this_turn.clear();
        self.convoked.clear();
        self.done_this_turn.clear();
        self.mana_spent.clear();
        self.mana_spent_types.clear();
        self.kept_mana.clear();
        self.keep_unspent.clear();
        self.drew_in_draw_step = false;
        // "last turn" for the turn beginning (werewolves).
        let mut last: Vec<(PlayerId, u32)> = Vec::new();
        for r in &self.cast_this_turn {
            match last.iter_mut().find(|(p, _)| *p == r.player) {
                Some((_, n)) => *n += 1,
                None => last.push((r.player, 1)),
            }
        }
        last.sort_unstable();
        self.cast_last_turn = last;
        self.cast_this_turn.clear();
        self.sacrificed_this_turn.clear();
        self.died_this_turn.clear();
        self.drawn_this_turn.clear();
        self.combat_damaged = 0;
        self.damaged = 0;
        self.combat_damage_by.clear();
        self.prowl_damage.clear();
        self.left_counters.clear();
        self.extra_combats = 0;
        self.extra_main_combats = 0;
        self.regular_combat_pending = false;
        self.must_attack.clear();
        self.must_attack_any.clear();
        self.exile_if_dies.clear();
        // CR 701.15a: goading lasts until the goader's next turn; creatures
        // that left the battlefield are new objects (CR 400.7).
        if !self.goaded.is_empty() {
            let battlefield = &self.battlefield;
            self.goaded
                .retain(|(id, by)| *by != next && battlefield.contains(id));
        }
        // CR 723.1: control of a player lasts their whole turn and ends as
        // the next turn begins; a pending effect applies to the next turn
        // the affected player actually takes (723.1b).
        self.controlled = None;
        if let Some(i) = self.player_control.iter().position(|(t, _)| *t == next) {
            self.controlled = Some(self.player_control.remove(i));
        }
        // "After that turn, that player takes an extra turn" (CR 500.7).
        if let Some(i) = self.extra_after_control.iter().position(|q| *q == next) {
            self.extra_after_control.remove(i);
            self.extra_turns.push(crate::state::ExtraTurn {
                player: next,
                at_end: None,
                skip_untap: false,
                unpreventable: false,
            });
        }
        self.log(Event::TurnBegan {
            number,
            active: next,
        });
        self.tasks.push(Task::BeginStep);
    }

    /// CR 502.3: the active player determines which permanents untap
    /// ("you may choose not to untap"), then they all untap at once.
    pub(crate) fn untap_step(
        &mut self,
        mut asked: SmallVec<[ObjectId; 2]>,
        keep: SmallVec<[ObjectId; 2]>,
    ) {
        let active = self.turn.active;
        let exempt = self.untap_exempt();
        let ask = self.pool.has_rule_statics().then(|| {
            self.active_rule_statics().iter().find_map(|(s, _, e)| {
                (matches!(
                    e,
                    kiln_cards::ir::StaticEffect::Rule(
                        kiln_cards::ir::RuleMod::MayChooseNotToUntap
                    )
                ) && !asked.contains(s)
                    && !exempt.contains(s)
                    && self
                        .obj(*s)
                        .is_some_and(|o| o.tapped && o.controller == active))
                .then_some(*s)
            })
        });
        if let Some(Some(c)) = ask {
            asked.push(c);
            self.tasks.push(Task::Untap { asked, keep });
            self.decide(
                active,
                DecisionKind::Optional {
                    source: c,
                    kind: crate::decision::OptionalKind::KeepTapped,
                },
                "502.3",
            );
            return;
        }
        {
            let mut exempt = self.untap_exempt();
            exempt.extend(keep.iter().copied());
            // Seedborn Muse: other players untap theirs too; "doesn't
            // untap during your untap step" doesn't stop that.
            let others: SmallVec<[PlayerId; 4]> = self
                .turn_order_from(active)
                .into_iter()
                .filter(|p| {
                    *p != active
                        && self.player_has_rule(
                            *p,
                            kiln_cards::ir::PlayerRuleKind::UntapDuringOthersUntapSteps,
                        )
                })
                .collect();
            // "Untap all artifacts you control during each other player's
            // untap step": each such static of a non-active player.
            let partial: SmallVec<[(ObjectId, PlayerId, kiln_cards::ir::ObjectFilter); 2]> =
                if self.pool.has_rule_statics() {
                    self.active_rule_statics()
                        .into_iter()
                        .filter_map(|(s, controller, e)| match e {
                            kiln_cards::ir::StaticEffect::Rule(
                                kiln_cards::ir::RuleMod::UntapDuringOthersUntap(f),
                            ) if controller != active => Some((s, controller, f.clone())),
                            _ => None,
                        })
                        .collect()
                } else {
                    SmallVec::new()
                };
            let ids: Vec<ObjectId> = self
                .battlefield
                .iter()
                .copied()
                .filter(|id| {
                    self.obj(*id).is_some_and(|o| {
                        o.tapped
                            && ((o.controller == active && !exempt.contains(id))
                                || others.contains(&o.controller)
                                || partial.iter().any(|(s, controller, f)| {
                                    o.controller == *controller
                                        && self.matches_filter(*id, f, *controller, Some(*s))
                                }))
                    })
                })
                .collect();
            for id in ids {
                // CR 122.1d: a stun counter is removed instead.
                if self.stunned(id) {
                    continue;
                }
                if let Some(o) = self.objects.get_mut(id) {
                    o.tapped = false;
                }
                self.log(Event::Untapped { object: id });
            }
            // CR 502.3: "its controller's next untap step" has passed.
            if !self.skip_untap.is_empty() {
                let objects = &self.objects;
                self.skip_untap
                    .retain(|id| objects.get(*id).is_none_or(|o| o.controller != active));
            }
            self.bump_state_statics();
        }
    }

    fn active_in_game(&self) -> bool {
        self.in_game(self.turn.active)
    }

    fn begin_step(&mut self) {
        // Static conditions like "during your turn" may change.
        self.bump_layers();
        let step = self.turn.step;
        self.turn.priority = None;
        self.turn.passes = 0;
        self.log(Event::StepBegan { step });
        let active = self.turn.active;
        match step {
            Step::Untap => {
                // "Until your next turn" effects end as the turn begins (CR 611.2a).
                self.player_rules.retain(|(_, _, until)| *until != active);
                // CR 502.1: phased-in permanents with phasing the active player
                // controls phase out, and phased-out ones phase in, at once.
                let phasing: SmallVec<[ObjectId; 2]> = self
                    .battlefield
                    .iter()
                    .copied()
                    .filter(|id| {
                        self.obj(*id).is_some_and(|o| o.controller == active)
                            && self.has_keyword_ability(*id, &kiln_cards::ir::Keyword::Phasing)
                    })
                    .collect();
                self.phase_in(active);
                for id in phasing {
                    self.phase_out(id);
                }
                if self.pool.has_day_night() {
                    self.day_night_check();
                }
                // CR 502.3: untap all permanents the active player controls. No priority (CR 117.3a).
                self.tasks.push(Task::EndStep);
                if self.active_in_game() {
                    self.tasks.push(Task::Untap {
                        asked: SmallVec::new(),
                        keep: SmallVec::new(),
                    });
                }
            }
            Step::Draw => {
                // CR 103.8a: in a two-player game the starting player skips their first draw.
                let skip = self.players.len() == 2
                    && self.turn.number == 1
                    && active == self.starting_player;
                self.tasks.push(Task::Priority { checked: false });
                // Teferi's emblem: each such opponent draws after the active
                // player (tasks run last-in first-out).
                let extra: SmallVec<[PlayerId; 4]> = self
                    .turn_order_from(active)
                    .into_iter()
                    .filter(|p| {
                        *p != active
                            && self.in_game(*p)
                            && self.player_has_rule(
                                *p,
                                kiln_cards::ir::PlayerRuleKind::DrawDuringOpponentsDrawSteps,
                            )
                    })
                    .collect();
                for p in extra.into_iter().rev() {
                    self.tasks.push(Task::Draw(crate::replacement::DrawTask {
                        player: p,
                        applied: SmallVec::new(),
                    }));
                }
                if self.active_in_game() && !skip {
                    if self.pool.has_replacements() || self.draw_question(active).is_some() {
                        self.tasks.push(Task::Draw(crate::replacement::DrawTask {
                            player: active,
                            applied: SmallVec::new(),
                        }));
                    } else {
                        self.draw(active);
                    }
                }
            }
            Step::BeginCombat => {
                self.combat = Some(Combat::default());
                self.tasks.push(Task::Priority { checked: false });
            }
            Step::DeclareAttackers => {
                self.tasks.push(Task::Priority { checked: false });
                self.tasks.push(Task::DeclareAttackers(self.attack_task()));
            }
            Step::DeclareBlockers => {
                self.tasks.push(Task::Priority { checked: false });
                self.tasks.push(Task::DeclareBlockers(self.block_task()));
            }
            Step::FirstStrikeDamage | Step::CombatDamage => {
                self.tasks.push(Task::Priority { checked: false });
                let t = self.damage_task(step == Step::FirstStrikeDamage);
                self.tasks.push(Task::CombatDamage(t));
            }
            Step::Cleanup => self.tasks.push(Task::Cleanup { discarded: false }),
            Step::PrecombatMain => {
                // CR 714.3c: a lore counter on each of the active player's Sagas.
                let sagas: SmallVec<[ObjectId; 2]> = self
                    .battlefield
                    .iter()
                    .copied()
                    .filter(|id| {
                        self.obj(*id).is_some_and(|o| o.controller == active)
                            && self.chars(*id).is_some_and(|c| {
                                c.type_line().has_subtype("Saga")
                                    && self.def(c.def_id()).final_chapter().is_some()
                            })
                    })
                    .collect();
                for id in sagas {
                    self.add_counters(id, kiln_cards::ir::CounterKind::Lore, 1);
                }
                self.tasks.push(Task::Priority { checked: false });
            }
            Step::End => {
                // "until your next end step" ends as it begins (CR 513.1).
                self.cast_permissions
                    .retain(|x| !(x.until_end_step && x.player == active));
                self.tasks.push(Task::Priority { checked: false });
            }
            Step::Upkeep => {
                // "until the beginning of your next upkeep" ends as it begins.
                if self.cast_permissions.iter().any(|x| x.until_upkeep) {
                    self.cast_permissions
                        .retain(|x| !(x.until_upkeep && x.player == active));
                }
                self.tasks.push(Task::Priority { checked: false });
            }
            Step::EndCombat | Step::PostcombatMain => {
                self.tasks.push(Task::Priority { checked: false });
            }
        }
    }

    /// CR 500.5: as a step ends, mana pools empty; then the next step begins.
    fn end_step(&mut self) {
        let keep = self.keep_unspent.clone();
        for p in &mut self.players {
            let before = p.pool.0;
            // Mana an effect keeps until end of turn stays, spent last.
            let kept = self
                .kept_mana
                .iter_mut()
                .find(|(q, _)| *q == p.id)
                .map(|(_, k)| k);
            match kept {
                Some(k) => {
                    for (i, n) in k.iter_mut().enumerate() {
                        *n = (*n).min(p.pool.0[i]);
                        p.pool.0[i] = *n;
                    }
                }
                None => p.pool.clear(),
            }
            for (_, m) in keep.iter().filter(|(q, _)| *q == p.id) {
                p.pool.0[m.index()] = before[m.index()];
            }
        }
        // Artifact mana kept (Birgi) is at most what stays in the pool.
        if !self.artifact_mana.is_empty() {
            let pools: Vec<(PlayerId, [u32; 6])> =
                self.players.iter().map(|p| (p.id, p.pool.0)).collect();
            for (q, art) in &mut self.artifact_mana {
                if let Some((_, pool)) = pools.iter().find(|(x, _)| x == q) {
                    for i in 0..6 {
                        art[i] = art[i].min(pool[i]);
                    }
                }
            }
            self.artifact_mana.retain(|(_, a)| a.iter().any(|n| *n > 0));
        }
        self.restricted.clear();
        let next = match self.turn.step {
            Step::Untap => Step::Upkeep,
            // CR 614.10: "skip your draw step".
            Step::Upkeep if self.skips_step(self.turn.active, Step::Draw) => Step::PrecombatMain,
            Step::Upkeep => Step::Draw,
            Step::Draw => Step::PrecombatMain,
            // CR 500.8: an additional combat phase (and main phase) after
            // this main phase; after the precombat main phase the regular
            // combat phase still follows the additional main phase.
            Step::PrecombatMain => {
                if self.extra_main_combats > 0 {
                    self.extra_main_combats -= 1;
                    self.regular_combat_pending = true;
                }
                Step::BeginCombat
            }
            Step::BeginCombat => Step::DeclareAttackers,
            Step::DeclareAttackers => {
                // CR 508.8: no attackers → skip declare blockers and combat damage.
                if self
                    .combat
                    .as_ref()
                    .is_some_and(|c| !c.attackers.is_empty())
                {
                    Step::DeclareBlockers
                } else {
                    Step::EndCombat
                }
            }
            Step::DeclareBlockers => {
                // CR 510.4: a first-strike damage step happens if any attacker or blocker has first or double strike.
                if self.any_first_striker() {
                    Step::FirstStrikeDamage
                } else {
                    Step::CombatDamage
                }
            }
            Step::FirstStrikeDamage => Step::CombatDamage,
            Step::CombatDamage => Step::EndCombat,
            Step::EndCombat => {
                // CR 511.3: creatures stop attacking and blocking as combat ends.
                self.combat = None;
                self.must_attack_combat.clear();
                let ended = std::mem::take(&mut self.must_block_combat);
                self.must_block_pairs.retain(|p| !ended.contains(p));
                if self.pool.tracks_combats() {
                    self.combats_ended = self.combats_ended.saturating_add(1);
                }
                self.bump_state_statics();
                self.bump_state_statics();
                self.left_blocks.clear();
                // CR 500.8: an additional combat phase directly after this one.
                if self.extra_combats > 0 {
                    self.extra_combats -= 1;
                    Step::BeginCombat
                } else {
                    Step::PostcombatMain
                }
            }
            // CR 505.1a: a main phase after a combat phase is a postcombat
            // main phase.
            Step::PostcombatMain if self.extra_main_combats > 0 => {
                self.extra_main_combats -= 1;
                Step::BeginCombat
            }
            Step::PostcombatMain if self.regular_combat_pending => {
                self.regular_combat_pending = false;
                Step::BeginCombat
            }
            Step::PostcombatMain => Step::End,
            Step::End => Step::Cleanup,
            Step::Cleanup => {
                if self.turn.extra_cleanup {
                    self.turn.extra_cleanup = false;
                    Step::Cleanup
                } else {
                    self.tasks.push(Task::BeginTurn);
                    return;
                }
            }
        };
        self.turn.step = next;
        self.tasks.push(Task::BeginStep);
    }

    /// CR 724.1: an effect ends the turn (Sundial of the Infinite). Called
    /// while that effect resolves; the rest of the turn's procedure is replaced.
    pub(crate) fn end_the_turn(&mut self) {
        // 724.1a: abilities waiting to go on the stack cease to exist.
        self.pending_triggers.clear();
        // 724.1b: exile every object on the stack, including the one resolving.
        let items = std::mem::take(&mut self.stack);
        for item in items.iter().rev() {
            if item.is_spell()
                && self
                    .obj(item.object)
                    .is_some_and(|o| o.zone == ZoneId::Stack)
            {
                self.move_object(item.object, ZoneId::Exile, true);
            }
        }
        // 724.1d: the step ends (mana empties, CR 500.5) and the game skips
        // straight to cleanup; creatures leave combat. No player gets priority.
        self.tasks.clear();
        self.combat = None;
        self.bump_state_statics();
        self.left_blocks.clear();
        self.extra_combats = 0;
        self.extra_main_combats = 0;
        self.regular_combat_pending = false;
        for p in &mut self.players {
            p.pool.clear();
        }
        self.artifact_mana.clear();
        self.restricted.clear();
        self.turn.step = Step::Cleanup;
        self.tasks.push(Task::BeginStep);
        // 724.1c: state-based actions, with no triggers put on the stack.
        self.tasks.push(Task::Sba(crate::sba::SbaTask::default()));
    }

    /// CR 514: cleanup.
    fn cleanup(&mut self, discarded: bool) {
        let active = self.turn.active;
        let no_maximum =
            self.player_has_rule(active, kiln_cards::ir::PlayerRuleKind::NoMaximumHandSize);
        if !discarded && !no_maximum && self.active_in_game() {
            // CR 514.1: discard down to maximum hand size, one card at a time (D1).
            let hand = self.player(active).hand.clone();
            let excess = u32::try_from(hand.len())
                .unwrap_or(0)
                .saturating_sub(self.max_hand_size(active));
            if excess > 0 {
                self.tasks.push(Task::Cleanup { discarded: false });
                self.decide(
                    active,
                    DecisionKind::Discard {
                        remaining: excess,
                        cards: hand,
                    },
                    "514.1",
                );
                return;
            }
        }
        // CR 514.2: damage wears off and "until end of turn" effects end.
        for id in self.battlefield.clone() {
            if let Some(o) = self.objects.get_mut(id) {
                o.damage = 0;
            }
        }
        self.end_turn_effects();
        // CR 701.19a: unused regeneration shields end with the turn.
        self.regen_shields.clear();
        // CR 514.2: "this turn" prevention ends, and "this turn" delayed
        // triggers (CR 603.7b).
        self.prevention.clear();
        self.delayed.retain(|d| {
            !matches!(
                d.trigger,
                kiln_cards::ir::Trigger::ThisTurn(_) | kiln_cards::ir::Trigger::NextThisTurn(_)
            )
        });
        self.prune_attachments();
        self.prune_links();
        // CR 514.3a: if SBAs would be performed, they are, then players get priority and another cleanup follows.
        // CR 514.3a: also when abilities have triggered during cleanup.
        if self.sba_pending() || !self.pending_triggers.is_empty() {
            self.turn.extra_cleanup = true;
            self.tasks.push(Task::EndStep);
            self.tasks.push(Task::Priority { checked: false });
        } else {
            self.tasks.push(Task::EndStep);
        }
    }

    // ---- priority (CR 117) -------------------------------------------------

    fn priority(&mut self, checked: bool) {
        if !checked {
            // CR 117.5: SBAs (repeatedly), then triggered abilities go on the
            // stack (CR 603.3), before anyone gets priority.
            self.tasks.push(Task::Priority { checked: true });
            if self.pool.has_triggers() {
                self.tasks.push(Task::StackTriggers(
                    crate::triggers::StackTriggersTask::new(),
                ));
            }
            self.tasks.push(Task::Sba(crate::sba::SbaTask::default()));
            return;
        }
        let holder = match self.turn.priority {
            Some(p) if self.in_game(p) => p,
            Some(p) => self.next_in_game(p),
            // CR 117.3a / 800.4j: the active player, or the next player if they left.
            None => {
                if self.active_in_game() {
                    self.turn.active
                } else {
                    self.next_in_game(self.turn.active)
                }
            }
        };
        self.turn.priority = Some(holder);
        // CR 732: a repeated state is a loop; offer or apply a shortcut first.
        if let Some(t) = self.loop_check(holder) {
            self.tasks.push(Task::Priority { checked: true });
            self.shortcut_step(t);
            return;
        }
        let actions = self.priority_actions(holder);
        self.tasks.push(Task::Priority { checked: true });
        self.clear_commander_answers();
        self.decide(holder, DecisionKind::Priority { actions }, "117.1");
    }

    /// The top card of `p`'s library if `p` may look at it and play it
    /// (Bolas's Citadel).
    pub(crate) fn top_card_visible(&self, p: PlayerId) -> Option<ObjectId> {
        if !self.pool.has_rule_statics() {
            return None;
        }
        let sees = self.active_rule_statics().iter().any(|(_, controller, e)| {
            *controller == p
                && matches!(
                    e,
                    ir::StaticEffect::Rule(
                        ir::RuleMod::PlayFromTopPayingLife
                            | ir::RuleMod::PlayFromTop { .. }
                            | ir::RuleMod::LookAtTop
                            | ir::RuleMod::TopRevealed
                    )
                )
        });
        sees.then(|| self.player(p).library.last().copied())
            .flatten()
    }

    /// The top card of `p`'s library if `p` plays with it revealed (Oracle of
    /// Mul Daya): every player sees it (CR 400.2).
    pub(crate) fn top_card_revealed(&self, p: PlayerId) -> Option<ObjectId> {
        if !self.pool.has_rule_statics() {
            return None;
        }
        self.active_rule_statics()
            .iter()
            .any(|(_, controller, e)| {
                *controller == p && matches!(e, ir::StaticEffect::Rule(ir::RuleMod::TopRevealed))
            })
            .then(|| self.player(p).library.last().copied())
            .flatten()
    }

    /// How `p` may play card `id` from the top of their library: paying life
    /// (Bolas's Citadel) and/or its usual costs (Glarb; CR 601.3, 305.1).
    pub(crate) fn top_play_modes(&self, p: PlayerId, id: ObjectId) -> (bool, bool) {
        if !self.pool.has_rule_statics() {
            return (false, false);
        }
        let Some(def) = self.obj_def(id) else {
            return (false, false);
        };
        let land = def.is(CardType::Land);
        let mv = def.mana_value();
        let mut life = false;
        let mut normal = false;
        for (_, controller, e) in self.active_rule_statics() {
            if controller != p {
                continue;
            }
            match e {
                ir::StaticEffect::Rule(ir::RuleMod::PlayFromTopPayingLife) => life = true,
                ir::StaticEffect::Rule(ir::RuleMod::PlayFromTop {
                    spells_min_mana_value,
                    lands_only,
                    spell_types,
                    no_lands,
                }) if (land && !no_lands)
                    || (!land
                        && !lands_only
                        && spells_min_mana_value.is_none_or(|n| mv >= n)
                        && (spell_types.is_empty()
                            || spell_types.iter().any(|t| {
                                CardType::ALL
                                    .iter()
                                    .any(|ct| ct.word().eq_ignore_ascii_case(t) && def.is(*ct))
                            }))) =>
                {
                    normal = true;
                }
                _ => {}
            }
        }
        (life, normal)
    }

    /// CR 305.1: `p` plays land `id` (its face already chosen).
    pub(crate) fn play_land(&mut self, p: PlayerId, id: ObjectId) {
        self.player_mut(p).lands_played += 1;
        let from = self
            .obj(id)
            .map(|o| o.zone)
            .filter(|z| !matches!(z, ZoneId::Hand(_)));
        // CR 614.1a, 614.12: an "as this enters" choice replaces the
        // move (shock lands); the replacement's effect puts it there.
        if self.replace_entering(id, p, &[]) {
            self.log(Event::LandPlayed {
                player: p,
                object: id,
                from,
            });
        } else if let Some(new) = self.move_object(id, ZoneId::Battlefield, true) {
            // The player who plays it controls it (it may be another's card).
            self.set_controller(new, p);
            self.log(Event::LandPlayed {
                player: p,
                object: new,
                from,
            });
        }
    }

    /// The faces of card `id` that are lands (front first; CR 712.12).
    pub(crate) fn land_faces(&self, id: ObjectId) -> Vec<DefId> {
        let Some(front) = self.obj(id).map(|o| o.def) else {
            return Vec::new();
        };
        let back = self.def(front).back.filter(|_| !self.def(front).nonmodal);
        std::iter::once(front)
            .chain(back)
            .filter(|d| self.def(*d).is(CardType::Land))
            .collect()
    }

    /// Whether some face of card `id` is a land.
    pub(crate) fn has_land_face(&self, id: ObjectId) -> bool {
        !self.land_faces(id).is_empty()
    }

    /// The faces of card `id` that `p` can cast now (front first; CR 712.11).
    pub(crate) fn castable_faces(
        &self,
        p: PlayerId,
        id: ObjectId,
        sorcery_timing: bool,
    ) -> Vec<DefId> {
        let Some(front) = self.obj(id).map(|o| o.def) else {
            return Vec::new();
        };
        let mut faces = Vec::new();
        // CR 709.3: a split card's halves, each judged as that half; CR
        // 702.102a: with fuse, both halves at once from its owner's hand.
        if let Some(halves) = self.def(front).split {
            let fused = self.def(front).fused.filter(|_| {
                self.obj(id)
                    .is_some_and(|o| matches!(o.zone, ZoneId::Hand(_)))
            });
            for half in halves.into_iter().chain(fused) {
                let mut g = self.clone();
                if let Some(o) = g.objects.get_mut(id) {
                    o.def = half;
                }
                g.bump_layers();
                if g.can_cast(p, id, sorcery_timing) {
                    faces.push(half);
                }
            }
            return faces;
        }
        if !self.def(front).is(CardType::Land) && self.can_cast(p, id, sorcery_timing) {
            faces.push(front);
        }
        // The back face is judged as that face throughout (cost increases,
        // cast restrictions, layers): on a copy of the game where the card is it.
        // A nonmodal card is cast front face up (CR 712.11).
        // CR 715.3d: an adventurer exiled by its Adventure is cast normally.
        let exiled_adventurer =
            self.def(front).adventure && self.obj(id).is_some_and(|o| o.zone == ZoneId::Exile);
        // CR 722.3: a prepare spell is cast only as the copy a prepared
        // permanent makes.
        if let Some(back) = self.def(front).back
            && !self.def(front).nonmodal
            && !self.def(front).prepare
            && !exiled_adventurer
            && !self.def(back).is(CardType::Land)
        {
            let mut g = self.clone();
            if let Some(o) = g.objects.get_mut(id) {
                o.def = back;
            }
            g.bump_layers();
            if g.can_cast(p, id, sorcery_timing) {
                faces.push(back);
            }
        }
        faces
    }

    /// Whether `id` is detained (CR 701.35a).
    pub(crate) fn is_detained(&self, id: ObjectId) -> bool {
        self.detained.iter().any(|(_, o)| *o == id)
    }

    /// The cast permissions usable now: not those for after this turn
    /// (warp, CR 702.185a).
    pub(crate) fn live_permissions(&self) -> impl Iterator<Item = &crate::state::Permission> {
        let turn = self.turn.number;
        self.cast_permissions
            .iter()
            .filter(move |x| x.after_turn.is_none_or(|t| turn > t))
            .filter(move |x| {
                x.cond
                    .is_none_or(|i| self.permission_condition_met(i, x.player))
            })
    }

    /// Whether `p` controls a permanent matching conditional permission
    /// filter `i` ("if you control a Wizard").
    fn permission_condition_met(&self, i: u16, p: PlayerId) -> bool {
        self.permission_filters
            .get(usize::from(i))
            .is_some_and(|f| {
                self.battlefield
                    .iter()
                    .any(|id| self.matches_filter(*id, f, p, None))
            })
    }

    /// Whether `p` may cast card `id` by an effect's permission, including
    /// "you may cast spells from your graveyard" (Yawgmoth's Will).
    pub(crate) fn cast_permitted(&self, id: ObjectId, p: PlayerId) -> bool {
        self.live_permissions()
            .any(|x| x.card == id && x.player == p)
            || (self.obj(id).is_some_and(|o| o.zone == ZoneId::Graveyard(p))
                && (self.has_player_rule(p, ir::PlayerRuleKind::PlayFromGraveyard)
                    // "You may cast this card from your graveyard" (CR 601.3).
                    || self
                        .obj_def(id)
                        .is_some_and(crate::card::CardDef::castable_from_graveyard)))
    }

    /// Whether `p` may play land card `id` by an effect's permission ("you
    /// may play that card"; a permission to cast doesn't cover lands, CR 305.1).
    pub(crate) fn play_permitted(&self, id: ObjectId, p: PlayerId) -> bool {
        self.live_permissions()
            .any(|x| x.card == id && x.player == p && x.lands)
            || (self.obj(id).is_some_and(|o| o.zone == ZoneId::Graveyard(p))
                && (self.has_player_rule(p, ir::PlayerRuleKind::PlayFromGraveyard)
                    || self.player_has_rule(p, ir::PlayerRuleKind::PlayLandsFromGraveyard)))
    }

    /// Whether a permission lets mana of any type pay for `id` (Mnemonic Betrayal).
    pub(crate) fn any_mana_permitted(&self, id: ObjectId, p: PlayerId) -> bool {
        self.live_permissions()
            .any(|x| x.card == id && x.player == p && x.any_mana)
    }

    /// How many times `id`'s squad cost was paid (CR 702.157a).
    pub(crate) fn squad_count(&self, id: ObjectId) -> u32 {
        self.squad_paid
            .iter()
            .find(|x| x.0 == id)
            .map_or(0, |x| x.1)
    }

    /// Records that `source` dealt damage to creature `id` this turn (CR 120.1).
    fn note_damaged_by(&mut self, source: ObjectId, id: ObjectId) {
        if self.pool.tracks_damaged_by()
            && self.is_creature(id)
            && !self.damaged_by.contains(&(source, id))
        {
            self.damaged_by.push((source, id));
        }
    }

    /// CR 702.138a: the extra cost of casting card `id` from `p`'s graveyard
    /// with escape granted by a permanent `p` controls (Underworld Breach).
    pub(crate) fn escape_cost(&self, id: ObjectId, p: PlayerId) -> Option<Vec<ir::CostPart>> {
        let o = self.obj(id)?;
        if o.zone != ZoneId::Graveyard(p) || !self.pool.has_rule_statics() {
            return None;
        }
        self.active_rule_statics()
            .into_iter()
            .find_map(|(source, controller, e)| match e {
                ir::StaticEffect::GrantEscape {
                    affected,
                    extra_cost,
                } if controller == p && self.matches_filter(id, affected, p, Some(source)) => {
                    Some(extra_cost.clone())
                }
                _ => None,
            })
    }

    /// CR 702.81a: whether a permanent `p` controls gives card `id` in `p`'s
    /// graveyard retrace (Six). A card being cast from there is already on
    /// the stack (CR 601.2a), so there its zone isn't checked.
    pub(crate) fn retrace_granted(&self, id: ObjectId, p: PlayerId) -> bool {
        let Some(o) = self.obj(id) else { return false };
        let on_stack = o.zone == ZoneId::Stack;
        if !(o.zone == ZoneId::Graveyard(p) || on_stack) || !self.pool.has_rule_statics() {
            return false;
        }
        self.active_rule_statics()
            .into_iter()
            .any(|(source, controller, e)| match e {
                ir::StaticEffect::GrantRetrace { affected } if controller == p => {
                    let mut f = affected.clone();
                    if on_stack {
                        f.zone = None;
                    }
                    self.matches_filter(id, &f, p, Some(source))
                }
                _ => false,
            })
    }

    /// CR 702.76a: the prowl cost a permanent `p` controls grants card `id`,
    /// if a player was dealt combat damage this turn by a source `p`
    /// controlled that had any of the card's creature types.
    pub(crate) fn prowl_cost(&self, id: ObjectId, p: PlayerId) -> Option<Vec<ir::CostPart>> {
        if self.prowl_damage.is_empty() || !self.pool.has_rule_statics() {
            return None;
        }
        let types = self.subtypes(id);
        if !self
            .prowl_damage
            .iter()
            .any(|(q, t)| *q == p && types.contains(t))
        {
            return None;
        }
        self.active_rule_statics()
            .into_iter()
            .find_map(|(source, controller, e)| match e {
                ir::StaticEffect::GrantProwl { affected, cost }
                    if controller == p && self.matches_filter(id, affected, p, Some(source)) =>
                {
                    Some(cost.clone())
                }
                _ => None,
            })
    }

    /// CR 702.61a: a spell with split second is on the stack.
    pub(crate) fn split_second_on_stack(&self) -> bool {
        // Samut: its controller's instant and sorcery spells have split second.
        let granted: SmallVec<[PlayerId; 2]> = if self.pool.has_rule_statics() {
            self.active_rule_statics()
                .iter()
                .filter(|(_, _, e)| {
                    matches!(
                        e,
                        ir::StaticEffect::Rule(ir::RuleMod::InstantsSorceriesSplitSecond)
                    )
                })
                .map(|(_, controller, _)| *controller)
                .collect()
        } else {
            SmallVec::new()
        };
        // Shadow the Hedgehog: its controller's spells paid with artifact mana.
        let chaos: SmallVec<[PlayerId; 2]> =
            if self.pool.has_rule_statics() && !self.artifact_spells.is_empty() {
                self.active_rule_statics()
                    .iter()
                    .filter(|(_, _, e)| {
                        matches!(
                            e,
                            ir::StaticEffect::Rule(ir::RuleMod::SplitSecondIfArtifactMana)
                        )
                    })
                    .map(|(_, controller, _)| *controller)
                    .collect()
            } else {
                SmallVec::new()
            };
        self.stack.iter().any(|s| {
            s.is_spell()
                && (self.obj_def(s.object).is_some_and(|d| {
                    d.abilities
                        .contains(&ir::Ability::Keyword(ir::Keyword::SplitSecond))
                        || (granted.contains(&s.controller)
                            && (d.is(CardType::Instant) || d.is(CardType::Sorcery)))
                }) || (chaos.contains(&s.controller)
                    && self.artifact_spells.contains(&s.object)))
        })
    }

    /// Every action `p` may take now (CR 117.1). Index 0 is pass. Public for
    /// benchmarks and judge tools; the pending decision already carries this list.
    pub fn priority_actions(&self, p: PlayerId) -> Vec<Action> {
        let mut actions = vec![Action::Pass];
        // CR 702.61a: under split second only mana abilities (and special
        // actions) remain.
        if self.split_second_on_stack() {
            for &id in &self.battlefield {
                if self.obj(id).is_none_or(|o| o.controller != p) {
                    continue;
                }
                for i in 0..self.mana_ability_count(id) {
                    let ability = u8::try_from(i).unwrap_or(0);
                    if self.can_activate_mana(p, id, ability) {
                        actions.push(Action::ActivateMana {
                            source: id,
                            ability,
                        });
                    }
                }
            }
            return actions;
        }
        let sorcery_timing =
            self.turn.active == p && self.turn.step.is_main() && self.stack.is_empty();
        for &id in &self.player(p).hand {
            let Some(def) = self.obj_def(id) else {
                continue;
            };
            // CR 305.1, 305.2: once per turn, main phase, empty stack; a
            // double-faced card may be played by a land face (CR 712.12).
            if self.has_land_face(id)
                && sorcery_timing
                && self.player(p).lands_played < self.land_plays(p)
            {
                actions.push(Action::PlayLand(id));
            }
            if !def.is(CardType::Land) && self.can_cast(p, id, sorcery_timing)
                || (def.back.is_some() && !self.castable_faces(p, id, sorcery_timing).is_empty())
            {
                actions.push(Action::Cast(id));
            }
            // Abilities that work from the hand (CR 113.6b: channel, Spirit Guides).
            if def.has_hand_abilities() {
                for i in 0..self.mana_ability_count(id) {
                    let ability = u8::try_from(i).unwrap_or(0);
                    if self.can_activate_mana(p, id, ability) {
                        actions.push(Action::ActivateMana {
                            source: id,
                            ability,
                        });
                    }
                }
                for (i, (_, a)) in self.abilities_of(id).into_iter().enumerate() {
                    let ability = u8::try_from(i).unwrap_or(0);
                    if let ir::Ability::Activated(x) = a
                        && !crate::card::is_mana_ability(x)
                        && self.can_activate(p, id, ability, sorcery_timing)
                    {
                        actions.push(Action::Activate {
                            source: id,
                            ability,
                        });
                    }
                }
            }
        }
        // Abilities of cards in your graveyard (CR 113.6b: unearth).
        for &id in &self.player(p).graveyard {
            let Some(o) = self.obj(id) else { continue };
            if !self.def(o.def).has_graveyard_abilities() {
                continue;
            }
            for (i, (_, a)) in self.abilities_of(id).into_iter().enumerate() {
                let ability = u8::try_from(i).unwrap_or(0);
                if let ir::Ability::Activated(x) = a
                    && !crate::card::is_mana_ability(x)
                    && self.can_activate(p, id, ability, sorcery_timing)
                {
                    actions.push(Action::Activate {
                        source: id,
                        ability,
                    });
                }
            }
        }
        // Abilities that work from the command zone (Derevi; CR 113.6c).
        if !self.cmd.is_empty() {
            for &id in &self.cmd.zone {
                let Some(o) = self.obj(id) else { continue };
                if o.owner != p || !self.def(o.def).has_command_abilities() {
                    continue;
                }
                for (i, (_, a)) in self.abilities_of(id).into_iter().enumerate() {
                    let ability = u8::try_from(i).unwrap_or(0);
                    if let ir::Ability::Activated(x) = a
                        && !crate::card::is_mana_ability(x)
                        && self.can_activate(p, id, ability, sorcery_timing)
                    {
                        actions.push(Action::Activate {
                            source: id,
                            ability,
                        });
                    }
                }
            }
        }
        // CR 903.8: a player may cast a commander they own from the command zone.
        if !self.cmd.is_empty() {
            for &id in &self.cmd.zone {
                if self.obj(id).is_some_and(|o| o.owner == p)
                    && self.is_commander(id)
                    && self.can_cast(p, id, sorcery_timing)
                {
                    actions.push(Action::Cast(id));
                }
            }
        }
        // Bolas's Citadel: the top card of `p`'s library, as a land or a spell.
        if let Some(top) = self.top_card_visible(p)
            && let Some(def) = self.obj_def(top)
            && self.top_play_modes(p, top) != (false, false)
        {
            if def.is(CardType::Land) {
                if sorcery_timing && self.player(p).lands_played < self.land_plays(p) {
                    actions.push(Action::PlayLand(top));
                }
            } else if self.can_cast(p, top, sorcery_timing) {
                actions.push(Action::Cast(top));
            }
        }
        // Cards in a graveyard `p` may cast: escape (Underworld Breach) or
        // a permission ("you may cast that card this turn").
        for &id in &self.player(p).graveyard {
            if self.obj_def(id).is_none_or(|d| d.is(CardType::Land)) {
                if sorcery_timing
                    && self.player(p).lands_played < self.land_plays(p)
                    && self.play_permitted(id, p)
                {
                    actions.push(Action::PlayLand(id));
                }
                continue;
            }
            let flashback = self.obj_def(id).is_some_and(|d| {
                d.flashback_cost().is_some()
                    || d.escape_cost().is_some()
                    || d.harmonize_cost().is_some()
                    // CR 702.146a: disturb.
                    || d.disturb_cost().is_some()
                    || d.has_retrace()
                    // CR 702.127a: a split card's aftermath half.
                    || d.split.is_some_and(|h| h.iter().any(|x| self.def(*x).aftermath))
            }) || self.granted_flashback.contains(&id)
                || self.retrace_granted(id, p);
            if (self.cast_permitted(id, p) || self.escape_cost(id, p).is_some() || flashback)
                && self.can_cast(p, id, sorcery_timing)
            {
                actions.push(Action::Cast(id));
            }
        }
        // Cards in other players' graveyards `p` was allowed to cast
        // ("a spell from among those cards", Locke, Treasure Hunter).
        if self.cast_permissions.iter().any(|x| x.player == p) {
            for q in self.players.iter().filter(|q| q.id != p) {
                for &id in &q.graveyard {
                    if self.cast_permitted(id, p)
                        && self.obj_def(id).is_some_and(|d| !d.is(CardType::Land))
                        && self.can_cast(p, id, sorcery_timing)
                    {
                        actions.push(Action::Cast(id));
                    }
                }
            }
        }
        // Cards in exile `p` may play (CR 607.2a; Opposition Agent; Ragavan;
        // Eternal Scourge).
        {
            for &id in &self.exile {
                // A face-down card has no abilities (CR 708.2): "you may
                // cast this card from exile" doesn't work then.
                let own_permission = (self.obj(id).is_some_and(|o| o.owner == p)
                    && !self.face_down.contains(&id)
                    && self
                        .obj_def(id)
                        .is_some_and(crate::card::CardDef::castable_from_exile))
                    || self.foretold_castable(id, p)
                    || self.plotted_castable(id, p);
                if self.exile_permission(id).is_none_or(|(q, _)| q != p)
                    && !self.cast_permitted(id, p)
                    && !own_permission
                    && self.linked_cast_cost(id, p).is_none()
                {
                    continue;
                }
                let Some(def) = self.obj_def(id) else {
                    continue;
                };
                if def.is(CardType::Land) {
                    // A permission to cast doesn't let a land be played (CR 305.1).
                    let may_play = self.play_permitted(id, p)
                        || self.exile_permission(id).is_some_and(|(q, _)| q == p)
                        || own_permission;
                    if may_play
                        && sorcery_timing
                        && self.player(p).lands_played < self.land_plays(p)
                    {
                        actions.push(Action::PlayLand(id));
                    }
                } else if self.can_cast(p, id, sorcery_timing) {
                    actions.push(Action::Cast(id));
                }
            }
        }
        for &id in &self.battlefield {
            let Some(o) = self.obj(id) else { continue };
            if o.controller != p {
                continue;
            }
            for i in 0..self.mana_ability_count(id) {
                let ability = u8::try_from(i).unwrap_or(0);
                if self.can_activate_mana(p, id, ability) {
                    actions.push(Action::ActivateMana {
                        source: id,
                        ability,
                    });
                }
            }
            // CR 613: the abilities it has now; `ability` indexes that list.
            for (i, (_, a)) in self.abilities_of(id).into_iter().enumerate() {
                let ability = u8::try_from(i).unwrap_or(0);
                if let ir::Ability::Activated(x) = a
                    && !crate::card::is_mana_ability(x)
                    && self.can_activate(p, id, ability, sorcery_timing)
                {
                    actions.push(Action::Activate {
                        source: id,
                        ability,
                    });
                }
            }
        }
        actions
    }

    fn priority_answer(&mut self, p: PlayerId, action: Action) {
        match action {
            Action::Pass => {
                self.turn.passes += 1;
                if self.turn.passes as usize >= self.players_in_game() {
                    // CR 117.4: all players passed in succession.
                    self.turn.passes = 0;
                    if self.stack.is_empty() {
                        self.tasks.push(Task::EndStep);
                    } else {
                        self.tasks.push(Task::Priority { checked: false });
                        self.tasks.push(Task::Resolve);
                    }
                } else {
                    self.turn.priority = Some(self.next_in_game(p));
                    self.tasks.push(Task::Priority { checked: false });
                }
            }
            Action::PlayLand(id) => {
                // CR 116.2a: a special action; the player keeps priority (CR 117.3c).
                self.turn.passes = 0;
                self.tasks.push(Task::Priority { checked: false });
                // A double-faced card: play a land face (CR 305.1, 712.12).
                let faces = self.land_faces(id);
                if faces.len() > 1 {
                    self.tasks.push(Task::ChooseFace {
                        player: p,
                        card: id,
                        land: true,
                    });
                    self.decide(p, DecisionKind::ChooseFace { card: id, faces }, "712.12");
                    return;
                }
                if let (Some(&face), Some(o)) = (faces.first(), self.objects.get_mut(id)) {
                    o.def = face;
                }
                self.bump_layers();
                // CR 614.12: "as this enters, choose" before the land is played.
                if let Some((q, kind)) = self.entering_question(id, p) {
                    self.tasks.push(Task::EnteringLand {
                        player: p,
                        card: id,
                    });
                    self.decide(q, kind, "614.12");
                    return;
                }
                self.play_land(p, id);
            }
            Action::Cast(id) => {
                self.turn.passes = 0;
                self.tasks.push(Task::Priority { checked: false });
                // A double-faced card: the face to cast (CR 712.11).
                let sorcery_timing =
                    self.turn.active == p && self.turn.step.is_main() && self.stack.is_empty();
                let faces = self.castable_faces(p, id, sorcery_timing);
                if faces.len() > 1 {
                    self.tasks.push(Task::ChooseFace {
                        player: p,
                        card: id,
                        land: false,
                    });
                    self.decide(p, DecisionKind::ChooseFace { card: id, faces }, "712.11");
                    return;
                }
                if let (Some(&face), Some(o)) = (faces.first(), self.objects.get_mut(id)) {
                    o.def = face;
                }
                self.bump_layers();
                self.begin_cast(p, id);
            }
            Action::ActivateMana { source, ability } => {
                // CR 605.3b: no stack; the player keeps priority (CR 117.3c).
                self.turn.passes = 0;
                self.tasks.push(Task::Priority { checked: false });
                self.activate_mana(source, ability, None);
            }
            Action::Activate { source, ability } => {
                self.turn.passes = 0;
                self.tasks.push(Task::Priority { checked: false });
                self.begin_activate(p, source, ability);
            }
        }
    }

    // ---- resolution (CR 608) ----------------------------------------------

    fn resolve_top(&mut self) {
        // CR 117.3b: the active player receives priority after resolution.
        self.turn.priority = None;
        let Some(item) = self.stack.last().cloned() else {
            return;
        };
        let spell_obj = self.obj(item.object).copied();
        if item.is_spell() && spell_obj.is_none() {
            self.stack.pop();
            return;
        }
        // CR 614.12: "as this enters, choose ..." is chosen as it resolves.
        if item.is_spell()
            && let Some((p, kind)) = self.entering_question(item.object, item.controller)
        {
            self.tasks.push(Task::Resolve);
            self.decide(p, kind, "614.12");
            return;
        }
        let def_id = item.source_def;
        let pool = Arc::clone(&self.pool);
        let def = pool.get(def_id);
        let slots: &[ir::TargetSpec] = match item.ability {
            Some(i) => match def.abilities.get(usize::from(i)) {
                Some(ir::Ability::Activated(x)) => &x.targets,
                Some(ir::Ability::Triggered(t)) => &t.targets,
                _ => &[],
            },
            // An Aura spell targets what it will enchant (CR 303.4a).
            None => def
                .spell()
                .map_or_else(|| def.enchant.as_slice(), |s| s.targets.as_slice()),
        };
        let slot_legal = |g: &Game, i: usize, t: Target| {
            slots.get(i).is_some_and(|slot| {
                g.target_still_legal(&slot.what, t, item.controller, Some(def), Some(item.object))
            })
        };
        // "This ability still resolves if its target becomes illegal."
        let resolves_anyway = item.ability.is_some_and(|i| {
            matches!(
                def.abilities.get(usize::from(i)),
                Some(ir::Ability::Triggered(t)) if t.resolves_anyway
            )
        });
        // CR 702.103e: a bestowed Aura spell whose target is illegal becomes
        // a creature spell and resolves.
        if item.ability.is_none()
            && let Some(card) = def.bestow_of
            && !item.targets.is_empty()
            && item
                .targets
                .iter()
                .zip(&item.slots)
                .all(|(t, s)| !slot_legal(self, usize::from(*s), *t))
        {
            if let Some(o) = self.objects.get_mut(item.object) {
                o.def = card;
            }
            self.bump_layers();
            if let Some(top) = self.stack.last_mut() {
                top.source_def = card;
                top.targets.clear();
                top.slots.clear();
            }
            self.bump_layers();
            self.tasks.push(Task::Resolve);
            return;
        }
        // CR 608.2b: targets are rechecked; if all are illegal, it doesn't resolve.
        if !resolves_anyway
            && !item.targets.is_empty()
            && item
                .targets
                .iter()
                .zip(&item.slots)
                .all(|(t, s)| !slot_legal(self, usize::from(*s), *t))
        {
            self.log(Event::DidNotResolve {
                object: item.object,
                def: def_id,
            });
            match (item.ability, spell_obj) {
                (None, Some(o)) => {
                    self.move_object(item.object, ZoneId::Graveyard(o.owner), true);
                }
                (Some(ability), _) => self.finish_ability(item.object, ability),
                (None, None) => {}
            }
            return;
        }
        self.log(Event::Resolved {
            object: item.object,
            def: def_id,
        });
        // Cast with suspend: the permanent has haste (CR 702.62a).
        let suspend_haste = item.is_spell() && self.suspend_haste.contains(&item.object);
        let ability = match item.ability {
            Some(i) => {
                if self.pool.counts_resolutions() {
                    self.resolved_this_turn.push((item.object, i));
                }
                // CR 608.2n: the ability is removed from the stack last.
                self.tasks.push(Task::FinishAbility {
                    source: item.object,
                    ability: i,
                });
                Some(i)
            }
            None => {
                if def.is_permanent_card() {
                    // CR 614.1a: "if this would enter, … instead" (Mox Diamond).
                    if self.replace_entering(item.object, item.controller, &[]) {
                        return;
                    }
                    // CR 608.3a: a permanent spell becomes a permanent under its controller's control.
                    // CR 614.1c: "enters with N counters" (X is the spell's X).
                    // "if it was kicked" (CR 702.33d): only for a kicked spell.
                    let kicked_spell = self.kicked.contains(&item.object);
                    // CR 616.1: each applies (modular and riot, Arcbound Slasher).
                    let spell_def = self.obj(item.object).map(|o| o.def);
                    let with_counters: Vec<_> = def
                        .abilities
                        .iter()
                        .enumerate()
                        .filter_map(|(i, a)| match a {
                            ir::Ability::Replacement(r) => match (&r.event, &r.instead) {
                                (
                                    ir::ReplaceEvent::WouldEnter(f),
                                    ir::Effect::EntersWithCounters { counter, amount },
                                ) if f.this
                                    && match &r.condition {
                                        None => true,
                                        Some(ir::Condition::Kicked) => kicked_spell,
                                        // CR 702.138c: "escapes with" a spell cast with escape.
                                        Some(ir::Condition::Escaped) => matches!(
                                            item.cost,
                                            crate::decision::CastCost::Escape
                                                | crate::decision::CastCost::OwnEscape
                                        ),
                                        Some(ir::Condition::OpponentDealtDamageThisTurn) => {
                                            self.opponent_damaged(item.controller)
                                        }
                                        Some(ir::Condition::YouAttackedThisTurn) => {
                                            self.attacked_this_turn.contains(&item.controller)
                                        }
                                        Some(ir::Condition::ChoiceIn { store, indices }) => {
                                            self.object_vars.iter().any(|v| {
                                                v.0 == item.object
                                                    && v.1 == *store
                                                    && indices.contains(&v.2)
                                            })
                                        }
                                        // "… if a creature died this turn" (CR 614.1c).
                                        Some(c) => spell_def.is_some_and(|d| {
                                            self.condition(
                                                &crate::effects::EffectCtx::new(
                                                    crate::effects::AbilityRef {
                                                        def: d,
                                                        ability: u8::try_from(i).unwrap_or(u8::MAX),
                                                    },
                                                    item.object,
                                                    item.controller,
                                                ),
                                                c,
                                            )
                                        }),
                                    } =>
                                {
                                    Some((*counter, amount.clone()))
                                }
                                _ => None,
                            },
                            _ => None,
                        })
                        .collect();
                    let (controller, x) = (item.controller, item.x);
                    // CR 702.33d: "if it was kicked" for the permanent too.
                    let kicked = self.kicked.contains(&item.object);
                    let squad = self
                        .squad_paid
                        .iter()
                        .find(|x| x.0 == item.object)
                        .map(|x| x.1);
                    let instant_cast = self.instant_cast.contains(&item.object);
                    // Haste riders, the longest first (permanent beats end of turn).
                    let hasty = self
                        .haste_spells
                        .iter()
                        .filter(|x| x.0 == item.object)
                        .map(|x| x.1)
                        .min();
                    // CR 702.138c: a permanent "escaped" if its spell was cast with escape.
                    let escaped = matches!(
                        item.cost,
                        crate::decision::CastCost::Escape | crate::decision::CastCost::OwnEscape
                    );
                    let evoked = match item.cost {
                        crate::decision::CastCost::Alternative(i) => def
                            .spell()
                            .and_then(|s| s.alternative_costs.get(usize::from(i)))
                            .is_some_and(|a| a.evoke),
                        _ => false,
                    };
                    // CR 303.4f: an Aura spell enters attached, so its
                    // "when this Aura enters, if enchanted creature is red"
                    // sees the creature (Ray of Frost; CR 603.4). The
                    // attachment is logged after it enters, as before.
                    let enters_attached = def
                        .enchant
                        .is_some()
                        .then(|| item.targets.first().copied())
                        .flatten();
                    if let Some(new) =
                        self.move_object_with(item.object, ZoneId::Battlefield, true, |g, new| {
                            if let Some(o) = g.objects.get_mut(new) {
                                o.controller = controller;
                            }
                            if let Some(host) = enters_attached {
                                g.attachments.push((new, host, false));
                                g.bump_layers();
                            }
                            if kicked && !g.kicked.contains(&new) {
                                g.kicked.push(new);
                            }
                            if let Some(n) = squad {
                                g.squad_paid.push((new, n));
                            }
                            if escaped && !g.copies.contains(&item.object) {
                                g.escaped.push(new);
                            }
                            if instant_cast && !g.instant_cast.contains(&new) {
                                g.instant_cast.push(new);
                            }
                            // "If you cast it" (a copy of a spell wasn't cast, CR 707.10).
                            if g.pool.tracks_cast() && !g.copies.contains(&item.object) {
                                g.cast_permanents.push(new);
                                if evoked {
                                    g.evoked.push(new);
                                }
                            }
                            if g.pool.tracks_entered_x() && x > 0 {
                                g.entered_x.push((new, x));
                            }
                            // Savage Summoning (CR 614.1c).
                            if !g.boon_counters.is_empty() {
                                let ks: Vec<ir::CounterKind> = g
                                    .boon_counters
                                    .iter()
                                    .filter(|(s, _)| *s == item.object)
                                    .map(|(_, k)| *k)
                                    .collect();
                                g.boon_counters.retain(|(s, _)| *s != item.object);
                                for k in ks {
                                    g.add_counters(new, k, 1);
                                }
                            }
                            g.bump_layers();
                            for (kind, amount) in &with_counters {
                                let mut ctx = EffectCtx::new(
                                    AbilityRef {
                                        def: def_id,
                                        ability: 0,
                                    },
                                    new,
                                    controller,
                                );
                                ctx.x = x;
                                let n = g.amount(&ctx, amount);
                                g.add_counters(new, *kind, n);
                            }
                        })
                    {
                        // CR 303.4f: an Aura spell enters attached to its target.
                        if def.enchant.is_some()
                            && let Some(&host) = item.targets.first()
                        {
                            self.attach(new, host, false);
                        }
                        if suspend_haste {
                            self.add_effect(
                                SmallVec::from_elem(new, 1),
                                crate::layers::LayerEffect::GrantKeyword(Box::new(
                                    ir::Keyword::Haste,
                                )),
                                crate::layers::Duration::Permanent,
                            );
                        }
                        // CR 702.185a, 608.3g: warped, it's exiled at the
                        // beginning of the next end step.
                        if item.cost == crate::decision::CastCost::Warp {
                            self.delayed.push(crate::triggers::DelayedTrigger {
                                trigger: ir::Trigger::BeginningOf {
                                    step: ir::StepName::End,
                                    whose: ir::PlayerRel::Any,
                                },
                                path: SmallVec::new(),
                                ctx: EffectCtx::new(
                                    AbilityRef {
                                        def: def_id,
                                        ability: crate::effects::WARP_EXILE,
                                    },
                                    new,
                                    controller,
                                ),
                                object: None,
                            });
                        }
                        // A haste rider on the mana spent: "it gains haste
                        // [until end of turn]" (CR 106.6).
                        if let Some(until_end_of_turn) = hasty {
                            self.add_effect(
                                SmallVec::from_elem(new, 1),
                                crate::layers::LayerEffect::GrantKeyword(Box::new(
                                    ir::Keyword::Haste,
                                )),
                                if until_end_of_turn {
                                    crate::layers::Duration::EndOfTurn
                                } else {
                                    crate::layers::Duration::Permanent
                                },
                            );
                        }
                        // CR 702.152a: blitzed, it has haste and "When this
                        // permanent is put into a graveyard from the
                        // battlefield, draw a card", and it's sacrificed at
                        // the beginning of the next end step.
                        if item.cost == crate::decision::CastCost::Blitz {
                            self.add_effect(
                                SmallVec::from_elem(new, 1),
                                crate::layers::LayerEffect::GrantKeyword(Box::new(
                                    ir::Keyword::Haste,
                                )),
                                crate::layers::Duration::Permanent,
                            );
                            if let Some(gid) = self.pool.granted(&crate::card::blitz_draw()) {
                                self.add_effect(
                                    SmallVec::from_elem(new, 1),
                                    crate::layers::LayerEffect::GrantAbilities(gid),
                                    crate::layers::Duration::Permanent,
                                );
                            }
                            self.delayed.push(crate::triggers::DelayedTrigger {
                                trigger: ir::Trigger::BeginningOf {
                                    step: ir::StepName::End,
                                    whose: ir::PlayerRel::Any,
                                },
                                path: SmallVec::new(),
                                ctx: EffectCtx::new(
                                    AbilityRef {
                                        def: def_id,
                                        ability: crate::effects::BLITZ_SACRIFICE,
                                    },
                                    new,
                                    controller,
                                ),
                                object: None,
                            });
                        }
                        // CR 702.109a: dashed, it has haste and returns to its
                        // owner's hand at the beginning of the next end step.
                        if item.cost == crate::decision::CastCost::Dash {
                            self.add_effect(
                                SmallVec::from_elem(new, 1),
                                crate::layers::LayerEffect::GrantKeyword(Box::new(
                                    ir::Keyword::Haste,
                                )),
                                crate::layers::Duration::Permanent,
                            );
                            self.delayed.push(crate::triggers::DelayedTrigger {
                                trigger: ir::Trigger::BeginningOf {
                                    step: ir::StepName::End,
                                    whose: ir::PlayerRel::Any,
                                },
                                path: SmallVec::new(),
                                ctx: EffectCtx::new(
                                    AbilityRef {
                                        def: def_id,
                                        ability: crate::effects::DASH_RETURN,
                                    },
                                    new,
                                    controller,
                                ),
                                object: None,
                            });
                        }
                    }
                    return;
                }
                // CR 608.2n: an instant or sorcery goes to its owner's graveyard last.
                self.tasks.push(Task::FinishSpell {
                    object: item.object,
                });
                // CR 702.47b: the spliced cards' effects follow, in order.
                let spliced: Vec<DefId> = self
                    .spliced
                    .iter()
                    .filter(|x| x.0 == item.object)
                    .map(|x| x.2)
                    .collect();
                for sd in spliced.into_iter().rev() {
                    if let Some(i) = self
                        .def(sd)
                        .abilities
                        .iter()
                        .position(|a| matches!(a, ir::Ability::Spell(_)))
                        .and_then(|i| u8::try_from(i).ok())
                    {
                        let ctx = EffectCtx::new(
                            AbilityRef {
                                def: sd,
                                ability: i,
                            },
                            item.object,
                            item.controller,
                        );
                        self.tasks
                            .push(Task::Effect(Box::new(EffectTask::new(ctx))));
                    }
                }
                // Overloaded (CR 702.96): its alternative cost's text instead.
                match item.cost {
                    crate::decision::CastCost::Alternative(i)
                        if crate::effects::alt_effect(def, i).is_some() =>
                    {
                        Some(crate::effects::ALT_EFFECT_BASE + i)
                    }
                    _ => def
                        .abilities
                        .iter()
                        .position(|a| matches!(a, ir::Ability::Spell(_)))
                        .and_then(|i| u8::try_from(i).ok()),
                }
            }
        };
        if let Some(ability) = ability {
            let mut ctx = EffectCtx::new(
                AbilityRef {
                    def: def_id,
                    ability,
                },
                item.object,
                item.controller,
            );
            // CR 608.2b: illegal targets aren't affected.
            for (t, s) in item.targets.iter().zip(&item.slots) {
                let i = usize::from(*s);
                if ctx.targets.len() <= i {
                    ctx.targets.resize(i + 1, SmallVec::new());
                }
                if slot_legal(self, i, *t) {
                    ctx.targets[i].push(*t);
                }
            }
            ctx.modes.clone_from(&item.modes);
            ctx.x = item.x;
            if item.is_spell() {
                for (_, name, k) in self.cost_paid.iter().filter(|(s, _, _)| *s == item.object) {
                    match ctx.remembered.iter_mut().find(|(n, _)| n == name) {
                        Some((_, ids)) => ids.push(k.id),
                        None => ctx
                            .remembered
                            .push((name.clone(), SmallVec::from_elem(k.id, 1))),
                    }
                    ctx.lki.push(*k);
                }
            }
            for (name, k) in &item.paid.0 {
                match ctx.remembered.iter_mut().find(|(n, _)| n == name) {
                    Some((_, ids)) => ids.push(k.id),
                    None => ctx
                        .remembered
                        .push((name.clone(), SmallVec::from_elem(k.id, 1))),
                }
                ctx.lki.push(*k);
            }
            if let Some(d) = &item.delayed {
                // CR 603.7: a delayed trigger runs its effect in its creator's context.
                let mut dctx = d.ctx.clone();
                if let Some(info) = item.trigger {
                    // "At end of combat" has no triggering object: "that
                    // creature" stays the creator's (The Ring, CR 701.54c).
                    if info.object.is_some() {
                        dctx.triggering_object = info.object;
                    }
                    dctx.triggering_player = info.player;
                    dctx.triggering_mana = info.mana;
                    dctx.triggering_amount = info.amount;
                    if let Some(new) = info.became {
                        dctx.remembered.retain(|(n, _)| n != "became");
                        dctx.remembered
                            .push(("became".into(), SmallVec::from_slice(&[new])));
                    }
                }
                self.tasks.push(Task::Effect(Box::new(EffectTask {
                    ctx: dctx,
                    frames: vec![crate::effects::Frame::Run(d.path.clone())],
                })));
                return;
            }
            if let Some(info) = item.trigger {
                ctx.triggering_object = info.object;
                ctx.triggering_player = info.player;
                ctx.triggering_mana = info.mana;
                ctx.triggering_ability = info.stack_ability;
                ctx.triggering_amount = info.amount;
                ctx.lki.extend(info.lki);
                if let Some(new) = info.became {
                    ctx.remembered
                        .push(("became".into(), SmallVec::from_slice(&[new])));
                }
                // CR 603.4: an intervening "if" is checked again on resolution.
                if let Some(ir::Ability::Triggered(t)) = def.abilities.get(usize::from(ability))
                    && let Some(c) = &t.condition
                    && !self.condition(&ctx, c)
                {
                    return;
                }
            }
            self.tasks
                .push(Task::Effect(Box::new(EffectTask::new(ctx))));
        }
    }

    /// CR 608.2n: an ability leaves the stack and ceases to exist.
    pub(crate) fn finish_ability(&mut self, source: ObjectId, ability: u8) {
        if let Some(pos) = self
            .stack
            .iter()
            .rposition(|s| s.object == source && s.ability == Some(ability))
        {
            self.stack.remove(pos);
        }
        self.prune_links();
    }

    /// CR 607.2a: a permanent's links end once it has left the battlefield
    /// and none of its abilities is waiting or on the stack (Worldgorger
    /// Dragon's leaves trigger still returns what its enters trigger exiled).
    pub(crate) fn prune_links(&mut self) {
        if self.linked.is_empty() {
            return;
        }
        let linked = std::mem::take(&mut self.linked);
        self.linked = linked
            .into_iter()
            .filter(|(s, _, _)| {
                self.obj(*s).is_some_and(|o| o.zone == ZoneId::Battlefield)
                    || self.stack.iter().any(|i| i.object == *s)
                    || self.pending_triggers.iter().any(|p| p.source == *s)
            })
            .collect();
    }

    /// Deals damage (CR 120.3). Lifelink and deathtouch come from the source's keywords.
    /// Artist's Talent: extra noncombat damage a source's controller adds when
    /// it would deal damage to an opponent or an opponent's permanent.
    /// Doubling (and tripling) damage replacements that apply to damage from
    /// `source` to `target` (CR 614.1a).
    fn damage_multiplier(&self, source: ObjectId, target: Target) -> u32 {
        if !self.pool.has_rule_statics() {
            return 1;
        }
        let Some(you) = self.obj(source).map(|o| o.controller) else {
            return 1;
        };
        let victim = match target {
            Target::Player(p) => Some(p),
            Target::Object(id) => self.obj(id).map(|o| o.controller),
            Target::StackAbility { .. } => None,
        };
        self.active_rule_statics()
            .iter()
            .filter_map(|(s, c, e)| match e {
                ir::StaticEffect::Rule(ir::RuleMod::DamageMultiplied {
                    any_source,
                    to_opponents,
                    factor,
                }) if (*any_source || *c == you)
                    && (!*to_opponents || victim.is_some_and(|q| q != *c)) =>
                {
                    Some(*factor)
                }
                // Mjölnir: damage the equipped creature would deal (CR 614.1a).
                ir::StaticEffect::Rule(ir::RuleMod::AttachedDamageMultiplied(factor))
                    if self.is_attached_to(Some(*s), source) =>
                {
                    Some(*factor)
                }
                _ => None,
            })
            .product()
    }

    fn noncombat_damage_bonus(&self, source: ObjectId, target: Target) -> u32 {
        if !self.pool.has_rule_statics() {
            return 0;
        }
        let Some(you) = self.obj(source).map(|o| o.controller) else {
            return 0;
        };
        let victim = match target {
            Target::Player(p) => Some(p),
            Target::Object(id) => self.obj(id).map(|o| o.controller),
            Target::StackAbility { .. } => None,
        };
        if !victim.is_some_and(|q| q != you) {
            return 0;
        }
        self.active_rule_statics()
            .iter()
            .filter_map(|(_, c, e)| match e {
                ir::StaticEffect::Rule(ir::RuleMod::NoncombatDamageToOpponentsPlus(n))
                    if *c == you =>
                {
                    Some(*n)
                }
                _ => None,
            })
            .sum()
    }

    /// Lands `p` may play this turn (CR 305.2): one, plus additional ones.
    pub(crate) fn land_plays(&self, p: PlayerId) -> u32 {
        // CR 305.2b: "can't play lands this turn" (Solfatara).
        if self.has_player_rule(p, ir::PlayerRuleKind::CantPlayLands) {
            return 0;
        }
        let mut n = 1;
        // "You may play an additional land this turn" (CR 305.2).
        let extra = |r: &ir::PlayerRuleKind| match r {
            ir::PlayerRuleKind::AdditionalLands(k) => *k,
            _ => 0,
        };
        n += self
            .player_rules_eot
            .iter()
            .filter(|(q, _)| *q == p)
            .map(|(_, r)| extra(r))
            .sum::<u32>();
        n += self
            .player_rules_forever
            .iter()
            .filter(|(q, _)| *q == p)
            .map(|(_, r)| extra(r))
            .sum::<u32>();
        n += self
            .player_rules
            .iter()
            .filter(|(q, _, _)| *q == p)
            .map(|(_, r, _)| extra(r))
            .sum::<u32>();
        if self.pool.has_rule_statics() {
            for (_, controller, e) in self.active_rule_statics() {
                if let ir::StaticEffect::PlayerRule {
                    who,
                    rule: ir::PlayerRuleKind::AdditionalLands(k),
                } = e
                    && self.player_rel(*who, controller, p)
                {
                    n += *k;
                }
            }
        }
        n
    }

    /// CR 702.164b: a creature's total toxic value, granted toxic included
    /// (Skrelv).
    fn toxic_value(&self, source: ObjectId) -> u32 {
        self.abilities_of(source)
            .iter()
            .map(|(_, a)| match a {
                ir::Ability::Keyword(ir::Keyword::Toxic(n)) => *n,
                _ => 0,
            })
            .sum()
    }

    /// CR 615.7: what's left of `amount` after this turn's prevention.
    fn apply_prevention(
        &mut self,
        source: ObjectId,
        target: Target,
        amount: u32,
        combat: bool,
    ) -> u32 {
        let mut left = amount;
        for entry in &mut self.prevention {
            if left == 0 {
                break;
            }
            let (to, shield, combat_only) = *entry;
            if (combat_only && !combat) || to.is_some_and(|x| x != target) || shield == 0 {
                continue;
            }
            let prevented = left.min(shield);
            left -= prevented;
            if shield != u32::MAX {
                entry.1 = shield - prevented;
            }
        }
        self.prevention.retain(|e| e.1 > 0);
        if left < amount {
            self.log(Event::DamagePrevented {
                source,
                target,
                amount: amount - left,
            });
        }
        left
    }

    pub(crate) fn deal_damage(
        &mut self,
        source: ObjectId,
        target: Target,
        amount: u32,
        combat: bool,
    ) {
        self.deal_damage_counted(source, target, amount, combat);
    }

    /// [`Game::deal_damage`], returning the damage dealt after replacement
    /// and prevention (0 if all of it was prevented; CR 120.10).
    pub(crate) fn deal_damage_counted(
        &mut self,
        source: ObjectId,
        target: Target,
        amount: u32,
        combat: bool,
    ) -> u32 {
        if amount == 0 {
            return 0;
        }
        let amount = if combat {
            amount
        } else {
            amount + self.noncombat_damage_bonus(source, target)
        };
        // CR 614.1a: "it deals double that damage instead".
        let amount = amount.saturating_mul(self.damage_multiplier(source, target));
        // CR 615.7: prevention shields and "prevent all combat damage".
        let amount = if self.prevention.is_empty() || self.unpreventable {
            amount
        } else {
            self.apply_prevention(source, target, amount, combat)
        };
        if amount == 0 {
            return 0;
        }
        // CR 615.1a: an Aura's "prevent all [combat] damage that would be
        // dealt [to and] by enchanted creature" (Muzzle, Sandskin).
        if !self.unpreventable
            && self.pool.has_rule_statics()
            && self.active_rule_statics().iter().any(|(s, controller, e)| {
                // CR 615.1a: "prevent all damage that would be dealt to
                // creatures you control" (Inner Sanctum).
                if let ir::StaticEffect::Rule(ir::RuleMod::PreventDamageTo {
                    what,
                    combat: only_combat,
                    noncombat,
                }) = e
                {
                    return (!*only_combat || combat)
                        && (!*noncombat || !combat)
                        && matches!(target, Target::Object(id)
                            if self.matches_filter(id, what, *controller, Some(*s)));
                }
                // CR 615.1a: "prevent all combat damage that would be dealt
                // by [this]" (Restrain, granted until end of turn).
                if combat
                    && *s == source
                    && matches!(
                        e,
                        ir::StaticEffect::Rule(ir::RuleMod::PreventAllCombatDamageByThis)
                    )
                {
                    return true;
                }
                let ir::StaticEffect::Rule(ir::RuleMod::PreventDamageAttached {
                    to,
                    by,
                    combat: c,
                }) = e
                else {
                    return false;
                };
                let Some(Target::Object(host)) = self.attached_to(*s) else {
                    return false;
                };
                (combat || !*c)
                    && ((*by && host == source) || (*to && target == Target::Object(host)))
            })
        {
            self.log(Event::DamagePrevented {
                source,
                target,
                amount,
            });
            return 0;
        }
        let kw = self.keywords(source);
        match target {
            Target::StackAbility { .. } => {}
            Target::Player(p) => {
                if !self.in_game(p) {
                    return 0;
                }
                // CR 702.16e, 702.16j: protection from everything prevents it.
                if !self.unpreventable
                    && self.has_player_rule(
                        p,
                        kiln_cards::ir::PlayerRuleKind::ProtectionFromEverything,
                    )
                {
                    self.log(Event::DamagePrevented {
                        source,
                        target,
                        amount,
                    });
                    return 0;
                }
                if combat && self.pool.has_triggers() {
                    self.combat_damaged |= 1 << p.0;
                }
                if self.pool.tracks_damaged() {
                    self.damaged |= 1 << p.0;
                }
                if combat
                    && self.pool.tracks_combat_damage_by()
                    && !self.combat_damage_by.contains(&(source, p))
                {
                    self.combat_damage_by.push((source, p));
                }
                if combat
                    && self.pool.has_rule_statics()
                    && let Some(q) = self.obj(source).map(|o| o.controller)
                {
                    for t in self.subtypes(source) {
                        if !self.prowl_damage.contains(&(q, t.clone())) {
                            self.prowl_damage.push((q, t));
                        }
                    }
                }
                // Angel's Grace, Ali from Cairo: damage can't take this
                // player below 1 life (CR 614.1a), from an effect or a static.
                let amount = if self
                    .player_has_rule(p, kiln_cards::ir::PlayerRuleKind::DamageCantReduceBelowOne)
                {
                    let life = self.player(p).life;
                    u32::try_from((life - 1).max(0)).unwrap_or(0).min(amount)
                } else {
                    amount
                };
                // CR 903.10a: combat damage from a commander is tallied.
                if combat && !self.cmd.is_empty() {
                    self.record_commander_damage(source, p, amount);
                }
                self.log(Event::Damage {
                    source,
                    target,
                    amount,
                    combat,
                });
                // CR 702.90b: infect damage gives poison counters instead.
                if kw.has(Keywords::INFECT) {
                    self.player_mut(p).poison += amount;
                } else {
                    self.lose_life(p, amount);
                }
                // CR 702.164c: toxic adds its total toxic value on combat damage.
                if combat {
                    let toxic = self.toxic_value(source);
                    if toxic > 0 {
                        self.player_mut(p).poison += toxic;
                    }
                }
            }
            Target::Object(id) => {
                // CR 122.1c: a shield counter prevents the damage and is removed.
                if !self.unpreventable && self.counters_on(id, ir::CounterKind::Shield) > 0 {
                    self.remove_counters(id, ir::CounterKind::Shield, 1);
                    self.log(Event::DamagePrevented {
                        source,
                        target,
                        amount,
                    });
                    return 0;
                }
                // CR 615.1a: "if damage would be dealt to ~, prevent that
                // damage. remove a +1/+1 counter from ~" (Phantom Centaur).
                let phantom = if !self.unpreventable && self.pool.has_rule_statics() {
                    self.active_rule_statics()
                        .iter()
                        .find_map(|(s, _, e)| match e {
                            ir::StaticEffect::Rule(
                                ir::RuleMod::PreventDamageToThisRemovingCounter(k),
                            ) if *s == id => Some(*k),
                            _ => None,
                        })
                } else {
                    None
                };
                if let Some(k) = phantom {
                    let first = self.damage_batch.as_ref().is_none_or(|b| !b.contains(&id));
                    if first {
                        self.remove_counters(id, k, 1);
                        if let Some(b) = self.damage_batch.as_mut() {
                            b.push(id);
                        }
                    }
                    self.log(Event::DamagePrevented {
                        source,
                        target,
                        amount,
                    });
                    return 0;
                }
                // CR 615.1a: "prevent all [combat] damage that would be dealt
                // to it".
                if !self.unpreventable
                    && self.pool.has_rule_statics()
                    && self.active_rule_statics().iter().any(|(s, _, e)| {
                        *s == id
                            && match e {
                                ir::StaticEffect::Rule(ir::RuleMod::PreventAllDamageToThis) => true,
                                ir::StaticEffect::Rule(
                                    ir::RuleMod::PreventAllCombatDamageToThis,
                                ) => combat,
                                _ => false,
                            }
                    })
                {
                    self.log(Event::DamagePrevented {
                        source,
                        target,
                        amount,
                    });
                    return 0;
                }
                // CR 120.3h, 310.6: damage to a battle removes defense counters.
                if self.obj(id).is_some_and(|o| o.zone == ZoneId::Battlefield)
                    && !self.is_creature(id)
                    && self.chars(id).is_some_and(|c| c.is(CardType::Battle))
                {
                    self.log(Event::Damage {
                        source,
                        target,
                        amount,
                        combat,
                    });
                    self.remove_counters(id, ir::CounterKind::Defense, amount);
                    return 0;
                }
                // CR 120.3c: damage to a planeswalker removes loyalty counters.
                if self.obj(id).is_some_and(|o| o.zone == ZoneId::Battlefield)
                    && !self.is_creature(id)
                    && self.chars(id).is_some_and(|c| c.is(CardType::Planeswalker))
                {
                    self.log(Event::Damage {
                        source,
                        target,
                        amount,
                        combat,
                    });
                    self.remove_counters(id, ir::CounterKind::Loyalty, amount);
                    return 0;
                }
                // CR 702.16e: damage from a source with the quality is prevented.
                if !self.unpreventable
                    && let Some(src) = self.obj(source).copied()
                    && self.protected_from(id, self.def(src.def), src.controller)
                {
                    self.log(Event::DamagePrevented {
                        source,
                        target,
                        amount,
                    });
                    return 0;
                }
                // CR 702.90c, 702.80a: infect and wither damage is -1/-1 counters.
                if (kw.has(Keywords::INFECT) || kw.has(Keywords::WITHER))
                    && self.obj(id).is_some_and(|o| o.zone == ZoneId::Battlefield)
                {
                    self.add_counters(id, ir::CounterKind::MinusOne, amount);
                    self.note_damaged_by(source, id);
                    if kw.has(Keywords::DEATHTOUCH)
                        && let Some(o) = self.objects.get_mut(id)
                    {
                        o.deathtouch_damage = true;
                    }
                    self.log(Event::Damage {
                        source,
                        target,
                        amount,
                        combat,
                    });
                    if kw.has(Keywords::LIFELINK)
                        && let Some(c) = self.obj(source).map(|o| o.controller)
                    {
                        self.gain_life(c, amount);
                    }
                    return 0;
                }
                let Some(o) = self.objects.get_mut(id) else {
                    return 0;
                };
                if o.zone != ZoneId::Battlefield {
                    return 0;
                }
                o.damage = o.damage.saturating_add(amount);
                if kw.has(Keywords::DEATHTOUCH) {
                    o.deathtouch_damage = true;
                }
                self.note_damaged_by(source, id);
                self.log(Event::Damage {
                    source,
                    target,
                    amount,
                    combat,
                });
            }
        }
        if kw.has(Keywords::LIFELINK) {
            // CR 702.15b
            if let Some(c) = self.obj(source).map(|o| o.controller) {
                self.gain_life(c, amount);
            }
        }
        amount
    }
}
