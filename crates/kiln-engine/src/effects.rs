//! The effect interpreter (M3 plan, B-D3): executes `kiln_cards::ir::Effect`
//! trees as a resumable procedure.
//!
//! A [`EffectTask`] holds the resolution context and a stack of [`Frame`]s.
//! Frames point into the immutable IR by *path* (child indices from the
//! ability's root effect), so clones stay cheap and the IR stays in the
//! shared card pool. A frame that needs a player's choice puts itself back
//! on the frame stack and returns a decision; the answer resumes it
//! (ADR-0004). Effects run in written order (CR 608.2c).

use std::sync::Arc;

use crate::decision::SymbolPay;
use kiln_cards::ir::{
    Ability, ChoiceSpec, Condition, CostPart, Destination, DiscardSpec, Effect, ManaSpec,
    ObjectFilter, ObjectRef, ObjectSet, PlayerRef, Quantity, QuantityExpr, Recipient, RestOrder,
    ZoneName,
};
use kiln_types::{Color, ManaCost, ManaSymbol, ObjectId, PlayerId};
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;

use crate::card::{CardPool, DefId, ManaType};
use crate::cast::ManualPayTask;
use crate::decision::{CardPurpose, DecisionKind, ManaBag, OptionalKind};
use crate::engine::{Game, Task};
use crate::events::Event;
use crate::mana::{CostReq, enumerate_plans, payable};
use crate::state::{Target, ZoneId};

/// Child indices from an ability's root effect.
pub(crate) type Path = SmallVec<[u8; 6]>;

/// The ability whose effect is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct AbilityRef {
    pub def: DefId,
    /// Index into the definition's abilities.
    pub ability: u8,
}

/// Last known information about an object that left its zone (CR 608.2h).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct Lki {
    pub id: ObjectId,
    pub def: DefId,
    pub owner: PlayerId,
    pub controller: PlayerId,
    pub zone: ZoneId,
    pub power: i32,
    pub toughness: i32,
}

/// Everything an effect can refer to while it resolves.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct EffectCtx {
    pub ability: AbilityRef,
    /// The spell, or the source of the ability.
    pub source: ObjectId,
    pub controller: PlayerId,
    /// Per target slot, the targets still legal as resolution began (CR 608.2b).
    pub targets: SmallVec<[SmallVec<[Target; 1]>; 2]>,
    /// The announced X (CR 107.3).
    pub x: u32,
    /// Chosen modes, in printed order (CR 700.2).
    pub modes: SmallVec<[u8; 2]>,
    /// The player bound by "each player" (`PlayerRef::Each`).
    pub each: Option<PlayerId>,
    /// Objects named for later reference (CR 607), by the IR's name.
    pub remembered: Vec<(String, SmallVec<[ObjectId; 2]>)>,
    /// Chosen numbers and colors (color = index in `Color::ALL`).
    pub vars: Vec<(String, i64)>,
    /// Chosen card names; `None` = a name not in this game.
    pub names: Vec<(String, Option<DefId>)>,
    pub lki: Vec<Lki>,
    /// Cards each player discarded during this effect (Windfall).
    pub discarded: SmallVec<[(PlayerId, u32); 8]>,
    /// The mana a mana ability makes, fixed in advance by a payment plan or
    /// a manual payment step.
    pub forced_mana: Option<ManaBag>,
    /// A triggered ability's triggering object and player ("that card", "that player").
    pub triggering_object: Option<ObjectId>,
    pub triggering_player: Option<PlayerId>,
    /// The mana the triggering permanent produced (Kinnan, CR 605.1b).
    pub triggering_mana: Option<ManaBag>,
    /// The triggering object's ability index, when "that spell or ability"
    /// is an ability on the stack (ward).
    pub triggering_ability: Option<u8>,
    /// "That much" from the trigger event.
    pub triggering_amount: Option<u32>,
    /// This effect is a mana ability whose cost taps its source, so the
    /// mana it adds is "tapped for mana" (CR 106.12, 605.1b triggers).
    pub tapped_for_mana: bool,
    /// This task pays a cost (`EffectTask::paying`), not an effect.
    pub paying: bool,
    /// Replacement effects already applied to the event this effect replaces
    /// (CR 614.5, 616.1f).
    pub applied: crate::replacement::Applied,
    /// Counters the object being put onto the battlefield enters with
    /// ("with a flying counter on it"; CR 122.6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entering_extra: Option<(kiln_cards::ir::CounterKind, u32)>,
    /// Creatures just put onto the battlefield attacking, whose attack
    /// choices are still to be asked (CR 508.4).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entered_attacking: Vec<ObjectId>,
}

impl EffectCtx {
    pub(crate) fn new(ability: AbilityRef, source: ObjectId, controller: PlayerId) -> Self {
        Self {
            ability,
            source,
            controller,
            targets: SmallVec::new(),
            x: 0,
            modes: SmallVec::new(),
            each: None,
            remembered: Vec::new(),
            vars: Vec::new(),
            names: Vec::new(),
            lki: Vec::new(),
            discarded: SmallVec::new(),
            forced_mana: None,
            triggering_object: None,
            triggering_player: None,
            triggering_mana: None,
            triggering_ability: None,
            triggering_amount: None,
            tapped_for_mana: false,
            paying: false,
            applied: SmallVec::new(),
            entering_extra: None,
            entered_attacking: Vec::new(),
        }
    }
}

/// A resumable effect execution.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct EffectTask {
    pub ctx: EffectCtx,
    pub frames: Vec<Frame>,
}

impl EffectTask {
    /// Runs the ability's whole effect.
    pub(crate) fn new(ctx: EffectCtx) -> Self {
        Self {
            ctx,
            frames: vec![Frame::Run(Path::new())],
        }
    }

    /// Only pays costs (casting or activation costs, CR 601.2h, 602.2b).
    pub(crate) fn paying(ctx: EffectCtx, who: PlayerId, cost: &[CostPart]) -> Self {
        Self {
            ctx: EffectCtx {
                paying: true,
                ..ctx
            },
            frames: vec![pay_frame(who, cost)],
        }
    }

    /// Pays `cost` before the frames already queued.
    pub(crate) fn push_costs(&mut self, who: PlayerId, cost: &[CostPart]) {
        if !cost.is_empty() {
            self.frames.push(pay_frame(who, cost));
        }
    }
}

/// One step of an effect's execution.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) enum Frame {
    /// Execute the effect node at this path.
    Run(Path),
    /// [`Effect::CreateTokenChoice`] once its choice is made: create
    /// `tokens[i]`, `i` being the choice stored under `store`.
    ChosenToken {
        tokens: Vec<kiln_cards::ir::TokenSpec>,
        store: String,
    },
    /// Run the body at `body` for each of `players[next..]`, binding `each`.
    ForEach {
        body: Path,
        players: SmallVec<[PlayerId; 8]>,
        next: u8,
        outer: Option<PlayerId>,
    },
    /// [`Effect::ForEachObject`]: the objects still to go; `asked` once
    /// the controller has picked the next one (CR 701.50c).
    ForEachObject {
        body: Path,
        left: SmallVec<[ObjectId; 4]>,
        asked: bool,
    },
    /// Restore the effect's controller after an [`Effect::AsPlayer`] body.
    Controller(PlayerId),
    /// Ask `who` a yes/no question about the node at `node` (May, IfDoes, Unless).
    Ask {
        who: PlayerId,
        kind: OptionalKind,
        node: Path,
    },
    /// After an "if [player] does" action: run `then` or `otherwise` (node = the IfDoes).
    IfDoesThen { node: Path, did: bool },
    /// Pay costs, one part at a time (mana first, CR 601.2g).
    Pay {
        who: PlayerId,
        parts: Vec<CostPart>,
        next: u8,
    },
    /// Pick cards one at a time.
    Pick(Pick),
    /// `left` more cards for `who` to draw.
    Draws { who: PlayerId, left: u32 },
    /// Tainted Pact: the names exiled so far, and the card just exiled if
    /// its controller is being asked whether to take it.
    TaintedPact {
        names: Vec<DefId>,
        last: Option<ObjectId>,
    },
    /// Sylvan Library: pay 4 life or put `card` on top of its owner's library.
    SylvanCard { card: ObjectId },
    /// Tap or untap these objects, as the controller chooses.
    TapOrUntap { ids: Vec<ObjectId> },
    /// A creature put onto the battlefield attacking: what it attacks (CR
    /// 508.4); `only`: that player or a planeswalker they control (myriad).
    EnterAttacking {
        creature: ObjectId,
        only: Option<PlayerId>,
    },
    /// Myriad (CR 702.116a): the opponents still to ask about, and the one
    /// being asked.
    Myriad {
        left: SmallVec<[PlayerId; 4]>,
        asked: Option<PlayerId>,
    },
    /// Paying "remove N counters from among [filter]": `who` removes one
    /// counter at a time, `left` more to go (CR 118.3).
    RemoveCountersAmong {
        who: PlayerId,
        filter: Box<ObjectFilter>,
        left: u32,
    },
    /// Creating `n` tokens of `def` for `player` while replacements that
    /// multiply and add both apply: the player picks the next one (CR
    /// 616.1). `left`: (source, definition, ability, amount, multiplies).
    TokenOrder {
        def: DefId,
        player: PlayerId,
        n: u32,
        /// Extra tokens of other kinds added so far (Peregrin Took).
        extra: Vec<(DefId, u32)>,
        left: Vec<(ObjectId, DefId, u8, u32, bool)>,
        remember: Option<String>,
        tapped: bool,
        attacking: bool,
    },
    /// Putting `n` counters of `kind` on `id` while replacements that
    /// multiply and add both apply: its controller picks the next one (CR
    /// 616.1). `left`: (source, definition, ability, amount, multiplies).
    CounterOrder {
        id: ObjectId,
        kind: kiln_cards::ir::CounterKind,
        n: u32,
        left: Vec<(ObjectId, DefId, u8, u32, bool)>,
    },
    /// Voting on the `Vote` at `node`: `voters[next]` votes next; `extra`
    /// when that vote is the controller's additional one (CR 701.38).
    Vote {
        node: Path,
        voters: Vec<PlayerId>,
        next: usize,
        tally: Vec<u32>,
        extra: bool,
    },
    /// Offer `chooser` to change target `index` of a spell or ability on the
    /// stack (CR 707.10c copies, 115.7d Deflecting Swat).
    ChangeTargets {
        item: Target,
        index: u8,
        chooser: PlayerId,
    },
    /// "Change the target" (CR 115.7a): like [`Frame::ChangeTargets`], but
    /// each target must change when another legal one exists.
    ChangeTargetsMust {
        item: Target,
        index: u8,
        chooser: PlayerId,
    },
    /// "Change a target of [item] to [object]" (CR 115.7d): offer target
    /// `index`; `rest` are the other eligible targets. The last one left
    /// changes without a choice, so exactly one target changes.
    ChangeATarget {
        item: Target,
        index: u8,
        rest: Vec<u8>,
        to: ObjectId,
        chooser: PlayerId,
    },
    /// Choose which mana to add (`options` has at least two outcomes).
    Mana {
        who: PlayerId,
        options: Vec<ManaBag>,
    },
    /// Choose a value and store it.
    Choose {
        who: PlayerId,
        spec: ChoiceSpec,
        store: String,
    },
    /// Put these objects into a destination, in order.
    Place {
        ids: Vec<ObjectId>,
        to: Destination,
        who: PlayerId,
    },
    /// After a "with a flying counter on it" move: later moves enter
    /// without the extra counters.
    ClearEnteringExtra,
    /// Return the card this Aura enchants (Animate Dead), after any
    /// "as this enters, choose" (CR 614.12).
    ReturnAttached { tapped: bool },
}

/// Picking cards one at a time.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct Pick {
    pub who: PlayerId,
    pub purpose: CardPurpose,
    pub candidates: Vec<ObjectId>,
    pub picked: Vec<ObjectId>,
    /// More picks allowed.
    pub max: u32,
    /// More picks required.
    pub min: u32,
    pub then: AfterPick,
}

/// What happens to picked cards.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) enum AfterPick {
    /// Each pick is placed immediately, so the pick order is the order (ordering decisions).
    Place(Destination),
    /// As `Place`, counting the picks in this ctx variable.
    PlaceCounted(Destination, String),
    /// The picks are remembered under this name.
    Remember(String),
    /// The pick becomes this player's Ring-bearer (CR 701.54a).
    RingBearer(PlayerId),
    /// The picks are added to those remembered under this name.
    RememberMore(String),
    /// Craft's materials (CR 702.167a): exiled and recorded as "crafted".
    Craft,
    /// The picks are revealed (CR 701.20a).
    Reveal,
    /// Scry: picks go to the bottom immediately; the rest are then ordered on top (CR 701.22a).
    ScryBottom,
    /// Surveil: picked cards go to the graveyard, the rest on top (CR 701.25a).
    SurveilGraveyard,
    /// All picks are discarded together (CR 701.9a).
    Discard,
    /// All picks are sacrificed together (CR 701.21a).
    Sacrifice,
    /// As `Sacrifice`, the picks having different names (CR 201.2a): each
    /// pick drops the candidates that share its name.
    SacrificeDistinct,
    /// Blight N: N -1/-1 counters on the pick (CR 701.68a), remembered as
    /// `blighted` (701.68c).
    Blight(u32),
    /// N counters of this kind on each pick ("put N +1/+1 counters on a
    /// creature you control", bolster; CR 701.39a).
    PutCountersOfKind(kiln_cards::ir::CounterKind, u32),
    /// All picks are tapped (a cost, CR 701.26a).
    Tap,
    /// Exile the pick; its mana value becomes the spell's X (Disrupting Shoal).
    ExileSetX,
    /// Put the picks `to`; together their mana values stay within `budget`.
    PlaceWithinBudget { to: Destination, budget: u32 },
    /// Damage the picked planeswalker, or the player with none picked.
    DamageOrPlayer { player: PlayerId, amount: u32 },
    /// Tap the picks; "done" only once their total power is `need` (crew).
    TapPower { need: i64 },
    /// All picks are untapped (CR 701.26b; Snap).
    Untap,
    /// All picks are exiled together, optionally remembered.
    Exile {
        remember: Option<String>,
        /// CR 406.3: no player may look at it.
        face_down: bool,
    },
    /// Search results (CR 701.23): reveal if asked, then put them `to`.
    Search {
        /// Who searches (CR 701.23); the pick's decider may be another
        /// player controlling them (CR 723).
        searcher: PlayerId,
        /// An Opposition Agent whose controller controls the search.
        agent: Option<ObjectId>,
        to: Destination,
        /// Where the cards after the first go (Cultivate).
        rest_to: Option<Destination>,
        reveal: bool,
        /// Remember the found cards under this name (Fabled Passage).
        remember: Option<String>,
        /// Each pick removes the candidates sharing its name (Gifts Ungiven).
        different_names: bool,
        /// The found cards stay where they are (remembered).
        hold: bool,
        /// A player chooses this many found cards for this destination;
        /// the rest go `to` (Intuition).
        split: Option<(PlayerId, u32, Destination)>,
    },
    /// The picks go `to`, the other cards of `all` go `rest_to`; `owner`
    /// puts them there.
    Split {
        to: Destination,
        rest_to: Destination,
        owner: PlayerId,
        all: Vec<ObjectId>,
    },
    /// Put this many +1/+1 counters on the pick (amass, CR 701.47a).
    PutCounters(u32),
    /// Proliferate the picks (CR 701.34a).
    Proliferate,
    /// The picks are discarded from this player's hand (another player
    /// chose them; CR 701.9b).
    DiscardFrom(PlayerId),
    /// Amass onto the pick: counters, and it becomes the subtype (CR 701.47a).
    Amass { n: u32, subtype: String },
    /// The ability's source enters the battlefield as a copy of the pick, or
    /// as itself if none (CR 707.9); `node` is the `EnterAsCopy` effect.
    EnterAsCopy { node: Path },
    /// Doomsday: every other card in `pool` is exiled, then the picks go on
    /// top of the library in the order chosen.
    Doomsday { pool: Vec<ObjectId> },
    /// Sylvan Library: each pick is kept for 4 life or put back on top.
    Sylvan,
    /// Looked-at cards taken `to`; the rest (`rest`) go per `order`.
    Take {
        to: Destination,
        rest: Vec<ObjectId>,
        order: RestOrder,
        remember: Option<String>,
    },
    /// [`Effect::LookAtTopEach`]: the picks go to `to`, then the next take
    /// chooses from the cards left (or the rest are put away).
    TakeChain {
        to: Destination,
        next: Vec<kiln_cards::ir::TakeSpec>,
        rest: Vec<ObjectId>,
        order: RestOrder,
    },
}

/// The result of one step.
pub(crate) enum Flow {
    Continue,
    /// The frame put itself back; ask this.
    Decide(PlayerId, DecisionKind, &'static str),
    /// Run this task first, then resume (CR 614.11a: a replaced draw's
    /// actions finish before the sequence continues).
    Yield(Box<Task>),
}

/// The root effect of an ability.
/// Ability indices from here up name a spell's alternative-cost effect
/// (overload, CR 702.96): `ALT_EFFECT_BASE + i` is alternative cost `i`.
pub(crate) const ALT_EFFECT_BASE: u8 = 200;

/// The effect alternative cost `i` of a spell replaces its text with, if any.
pub(crate) fn alt_effect(def: &crate::card::CardDef, i: u8) -> Option<&Effect> {
    def.spell()?
        .alternative_costs
        .get(usize::from(i))?
        .effect
        .as_ref()
}

/// The ability index of a dashed permanent's delayed "return it to its
/// owner's hand" (CR 702.109a).
pub(crate) const DASH_RETURN: u8 = 255;

static DASH_RETURN_EFFECT: Effect = Effect::Move {
    what: ObjectSet::One(ObjectRef::This),
    to: Destination::Hand,
    under_owners: false,
};

/// The ability index of a blitzed permanent's delayed "sacrifice the
/// permanent this spell becomes at the beginning of the next end step"
/// (CR 702.152a).
pub(crate) const BLITZ_SACRIFICE: u8 = 241;

static BLITZ_SACRIFICE_EFFECT: Effect = Effect::Sacrifice {
    who: PlayerRef::You,
    what: ObjectSet::One(ObjectRef::This),
};

/// Suspend's upkeep trigger and last-counter trigger (CR 702.62a), as
/// pseudo abilities of the suspended card.
pub(crate) const SUSPEND_UPKEEP: u8 = 254;
pub(crate) const SUSPEND_CAST: u8 = 253;
/// Cipher's granted trigger (CR 702.99a), as a pseudo ability of the
/// encoded card: "you may copy the encoded card and you may cast the copy
/// without paying its mana cost".
pub(crate) const CIPHER_CAST: u8 = 252;
/// Apple of Eden's "its owner draws a card" when a card is played or cast
/// through its permission, as a pseudo ability of that card.
pub(crate) const OWNER_DRAWS: u8 = 251;
/// Rebound's "you may cast this card from exile without paying its mana
/// cost" at its controller's next upkeep (CR 702.88a).
pub(crate) const REBOUND_CAST: u8 = 249;
static REBOUND_CAST_EFFECT: std::sync::LazyLock<Effect> = std::sync::LazyLock::new(|| {
    Effect::May(Box::new(Effect::Cast {
        what: ObjectSet::One(ObjectRef::This),
        without_paying: true,
    }))
});
/// Madness's trigger (CR 702.35a): "its owner may cast it by paying [cost]
/// rather than paying its mana cost. If that player doesn't, they put this
/// card into their graveyard."
pub(crate) const MADNESS_CAST: u8 = 248;
static MADNESS_CAST_EFFECT: std::sync::LazyLock<Effect> =
    std::sync::LazyLock::new(|| Effect::IfDoes {
        who: PlayerRef::You,
        action: Box::new(Effect::CastForMadness),
        then: Box::new(Effect::Seq(Vec::new())),
        otherwise: Some(Box::new(Effect::Move {
            what: ObjectSet::One(ObjectRef::This),
            to: Destination::Graveyard,
            under_owners: false,
        })),
    });
/// Warp's delayed "exile the permanent this spell becomes at the beginning
/// of the next end step. Its owner may cast this card after the current
/// turn has ended for as long as it remains exiled" (CR 702.185a).
pub(crate) const WARP_EXILE: u8 = 247;
static WARP_EXILE_EFFECT: std::sync::LazyLock<Effect> = std::sync::LazyLock::new(|| {
    Effect::Escape(kiln_cards::ir::Escape {
        function: "warp_exile".into(),
        text: "exile this permanent; its owner may cast it after this turn while it remains exiled"
            .into(),
    })
});
/// Unearth's delayed "exile it at the beginning of the next end step" (CR 702.84a).
pub(crate) const UNEARTH_EXILE: u8 = 250;
static UNEARTH_EXILE_EFFECT: Effect = Effect::Exile {
    what: ObjectSet::One(ObjectRef::This),
    face_down: false,
    remember: None,
};
static OWNER_DRAWS_EFFECT: Effect = Effect::Draw {
    who: PlayerRef::Triggering,
    amount: Quantity::Fixed(1),
};
static CIPHER_CAST_EFFECT: std::sync::LazyLock<Effect> = std::sync::LazyLock::new(|| {
    Effect::May(Box::new(Effect::Seq(vec![
        Effect::CopyCard {
            what: ObjectSet::One(ObjectRef::This),
            remember: "cipher_copy".into(),
        },
        Effect::Cast {
            what: ObjectSet::One(ObjectRef::Remembered("cipher_copy".into())),
            without_paying: true,
        },
    ])))
});
static SUSPEND_UPKEEP_EFFECT: std::sync::LazyLock<Effect> = std::sync::LazyLock::new(|| {
    Effect::Escape(kiln_cards::ir::Escape {
        function: "suspend_upkeep".into(),
        text: "remove a time counter from this suspended card".into(),
    })
});
/// "You may play it without paying its mana cost if able. If you don't, it
/// remains exiled. If you cast a creature spell this way, it gains haste."
static SUSPEND_CAST_EFFECT: std::sync::LazyLock<Effect> = std::sync::LazyLock::new(|| {
    Effect::May(Box::new(Effect::Seq(vec![
        Effect::Cast {
            what: ObjectSet::One(ObjectRef::This),
            without_paying: true,
        },
        Effect::Escape(kiln_cards::ir::Escape {
            function: "suspend_haste".into(),
            text: "a creature spell cast this way gains haste".into(),
        }),
    ])))
});

/// Learn's rummage (CR 701.48a). Commander games use no sideboards
/// (CR 903.5e), so there is no Lesson card outside the game to reveal.
static LEARN_EFFECT: std::sync::LazyLock<Effect> = std::sync::LazyLock::new(|| Effect::IfDoes {
    who: PlayerRef::You,
    action: Box::new(Effect::Discard {
        who: PlayerRef::You,
        what: kiln_cards::ir::DiscardSpec::Chosen {
            count: Quantity::Fixed(1),
            filter: kiln_cards::ir::ObjectFilter::default(),
        },
    }),
    then: Box::new(Effect::Draw {
        who: PlayerRef::You,
        amount: Quantity::Fixed(1),
    }),
    otherwise: None,
});

pub(crate) fn root(pool: &CardPool, a: AbilityRef) -> Option<&Effect> {
    if a.ability == DASH_RETURN {
        return Some(&DASH_RETURN_EFFECT);
    }
    if a.ability == WARP_EXILE {
        return Some(&WARP_EXILE_EFFECT);
    }
    if a.ability == BLITZ_SACRIFICE {
        return Some(&BLITZ_SACRIFICE_EFFECT);
    }
    if a.ability == SUSPEND_UPKEEP {
        return Some(&SUSPEND_UPKEEP_EFFECT);
    }
    if a.ability == SUSPEND_CAST {
        return Some(&SUSPEND_CAST_EFFECT);
    }
    if a.ability == CIPHER_CAST {
        return Some(&CIPHER_CAST_EFFECT);
    }
    if a.ability == OWNER_DRAWS {
        return Some(&OWNER_DRAWS_EFFECT);
    }
    if a.ability == UNEARTH_EXILE {
        return Some(&UNEARTH_EXILE_EFFECT);
    }
    if a.ability == REBOUND_CAST {
        return Some(&REBOUND_CAST_EFFECT);
    }
    if a.ability == MADNESS_CAST {
        return Some(&MADNESS_CAST_EFFECT);
    }
    if a.ability >= ALT_EFFECT_BASE {
        return alt_effect(pool.get(a.def), a.ability - ALT_EFFECT_BASE);
    }
    match pool.get(a.def).abilities.get(a.ability as usize)? {
        Ability::Spell(s) => Some(&s.effect),
        Ability::Activated(x) => Some(&x.effect),
        Ability::Triggered(t) => Some(&t.effect),
        Ability::Replacement(r) => Some(&r.instead),
        Ability::OpeningHand(o) => Some(&o.effect),
        _ => None,
    }
}

/// CR 400.7j: when an effect moves its own source to a public zone, later
/// parts of the effect find the new object ("this").
fn follow_source(ctx: &mut EffectCtx, old: ObjectId, new: Option<ObjectId>, to: ZoneId) {
    if let Some(new) = new
        && ctx.source == old
        && !matches!(to, ZoneId::Hand(_) | ZoneId::Library(_))
    {
        ctx.source = new;
    }
}

/// CR 400.7j: an object an effect moved to a public zone can be found by
/// other parts of that effect, so a remembered object follows the move.
fn follow_remembered(ctx: &mut EffectCtx, old: ObjectId, new: Option<ObjectId>, to: ZoneId) {
    let Some(new) = new else { return };
    if matches!(to, ZoneId::Hand(_) | ZoneId::Library(_)) {
        // "if another Desert was returned this way" (Arid Archway) asks
        // about the card the effect itself returned to hand. The source
        // returning itself isn't "another" one, so it stays unfollowed.
        if matches!(to, ZoneId::Hand(_)) && old != ctx.source {
            for (_, ids) in ctx.remembered.iter_mut().filter(|(k, _)| k == "returned") {
                for id in ids.iter_mut().filter(|id| **id == old) {
                    *id = new;
                }
            }
        }
        return;
    }
    for (_, ids) in &mut ctx.remembered {
        for id in ids.iter_mut() {
            if *id == old {
                *id = new;
            }
        }
    }
    // So does a target: "return target creature card … to the battlefield.
    // That creature gains haste" (CR 400.7j).
    for slot in &mut ctx.targets {
        for t in slot.iter_mut() {
            if *t == Target::Object(old) {
                *t = Target::Object(new);
            }
        }
    }
}

/// The hybrid or Phyrexian symbols of a mana string, in order (CR 107.4e-f).
fn open_symbols(s: &str) -> Vec<kiln_types::ManaSymbol> {
    s.parse::<kiln_types::ManaCost>()
        .map(|c| {
            c.symbols()
                .iter()
                .filter(|x| !crate::cast::symbol_options(x).is_empty())
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// Every way to pay a mana string's hybrid and Phyrexian symbols: the plain
/// mana left and the life paid (CR 107.4e-f, 119.4).
fn symbol_combos(s: &str) -> Vec<(String, i64)> {
    let Ok(cost) = s.parse::<kiln_types::ManaCost>() else {
        return Vec::new();
    };
    let mut combos: Vec<(String, i64)> = vec![(String::new(), 0)];
    for sym in cost.symbols() {
        let options = crate::cast::symbol_options(sym);
        if options.is_empty() {
            for c in &mut combos {
                c.0.push_str(&sym.to_string());
            }
            continue;
        }
        combos = combos
            .iter()
            .flat_map(|(m, l)| {
                options.iter().map(move |o| match o {
                    SymbolPay::Mana(t) => (format!("{m}{}", t.symbol()), *l),
                    SymbolPay::TwoGeneric => (format!("{m}{{2}}"), *l),
                    SymbolPay::TwoLife => (m.clone(), l + 2),
                })
            })
            .collect();
    }
    combos
}

/// Pays the first open symbol of mana part `i` as `o`: the part keeps the
/// rest; 2 life becomes a life payment right after it.
fn pay_first_symbol(parts: &mut Vec<CostPart>, i: usize, o: SymbolPay) {
    let Some(CostPart::Mana(s)) = parts.get(i) else {
        return;
    };
    let Ok(cost) = s.parse::<kiln_types::ManaCost>() else {
        return;
    };
    let mut out = String::new();
    let mut done = false;
    let mut life = false;
    for sym in cost.symbols() {
        if !done && !crate::cast::symbol_options(sym).is_empty() {
            done = true;
            match o {
                SymbolPay::Mana(t) => out.push_str(t.symbol()),
                SymbolPay::TwoGeneric => out.push_str("{2}"),
                SymbolPay::TwoLife => life = true,
            }
        } else {
            out.push_str(&sym.to_string());
        }
    }
    if out.is_empty() {
        out.push_str("{0}");
    }
    parts[i] = CostPart::Mana(out);
    if life {
        parts.insert(i + 1, CostPart::PayLife(Quantity::Fixed(2)));
    }
}

/// Child `i` of an effect node; the numbering matches [`Frame`] paths.
fn child(e: &Effect, i: u8) -> Option<&Effect> {
    let i = usize::from(i);
    match e {
        Effect::Seq(v) => v.get(i),
        Effect::Learn => (i == 0).then_some(&*LEARN_EFFECT),
        Effect::Modal { modes, .. } => modes.get(i),
        Effect::Vote { choices, .. } => choices.get(i).map(|c| &c.per_vote),
        Effect::May(x)
        | Effect::Unless { effect: x, .. }
        | Effect::ForEachPlayer { effect: x, .. }
        | Effect::ForEachObject { effect: x, .. }
        | Effect::WhileSourceTapped { effect: x, .. }
        | Effect::WithX { effect: x, .. }
        | Effect::AsPlayer { effect: x, .. }
        | Effect::Delayed { effect: x, .. } => (i == 0).then_some(&**x),
        Effect::IfDoes {
            action,
            then,
            otherwise,
            ..
        } => match i {
            0 => Some(action),
            1 => Some(then),
            2 => otherwise.as_deref(),
            _ => None,
        },
        Effect::If {
            then, otherwise, ..
        } => match i {
            0 => Some(then),
            1 => otherwise.as_deref(),
            _ => None,
        },
        Effect::ExchangeControl { otherwise, .. } => (i == 0).then_some(otherwise.as_deref()?),
        Effect::ExtraTurn { at_end, .. } => (i == 0).then_some(at_end.as_deref()?),
        Effect::Repeat(x) | Effect::AnyNumberOfTimes(x) => (i == 0).then_some(&**x),
        Effect::FlipCoin { won, lost } => match i {
            0 => Some(won),
            1 => Some(lost),
            _ => None,
        },
        _ => None,
    }
}

fn node<'p>(pool: &'p CardPool, a: AbilityRef, path: &[u8]) -> Option<&'p Effect> {
    path.iter().try_fold(root(pool, a)?, |e, i| child(e, *i))
}

fn with(path: &Path, i: u8) -> Path {
    let mut p = path.clone();
    p.push(i);
    p
}

/// The colors of [`Color::ALL`] as stored in variables.
fn color_index(c: Color) -> i64 {
    Color::ALL
        .iter()
        .position(|x| *x == c)
        .map_or(0, |i| i as i64)
}

/// Distinct mana outcomes of a mana spec (fixed amounts only; see `support`).
pub(crate) fn mana_bags(spec: &ManaSpec) -> Vec<ManaBag> {
    let Ok(alternatives) = crate::card::mana_output(spec) else {
        return Vec::new();
    };
    crate::card::expand_bags(&alternatives).into_vec()
}

/// A mana-only cost from its symbols (generic, colored and {C}; see `support`).
pub(crate) fn mana_req(s: &str) -> CostReq {
    s.parse::<ManaCost>()
        .map(|c| CostReq::from_cost(&c))
        .unwrap_or_default()
}

/// Whether a mana cost string uses only symbols [`CostReq`] can express.
pub(crate) fn simple_mana(s: &str) -> bool {
    s.parse::<ManaCost>().is_ok_and(|c| {
        c.symbols().iter().all(|sym| {
            matches!(
                sym,
                ManaSymbol::Generic(_) | ManaSymbol::Colored(_) | ManaSymbol::Colorless
            )
        })
    })
}

impl Game {
    // ---- the task --------------------------------------------------------

    pub(crate) fn effect_step(&mut self, mut t: Box<EffectTask>) {
        loop {
            // CR 508.4: creatures put onto the battlefield attacking choose
            // what they attack before the effect goes on.
            if !t.ctx.entered_attacking.is_empty() {
                for id in std::mem::take(&mut t.ctx.entered_attacking)
                    .into_iter()
                    .rev()
                {
                    t.frames.push(Frame::EnterAttacking {
                        creature: id,
                        only: None,
                    });
                }
            }
            let Some(frame) = t.frames.pop() else {
                break;
            };
            match self.exec_frame(&mut t, frame) {
                Flow::Continue => {}
                Flow::Decide(player, kind, cr) => {
                    self.tasks.push(Task::Effect(t));
                    self.decide(player, kind, cr);
                    return;
                }
                Flow::Yield(task) => {
                    self.tasks.push(Task::Effect(t));
                    self.tasks.push(*task);
                    return;
                }
            }
            if self.result.is_some() {
                return;
            }
        }
    }

    pub(crate) fn effect_answer(
        &mut self,
        mut t: Box<EffectTask>,
        kind: DecisionKind,
        option: usize,
    ) {
        let frame = t
            .frames
            .pop()
            .unwrap_or_else(|| unreachable!("an effect decision always has its frame on top"));
        // CR 903.9b: recorded, then the frame runs again and makes the move.
        if let DecisionKind::CommanderZone { commander, .. } = kind {
            self.commander_answer(commander, option == 1);
            t.frames.push(frame);
            self.tasks.push(Task::Effect(t));
            return;
        }
        // CR 303.4f: likewise for what an entering Aura enchants.
        if matches!(frame, Frame::Place { .. })
            && let DecisionKind::ChooseCard {
                source,
                purpose: CardPurpose::Enchant,
                cards,
            } = &kind
        {
            if let Some(Some(h)) = cards.get(option) {
                self.entering_hosts.push((*source, Target::Object(*h)));
            }
            t.frames.push(frame);
            self.tasks.push(Task::Effect(t));
            return;
        }
        // CR 614.12: likewise for "as this enters, choose".
        if matches!(frame, Frame::Place { .. } | Frame::ReturnAttached { .. })
            && matches!(
                kind,
                DecisionKind::ChooseColor { .. }
                    | DecisionKind::ChooseNumber { .. }
                    | DecisionKind::ChooseCreatureType { .. }
                    | DecisionKind::ChooseName { .. }
                    | DecisionKind::ChoosePlayer { .. }
            )
        {
            self.record_entering_choice(&kind, option);
            t.frames.push(frame);
            self.tasks.push(Task::Effect(t));
            return;
        }
        match (frame, kind) {
            (Frame::Ask { kind, node, .. }, DecisionKind::Optional { .. }) => {
                let yes = option == 1;
                let pool = Arc::clone(&self.pool);
                let e = node_or_unreachable(&pool, t.ctx.ability, &node);
                match (kind, e) {
                    (OptionalKind::May, _) => {
                        if yes {
                            t.frames.push(Frame::Run(with(&node, 0)));
                        }
                    }
                    // "As many times as you choose": the process, then the
                    // node again (which asks only while it can be done).
                    (OptionalKind::Repeat, Effect::AnyNumberOfTimes(_)) => {
                        if yes {
                            t.frames.push(Frame::Run(node.clone()));
                            t.frames.push(Frame::Run(with(&node, 0)));
                        }
                    }
                    (OptionalKind::Repeat, _) => {
                        // Again: the process, then the question.
                        if yes {
                            t.frames.push(Frame::Ask {
                                who: t.ctx.controller,
                                kind: OptionalKind::Repeat,
                                node: node.clone(),
                            });
                            t.frames.push(Frame::Run(with(&node, 0)));
                        }
                    }
                    (OptionalKind::IfDoes, _) => {
                        t.frames.push(Frame::IfDoesThen {
                            node: node.clone(),
                            did: yes,
                        });
                        if yes {
                            t.frames.push(Frame::Run(with(&node, 0)));
                        }
                    }
                    (OptionalKind::PayUnless, Effect::Unless { payer, cost, .. }) => {
                        if yes {
                            let who = self.player_ref(&t.ctx, payer).unwrap_or(t.ctx.controller);
                            t.frames.push(pay_frame(who, &self.krrik_costs(who, cost)));
                        } else {
                            t.frames.push(Frame::Run(with(&node, 0)));
                        }
                    }
                    (OptionalKind::ExploreToGraveyard(card), _) => {
                        let owner = self.obj(card).map(|o| o.owner);
                        if yes
                            && let Some(owner) = owner
                            && self.player(owner).library.last() == Some(&card)
                        {
                            self.fx_move(&mut t.ctx, card, ZoneId::Graveyard(owner), true);
                        }
                    }
                    (OptionalKind::Proliferate(p), _) => {
                        if yes && self.in_game(p) {
                            if self.player(p).poison > 0 {
                                self.player_mut(p).poison += 1;
                            }
                            if self.energy_of(p) > 0 {
                                self.add_energy(p, 1);
                            }
                        }
                    }
                    (k, e) => unreachable!("optional {k:?} on {e:?}"),
                }
            }
            (Frame::Pay { who, parts, next }, DecisionKind::ChooseSymbolPay { options, .. }) => {
                // Pay the symbol as chosen, then the same part again.
                let mut parts = parts;
                let i = usize::from(next) - 1;
                pay_first_symbol(&mut parts, i, options[option]);
                t.frames.push(Frame::Pay {
                    who,
                    parts,
                    next: next - 1,
                });
            }
            (Frame::Pay { who, parts, next }, DecisionKind::PayMana { plans, .. }) => {
                if let Some(plan) = plans.get(option) {
                    // The plan's activations and spending run before the effect resumes.
                    t.frames.push(Frame::Pay { who, parts, next });
                    self.tasks.push(Task::Effect(t));
                    self.execute_plan(who, plan, None);
                    return;
                } else {
                    let remaining = parts
                        .get(usize::from(next) - 1)
                        .map(|p| self.part_req(&t.ctx, p))
                        .unwrap_or_default();
                    let spell = t.ctx.source;
                    let except = taps_source(&parts).then_some(spell);
                    t.frames.push(Frame::Pay { who, parts, next });
                    self.tasks.push(Task::Effect(t));
                    self.tasks.push(Task::ManualPay(ManualPayTask {
                        spell,
                        payer: who,
                        remaining,
                        except,
                    }));
                    return;
                }
            }
            (Frame::Pick(mut p), DecisionKind::ChooseCard { cards, .. }) => match cards[option] {
                None => self.finish_pick(&mut t, p),
                Some(id) => {
                    p.candidates.retain(|c| *c != id);
                    // "different names": no other card with the picked one's name.
                    if matches!(
                        p.then,
                        AfterPick::Search {
                            different_names: true,
                            ..
                        }
                    ) && let Some(def) = self.obj(id).map(|o| o.def)
                    {
                        p.candidates
                            .retain(|c| self.obj(*c).is_some_and(|o| o.def != def));
                        p.max = p
                            .max
                            .min(u32::try_from(p.candidates.len()).unwrap_or(u32::MAX) + 1);
                    }
                    // CR 201.2a: the rest must not share the picked one's name.
                    if matches!(p.then, AfterPick::SacrificeDistinct)
                        && let Some(name) = self.object_name(id).map(str::to_owned)
                    {
                        p.candidates
                            .retain(|c| self.object_name(*c).is_some_and(|n| n != name));
                    }
                    p.max -= 1;
                    p.min = p.min.saturating_sub(1);
                    match &p.then {
                        AfterPick::PlaceCounted(to, var) => {
                            let to = *to;
                            let who = p.who;
                            let n = t
                                .ctx
                                .vars
                                .iter()
                                .find(|(k, _)| k == var)
                                .map_or(0, |(_, v)| *v);
                            let var = var.clone();
                            set_var(&mut t.ctx, var, n + 1);
                            t.frames.push(Frame::Pick(p));
                            self.place_or_defer(&mut t, id, to, who);
                            self.tasks.push(Task::Effect(t));
                            return;
                        }
                        AfterPick::Place(to) => {
                            let to = *to;
                            let who = p.who;
                            // CR 702.49c: what a returned attacker attacked.
                            if p.purpose == CardPurpose::ReturnToHand
                                && let Some(a) = self.combat.as_ref().and_then(|c| c.attacker(id))
                            {
                                let entry = (t.ctx.source, a.defending, a.planeswalker);
                                self.returned_attackers.retain(|x| x.0 != t.ctx.source);
                                self.returned_attackers.push(entry);
                            }
                            if p.purpose == CardPurpose::ReturnToHand {
                                remember_more(&mut t.ctx, "returned", id);
                            }
                            // "if you put a Cave onto the battlefield this way".
                            if matches!(
                                to,
                                Destination::Battlefield
                                    | Destination::BattlefieldTapped
                                    | Destination::BattlefieldAttacking
                            ) {
                                remember_more(&mut t.ctx, "put_onto_battlefield", id);
                            }
                            t.frames.push(Frame::Pick(p));
                            self.place_or_defer(&mut t, id, to, who);
                            self.tasks.push(Task::Effect(t));
                            return;
                        }
                        AfterPick::ScryBottom => {
                            self.place(&mut t.ctx, id, Destination::BottomOfLibrary, p.who);
                        }
                        AfterPick::SurveilGraveyard => {
                            self.place(&mut t.ctx, id, Destination::Graveyard, p.who);
                        }
                        _ => p.picked.push(id),
                    }
                    t.frames.push(Frame::Pick(p));
                }
            },
            (Frame::Mana { who, options }, DecisionKind::ChooseMana { .. }) => {
                let ctx = t.ctx.clone();
                self.mana_added(&ctx, who, &options[option]);
            }
            // CR 115.7a: a mandatory change takes `options[option]`.
            (
                Frame::ChangeTargetsMust { item, index, .. },
                DecisionKind::ChangeTarget { options, .. },
            ) => {
                if let Some(pos) = self.stack_position(item)
                    && let Some(t) = self.stack[pos].targets.get_mut(usize::from(index))
                {
                    *t = options[option];
                }
            }
            // CR 115.7d: change this target, or keep it and offer the next.
            (
                Frame::ChangeATarget {
                    item,
                    index,
                    rest,
                    to,
                    chooser,
                },
                DecisionKind::ChangeTarget { .. },
            ) => {
                if option > 0 {
                    self.set_item_target(item, index, Target::Object(to));
                } else if let Some((&next, more)) = rest.split_first() {
                    t.frames.push(Frame::ChangeATarget {
                        item,
                        index: next,
                        rest: more.to_vec(),
                        to,
                        chooser,
                    });
                }
            }
            // CR 707.10c: option 0 keeps the target.
            (
                Frame::ChangeTargets { item, index, .. },
                DecisionKind::ChangeTarget { options, .. },
            ) => {
                if option > 0
                    && let Some(pos) = self.stack_position(item)
                    && let Some(t) = self.stack[pos].targets.get_mut(usize::from(index))
                {
                    *t = options[option - 1];
                }
            }
            (Frame::Choose { who, store, .. }, kind) => {
                let text = match kind {
                    DecisionKind::ChooseName { names, .. } => {
                        let name = names[option];
                        t.ctx.names.retain(|(k, _)| *k != store);
                        t.ctx.names.push((store, name));
                        name.map_or_else(
                            || "a name not in this game".to_owned(),
                            |d| self.def(d).name.clone(),
                        )
                    }
                    k @ DecisionKind::ChooseNumber { .. } => {
                        let n = k.number_at(option);
                        set_var(&mut t.ctx, store, n);
                        n.to_string()
                    }
                    DecisionKind::ChooseColor { colors, .. } => match colors.get(option) {
                        Some(&c) => {
                            set_var(&mut t.ctx, store, color_index(c));
                            format!("{c:?}")
                        }
                        // The "colorless" option (CR 105.2c).
                        None => {
                            set_var(&mut t.ctx, store, 5);
                            "Colorless".to_owned()
                        }
                    },
                    DecisionKind::ChoosePlayer { players, .. } => {
                        let p = players[option];
                        set_var(&mut t.ctx, store, i64::from(p.0));
                        p.to_string()
                    }
                    // "of the chosen type" reads the source's choice.
                    DecisionKind::ChooseCreatureType { types, .. } => {
                        let i = i64::try_from(option).unwrap_or(0);
                        let source = t.ctx.source;
                        self.object_vars
                            .retain(|v| !(v.0 == source && v.1 == store));
                        self.object_vars.push((source, store.clone(), i));
                        set_var(&mut t.ctx, store, i);
                        types[option].clone()
                    }
                    other => unreachable!("choice frame answered with {other:?}"),
                };
                self.log(Event::Chose {
                    player: who,
                    choice: text,
                });
            }
            (
                Frame::TaintedPact {
                    names,
                    last: Some(card),
                },
                DecisionKind::Optional { .. },
            ) => {
                if option == 1 {
                    // CR 903.9b: a commander's owner may choose the command zone.
                    let who = t.ctx.controller;
                    self.place_or_defer(&mut t, card, Destination::Hand, who);
                } else {
                    t.frames.push(Frame::TaintedPact { names, last: None });
                }
            }
            (
                Frame::Myriad {
                    left,
                    asked: Some(p),
                },
                DecisionKind::Optional { .. },
            ) => {
                t.frames.push(Frame::Myriad { left, asked: None });
                if option == 1 {
                    self.myriad_token(&mut t, p);
                }
            }
            (
                Frame::EnterAttacking { creature, .. },
                DecisionKind::ChooseAttacked {
                    players,
                    planeswalkers,
                    ..
                },
            ) => {
                if let Some(&p) = players.get(option) {
                    self.enter_attacking(creature, p, None);
                } else if let Some(&pw) = planeswalkers.get(option - players.len())
                    && let Some(defending) = self.obj(pw).map(|o| o.controller)
                {
                    self.enter_attacking(creature, defending, Some(pw));
                }
            }
            (
                Frame::Vote {
                    node,
                    voters,
                    next,
                    mut tally,
                    extra,
                },
                DecisionKind::Vote { choices, .. },
            ) => {
                let voter = voters[next];
                let choice = if extra {
                    option.checked_sub(1)
                } else {
                    Some(option)
                };
                if let Some(c) = choice {
                    tally[c] += 1;
                    self.log(Event::Voted {
                        player: voter,
                        choice: choices[c].clone(),
                    });
                }
                // CR 701.38d: the controller's additional vote comes right after.
                let pool = Arc::clone(&self.pool);
                let more = !extra
                    && voter == t.ctx.controller
                    && matches!(
                        self::node(&pool, t.ctx.ability, &node),
                        Some(Effect::Vote {
                            extra_vote: true,
                            ..
                        })
                    );
                t.frames.push(Frame::Vote {
                    node,
                    voters,
                    next: if more { next } else { next + 1 },
                    tally,
                    extra: more,
                });
            }
            // CR 616.1: the chosen replacement applies first.
            (
                Frame::TokenOrder {
                    def,
                    player,
                    mut n,
                    mut extra,
                    mut left,
                    remember,
                    tapped,
                    attacking,
                },
                DecisionKind::ChooseReplacement { .. },
            ) => {
                if option < left.len() {
                    let r = left.remove(option);
                    self.apply_token_rep(def, &mut n, &mut extra, &r);
                }
                t.frames.push(Frame::TokenOrder {
                    def,
                    player,
                    n,
                    extra,
                    left,
                    remember,
                    tapped,
                    attacking,
                });
            }
            // CR 616.1: the chosen counter replacement applies first.
            (
                Frame::CounterOrder {
                    id,
                    kind,
                    mut n,
                    mut left,
                },
                DecisionKind::ChooseReplacement { .. },
            ) => {
                if option < left.len() {
                    let r = left.remove(option);
                    n = crate::counters::apply_counter_rep(n, &r);
                }
                t.frames.push(Frame::CounterOrder { id, kind, n, left });
            }
            (
                Frame::RemoveCountersAmong { who, filter, left },
                DecisionKind::RemoveCounterAmong { options },
            ) => {
                if let Some(&(id, kind)) = options.get(option) {
                    self.remove_counters(id, kind, 1);
                }
                t.frames.push(Frame::RemoveCountersAmong {
                    who,
                    filter,
                    left: left.saturating_sub(1),
                });
            }
            (Frame::TapOrUntap { ids }, DecisionKind::Optional { .. }) => {
                for id in ids {
                    if !self.on_battlefield_now(id) {
                        continue;
                    }
                    if option == 1 {
                        self.untap(id);
                    } else {
                        self.tap(id);
                    }
                }
            }
            (Frame::SylvanCard { card }, DecisionKind::Optional { .. }) => {
                let who = t.ctx.controller;
                if option == 1 {
                    self.lose_life(who, 4);
                } else {
                    // Through `Place`, so a commander's owner gets the CR 903.9b choice.
                    t.frames.push(Frame::Place {
                        ids: vec![card],
                        to: Destination::TopOfLibrary,
                        who,
                    });
                }
            }
            (frame, kind) => unreachable!("effect frame {frame:?} answered with {kind:?}"),
        }
        self.tasks.push(Task::Effect(t));
    }

    fn exec_frame(&mut self, t: &mut EffectTask, frame: Frame) -> Flow {
        match frame {
            Frame::Draws { who, left } => self.draws(t, who, left),
            Frame::ChangeTargets {
                item,
                index,
                chooser,
            } => self.change_targets_step(t, item, index, chooser, false),
            Frame::ChangeTargetsMust {
                item,
                index,
                chooser,
            } => self.change_targets_step(t, item, index, chooser, true),
            Frame::ChangeATarget {
                item,
                index,
                rest,
                to,
                chooser,
            } => {
                if rest.is_empty() {
                    self.set_item_target(item, index, Target::Object(to));
                    return Flow::Continue;
                }
                let Some(pos) = self.stack_position(item) else {
                    return Flow::Continue;
                };
                let Some(&current) = self.stack[pos].targets.get(usize::from(index)) else {
                    return Flow::Continue;
                };
                let spell = self.stack[pos].object;
                t.frames.push(Frame::ChangeATarget {
                    item,
                    index,
                    rest,
                    to,
                    chooser,
                });
                Flow::Decide(
                    chooser,
                    DecisionKind::ChangeTarget {
                        spell,
                        index,
                        current,
                        options: vec![Target::Object(to)],
                        must: false,
                    },
                    "115.7d",
                )
            }
            Frame::TaintedPact { names, last } => self.tainted_pact_step(t, names, last),
            Frame::Myriad {
                mut left,
                asked: None,
            } => {
                while !left.is_empty() {
                    let p = left.remove(0);
                    if self.in_game(p) {
                        t.frames.push(Frame::Myriad {
                            left,
                            asked: Some(p),
                        });
                        return Flow::Decide(
                            t.ctx.controller,
                            DecisionKind::Optional {
                                source: t.ctx.source,
                                kind: OptionalKind::Myriad(p),
                            },
                            "702.116a",
                        );
                    }
                }
                Flow::Continue
            }
            Frame::Myriad { asked: Some(_), .. } => {
                debug_assert!(false, "an asked myriad frame is answered, not run");
                Flow::Continue
            }
            Frame::EnterAttacking { creature, only } => {
                let Some(o) = self.obj(creature).copied() else {
                    return Flow::Continue;
                };
                // CR 506.3b: only under the attacking player's control.
                let active = self.turn.active;
                if o.zone != ZoneId::Battlefield || o.controller != active || self.combat.is_none()
                {
                    return Flow::Continue;
                }
                // CR 802.2: every opponent is a defending player.
                let players: Vec<PlayerId> = self
                    .turn_order_from(active)
                    .into_iter()
                    .filter(|p| *p != active && self.in_game(*p) && only.is_none_or(|q| q == *p))
                    .collect();
                let planeswalkers: Vec<ObjectId> = self
                    .battlefield
                    .iter()
                    .copied()
                    .filter(|id| {
                        self.obj(*id).is_some_and(|x| {
                            x.controller != active && only.is_none_or(|q| q == x.controller)
                        }) && self
                            .chars(*id)
                            .is_some_and(|c| c.is(kiln_types::CardType::Planeswalker))
                    })
                    .collect();
                match (players.as_slice(), planeswalkers.is_empty()) {
                    ([], true) => {}
                    ([only], true) => self.enter_attacking(creature, *only, None),
                    _ => {
                        t.frames.push(Frame::EnterAttacking { creature, only });
                        return Flow::Decide(
                            active,
                            DecisionKind::ChooseAttacked {
                                creature,
                                players,
                                planeswalkers,
                            },
                            "508.4",
                        );
                    }
                }
                Flow::Continue
            }
            Frame::Vote {
                node,
                voters,
                next,
                tally,
                extra,
            } => {
                let pool = Arc::clone(&self.pool);
                let Some(Effect::Vote { choices, .. }) = self::node(&pool, t.ctx.ability, &node)
                else {
                    return Flow::Continue;
                };
                // Players who left the game don't vote (CR 800.4a).
                let mut next = next;
                while voters.get(next).is_some_and(|p| !self.in_game(*p)) {
                    next += 1;
                }
                if let Some(&p) = voters.get(next) {
                    let names = choices.iter().map(|c| c.name.clone()).collect();
                    t.frames.push(Frame::Vote {
                        node,
                        voters,
                        next,
                        tally,
                        extra,
                    });
                    return Flow::Decide(
                        p,
                        DecisionKind::Vote {
                            source: t.ctx.source,
                            choices: names,
                            extra,
                        },
                        "701.38a",
                    );
                }
                // Each vote's effect, in the listed order.
                for (i, n) in tally.iter().enumerate().rev() {
                    let Ok(i) = u8::try_from(i) else { continue };
                    for _ in 0..*n {
                        t.frames.push(Frame::Run(with(&node, i)));
                    }
                }
                Flow::Continue
            }
            Frame::TokenOrder {
                def,
                player,
                mut n,
                mut extra,
                left,
                remember,
                tapped,
                attacking,
            } => {
                if left.iter().any(|r| r.4) && left.iter().any(|r| !r.4) {
                    let options = left.iter().map(|r| (r.0, r.1, r.2)).collect();
                    t.frames.push(Frame::TokenOrder {
                        def,
                        player,
                        n,
                        extra,
                        left,
                        remember,
                        tapped,
                        attacking,
                    });
                    return Flow::Decide(
                        player,
                        DecisionKind::ChooseReplacement { options },
                        "616.1",
                    );
                }
                // One kind left: any order gives the same count.
                for r in &left {
                    self.apply_token_rep(def, &mut n, &mut extra, r);
                }
                let made = self.create_tokens_raw(def, player, n);
                self.create_extra_tokens(player, &extra);
                self.after_tokens(t, &made, remember.as_ref(), tapped, attacking);
                Flow::Continue
            }
            Frame::CounterOrder {
                id,
                kind,
                mut n,
                left,
            } => {
                if left.iter().any(|r| r.4)
                    && left.iter().any(|r| !r.4)
                    && let Some(player) = self.obj(id).map(|o| o.controller)
                {
                    let options = left.iter().map(|r| (r.0, r.1, r.2)).collect();
                    t.frames.push(Frame::CounterOrder { id, kind, n, left });
                    return Flow::Decide(
                        player,
                        DecisionKind::ChooseReplacement { options },
                        "616.1",
                    );
                }
                // One kind left: any order gives the same count.
                for r in &left {
                    n = crate::counters::apply_counter_rep(n, r);
                }
                self.add_counters_raw(id, kind, n);
                Flow::Continue
            }
            Frame::RemoveCountersAmong { who, filter, left } => {
                if left == 0 {
                    return Flow::Continue;
                }
                let mine = self.own_permanents(&t.ctx, who, &filter);
                let options: Vec<(ObjectId, kiln_cards::ir::CounterKind)> = self
                    .counters
                    .iter()
                    .filter(|(o, _, n)| *n > 0 && mine.contains(o))
                    .map(|(o, k, _)| (*o, *k))
                    .collect();
                if options.is_empty() {
                    return Flow::Continue;
                }
                t.frames
                    .push(Frame::RemoveCountersAmong { who, filter, left });
                Flow::Decide(who, DecisionKind::RemoveCounterAmong { options }, "118.3")
            }
            Frame::TapOrUntap { ids } => {
                let source = ids[0];
                t.frames.push(Frame::TapOrUntap { ids });
                Flow::Decide(
                    t.ctx.controller,
                    DecisionKind::Optional {
                        source,
                        kind: OptionalKind::TapOrUntap,
                    },
                    "608.2d",
                )
            }
            Frame::SylvanCard { card } => {
                let who = t.ctx.controller;
                if self.obj(card).is_none_or(|o| o.zone != ZoneId::Hand(who)) {
                    return Flow::Continue;
                }
                // CR 119.4: 4 life can be paid only with at least 4 life.
                if self.player(who).life < 4 {
                    t.frames.push(Frame::Place {
                        ids: vec![card],
                        to: Destination::TopOfLibrary,
                        who,
                    });
                    return Flow::Continue;
                }
                t.frames.push(Frame::SylvanCard { card });
                Flow::Decide(
                    who,
                    DecisionKind::Optional {
                        source: card,
                        kind: OptionalKind::PayUnless,
                    },
                    "119.4",
                )
            }
            Frame::Run(path) => {
                let pool = Arc::clone(&self.pool);
                match node(&pool, t.ctx.ability, &path) {
                    Some(e) => self.exec(t, &path, e),
                    None => Flow::Continue,
                }
            }
            Frame::ForEach {
                body,
                players,
                next,
                outer,
            } => {
                if let Some(&p) = players.get(usize::from(next)) {
                    t.frames.push(Frame::ForEach {
                        body: body.clone(),
                        players,
                        next: next + 1,
                        outer,
                    });
                    t.ctx.each = Some(p);
                    t.frames.push(Frame::Run(body));
                } else {
                    t.ctx.each = outer;
                }
                Flow::Continue
            }
            Frame::ForEachObject {
                body,
                mut left,
                asked,
            } => {
                const NEXT: &str = "each_next";
                let next = if asked {
                    let picked = t
                        .ctx
                        .remembered
                        .iter()
                        .find(|(k, _)| k == NEXT)
                        .and_then(|(_, v)| v.first().copied());
                    t.ctx.remembered.retain(|(k, _)| k != NEXT);
                    picked
                } else if left.len() > 1 {
                    // CR 701.50c: the controller chooses which goes next.
                    let who = t.ctx.controller;
                    t.frames.push(Frame::ForEachObject {
                        body,
                        left: left.clone(),
                        asked: true,
                    });
                    t.frames.push(Frame::Pick(Pick {
                        who,
                        purpose: CardPurpose::Choose,
                        candidates: left.to_vec(),
                        picked: Vec::new(),
                        max: 1,
                        min: 1,
                        then: AfterPick::Remember(NEXT.into()),
                    }));
                    return Flow::Continue;
                } else {
                    left.first().copied()
                };
                t.ctx.remembered.retain(|(k, _)| k != "each_object");
                if let Some(x) = next {
                    left.retain(|y| *y != x);
                    t.frames.push(Frame::ForEachObject {
                        body: body.clone(),
                        left,
                        asked: false,
                    });
                    t.ctx
                        .remembered
                        .push(("each_object".into(), smallvec::smallvec![x]));
                    t.frames.push(Frame::Run(body));
                }
                Flow::Continue
            }
            Frame::Controller(p) => {
                t.ctx.controller = p;
                Flow::Continue
            }
            Frame::Ask { who, kind, node } => {
                let source = t.ctx.source;
                t.frames.push(Frame::Ask { who, kind, node });
                Flow::Decide(who, DecisionKind::Optional { source, kind }, "608.2d")
            }
            Frame::IfDoesThen { node, did } => {
                t.frames
                    .push(Frame::Run(with(&node, if did { 1 } else { 2 })));
                Flow::Continue
            }
            Frame::Pay { who, parts, next } => self.pay_step(t, who, parts, next),
            Frame::ReturnAttached { tapped } => {
                let controller = t.ctx.controller;
                // CR 614.12: "as this enters, choose" before it's put onto the battlefield.
                if let Some(Target::Object(card)) = self.attached_to(t.ctx.source)
                    && self
                        .obj(card)
                        .is_some_and(|o| matches!(o.zone, ZoneId::Graveyard(_)))
                    && let Some((p, kind)) = self.entering_question(card, controller)
                {
                    t.frames.push(Frame::ReturnAttached { tapped });
                    return Flow::Decide(p, kind, "614.12");
                }
                self.return_attached(t.ctx.source, controller, tapped);
                Flow::Continue
            }
            Frame::ClearEnteringExtra => {
                t.ctx.entering_extra = None;
                Flow::Continue
            }
            Frame::Place { ids, to, who } => {
                // CR 903.9b: each commander's owner answers before the move.
                if let Some((owner, kind)) =
                    self.commander_question(ids.iter().copied(), |id| self.destination_zone(id, to))
                {
                    t.frames.push(Frame::Place { ids, to, who });
                    return Flow::Decide(owner, kind, "903.9b");
                }
                // CR 614.12: "as this enters, choose" before it's put onto the battlefield.
                if matches!(
                    to,
                    Destination::Battlefield
                        | Destination::BattlefieldTapped
                        | Destination::BattlefieldAttacking
                ) && let Some((p, kind)) =
                    ids.iter().find_map(|id| self.entering_question(*id, who))
                {
                    t.frames.push(Frame::Place { ids, to, who });
                    return Flow::Decide(p, kind, "614.12");
                }
                // CR 303.4f: an Aura not cast chooses what it enchants as it enters.
                if matches!(
                    to,
                    Destination::Battlefield
                        | Destination::BattlefieldTapped
                        | Destination::BattlefieldAttacking
                ) && let Some((aura, hosts)) = ids.iter().find_map(|id| {
                    self.aura_hosts(*id)
                        .filter(|h| h.len() > 1)
                        .map(|h| (*id, h))
                }) {
                    t.frames.push(Frame::Place { ids, to, who });
                    return Flow::Decide(
                        who,
                        DecisionKind::ChooseCard {
                            source: aura,
                            purpose: CardPurpose::Enchant,
                            cards: hosts.into_iter().map(Some).collect(),
                        },
                        "303.4f",
                    );
                }
                // Auras first: they choose among permanents already there, not
                // ones entering with them (the hosts asked about above).
                let mut ids = ids;
                if matches!(
                    to,
                    Destination::Battlefield
                        | Destination::BattlefieldTapped
                        | Destination::BattlefieldAttacking
                ) {
                    ids.sort_by_key(|id| self.aura_hosts(*id).is_none());
                }
                for id in ids {
                    self.place(&mut t.ctx, id, to, who);
                }
                Flow::Continue
            }
            Frame::Pick(p) => self.pick_step(t, p),
            Frame::ChosenToken { tokens, store } => {
                let i = t
                    .ctx
                    .vars
                    .iter()
                    .find(|(k, _)| *k == store)
                    .map_or(0, |(_, v)| *v);
                let def = usize::try_from(i)
                    .ok()
                    .and_then(|i| tokens.get(i))
                    .and_then(|token| self.pool.token(token));
                if let Some(def) = def {
                    let p = t.ctx.controller;
                    self.make_tokens(t, def, p, 1, None, false, false);
                }
                Flow::Continue
            }
            Frame::Mana { who, options } => {
                let source = t.ctx.source;
                t.frames.push(Frame::Mana {
                    who,
                    options: options.clone(),
                });
                Flow::Decide(who, DecisionKind::ChooseMana { source, options }, "106.4")
            }
            Frame::Choose { who, spec, store } => {
                let source = t.ctx.source;
                let kind = match &spec {
                    // Not offered while resolving (support.rs rejects it).
                    ChoiceSpec::BasicLandType => return Flow::Continue,
                    // One of several named options (answered by index).
                    ChoiceSpec::Named(names) => DecisionKind::ChooseCreatureType {
                        source,
                        types: names.clone(),
                    },
                    // "Choose a creature type" while resolving (CR 608.2d, 205.3m).
                    ChoiceSpec::CreatureType => {
                        let types = self.pool.creature_types().to_vec();
                        if types.is_empty() {
                            return Flow::Continue;
                        }
                        DecisionKind::ChooseCreatureType { source, types }
                    }
                    ChoiceSpec::CardName => DecisionKind::ChooseName {
                        source,
                        names: self.nameable(),
                    },
                    ChoiceSpec::NonlandCardName => DecisionKind::ChooseName {
                        source,
                        names: self.nameable_nonland(),
                    },
                    ChoiceSpec::Color => DecisionKind::ChooseColor {
                        source,
                        colors: Color::ALL.to_vec(),
                        colorless: false,
                    },
                    ChoiceSpec::ColorOrColorless => DecisionKind::ChooseColor {
                        source,
                        colors: Color::ALL.to_vec(),
                        colorless: true,
                    },
                    ChoiceSpec::ColorOtherThan(l) => DecisionKind::ChooseColor {
                        source,
                        colors: Color::ALL
                            .iter()
                            .copied()
                            .filter(|c| !l.starts_with(c.letter()))
                            .collect(),
                        colorless: false,
                    },
                    ChoiceSpec::Number { min, max } => DecisionKind::ChooseNumber {
                        source,
                        min: *min,
                        only: Vec::new(),
                        max: *max,
                    },
                    // CR 119.4: a player can pay life only up to their total.
                    ChoiceSpec::LifeAmount => DecisionKind::ChooseNumber {
                        source,
                        min: 0,
                        only: Vec::new(),
                        max: self.player(who).life.max(0),
                    },
                    // CR 119.1: life totals now; ties are all offered.
                    ChoiceSpec::PlayerMostLife => {
                        let most = self
                            .players
                            .iter()
                            .filter(|q| q.in_game())
                            .map(|q| q.life)
                            .max();
                        let players: Vec<PlayerId> = self
                            .players
                            .iter()
                            .filter(|q| q.in_game() && Some(q.life) == most)
                            .map(|q| q.id)
                            .collect();
                        if players.is_empty() {
                            return Flow::Continue;
                        }
                        DecisionKind::ChoosePlayer { source, players }
                    }
                    ChoiceSpec::Opponent => {
                        let players: Vec<PlayerId> = self
                            .players
                            .iter()
                            .filter(|p| p.in_game() && p.id != who)
                            .map(|p| p.id)
                            .collect();
                        if players.is_empty() {
                            return Flow::Continue;
                        }
                        DecisionKind::ChoosePlayer { source, players }
                    }
                };
                t.frames.push(Frame::Choose { who, spec, store });
                Flow::Decide(who, kind, "608.2d")
            }
        }
    }

    /// CR 201.4: names of cards (never tokens) in this game's pool, then "a name not in this game".
    pub(crate) fn nameable(&self) -> Vec<Option<DefId>> {
        let mut v: Vec<Option<DefId>> = self
            .pool
            .iter()
            .filter(|(_, d)| !d.token)
            .map(|(id, _)| Some(id))
            .collect();
        v.push(None);
        v
    }

    /// [`Game::nameable`] without land cards' names ("choose a nonland card
    /// name", Phyrexian Revoker). `None` (a name outside the pool) stays: such
    /// a name may well be a nonland card's.
    pub(crate) fn nameable_nonland(&self) -> Vec<Option<DefId>> {
        let mut v: Vec<Option<DefId>> = self
            .pool
            .iter()
            .filter(|(_, d)| {
                !d.token && !d.type_line.card_types.contains(&kiln_types::CardType::Land)
            })
            .map(|(id, _)| Some(id))
            .collect();
        v.push(None);
        v
    }

    // ---- executing one node ----------------------------------------------

    #[allow(clippy::too_many_lines)]
    /// "[objects] become a P/T [colors] [types] … until end of turn" (CR
    /// 613.1d-e, 613.4b, 611.2c). Out of [`Game::exec`] to keep its stack frame
    /// small.
    #[inline(never)]
    fn apply_become(&mut self, ctx: &EffectCtx, e: &Effect) {
        let Effect::Become {
            what,
            base_pt,
            add_subtypes,
            add_types,
            remove_types,
            permanent,
            colors,
            x_pt,
            all_creature_types,
        } = e
        else {
            return;
        };
        let duration = if *permanent {
            crate::layers::Duration::Permanent
        } else {
            self.dur(ctx, crate::layers::Duration::EndOfTurn)
        };
        // CR 611.2c: the affected set is locked in now.
        let affected: SmallVec<[ObjectId; 4]> = self
            .set_now(ctx, what)
            .into_iter()
            .filter(|id| self.on_battlefield_now(*id))
            .collect();
        if !affected.is_empty() {
            if let Some(cs) = *colors {
                self.add_effect(
                    affected.clone(),
                    crate::layers::LayerEffect::SetColors(cs),
                    duration,
                );
            }
            // "An X/X …, where X is …": X was counted as the effect began.
            let base_pt = if *x_pt {
                let x = i32::try_from(ctx.x).unwrap_or(i32::MAX);
                Some([x, x])
            } else {
                *base_pt
            };
            if let Some([power, toughness]) = base_pt {
                self.add_effect(
                    affected.clone(),
                    crate::layers::LayerEffect::SetBasePt { power, toughness },
                    duration,
                );
            }
            for w in add_types {
                if let Some(ct) = kiln_types::CardType::ALL
                    .iter()
                    .find(|ct| ct.word().eq_ignore_ascii_case(w))
                {
                    self.add_effect(
                        affected.clone(),
                        crate::layers::LayerEffect::AddType(*ct),
                        duration,
                    );
                }
            }
            for st in add_subtypes {
                self.add_effect(
                    affected.clone(),
                    crate::layers::LayerEffect::AddSubtype(st.clone()),
                    duration,
                );
            }
            // "With all creature types" (Mutavault; CR 205.3m): every creature
            // type in the game, as changeling does (CR 702.73a).
            if *all_creature_types {
                let types = self.pool.creature_types().to_vec();
                for st in types {
                    self.add_effect(
                        affected.clone(),
                        crate::layers::LayerEffect::AddSubtype(st),
                        duration,
                    );
                }
            }
            for w in remove_types {
                if let Some(ct) = kiln_types::CardType::ALL
                    .iter()
                    .find(|ct| ct.word().eq_ignore_ascii_case(w))
                {
                    self.add_effect(
                        affected.clone(),
                        crate::layers::LayerEffect::RemoveType(*ct),
                        duration,
                    );
                }
            }
        }
    }

    fn exec(&mut self, t: &mut EffectTask, path: &Path, e: &Effect) -> Flow {
        match e {
            // "where X is …": counted once, as this part begins.
            Effect::WithX { x, .. } => {
                t.ctx.x = self.amount(&t.ctx, x);
                t.frames.push(Frame::Run(with(path, 0)));
            }
            // CR 611.2b: what the rest creates lasts while the source stays tapped.
            Effect::WhileSourceTapped {
                control,
                control_only,
                ..
            } => {
                set_var(
                    &mut t.ctx,
                    "while_tapped".into(),
                    if *control_only {
                        3
                    } else if *control {
                        2
                    } else {
                        1
                    },
                );
                t.frames.push(Frame::Run(with(path, 0)));
            }
            Effect::Seq(v) => {
                for i in (0..v.len()).rev() {
                    t.frames
                        .push(Frame::Run(with(path, u8::try_from(i).unwrap_or(u8::MAX))));
                }
            }
            Effect::Learn => t.frames.push(Frame::Run(with(path, 0))),
            Effect::Modal { .. } => {
                for m in t.ctx.modes.clone().into_iter().rev() {
                    t.frames.push(Frame::Run(with(path, m)));
                }
            }
            // "You may cast it" isn't asked when it can't be cast (CR 601.2c).
            Effect::May(x)
                if matches!(&**x, Effect::Cast { what, .. } | Effect::CastAndExile { what, .. }
                    if !self
                        .cast_candidates(&t.ctx, what)
                        .iter()
                        .any(|id| self.can_cast_free(t.ctx.controller, *id))) => {}
            Effect::May(_) => {
                t.frames.push(Frame::Ask {
                    who: t.ctx.controller,
                    kind: OptionalKind::May,
                    node: path.clone(),
                });
            }
            Effect::IfDoes { who, action, .. } => {
                let who = self.player_ref(&t.ctx, who).unwrap_or(t.ctx.controller);
                if self.can_do(&t.ctx, who, action) {
                    t.frames.push(Frame::Ask {
                        who,
                        kind: OptionalKind::IfDoes,
                        node: path.clone(),
                    });
                } else {
                    t.frames.push(Frame::IfDoesThen {
                        node: path.clone(),
                        did: false,
                    });
                }
            }
            Effect::If { condition, .. } => {
                let holds = self.condition(&t.ctx, condition);
                t.frames
                    .push(Frame::Run(with(path, if holds { 0 } else { 1 })));
            }
            Effect::Unless { payer, cost, .. } => {
                // CR 118.12: the payer chooses whether to pay, if they can.
                match self.player_ref(&t.ctx, payer) {
                    Some(who) if self.can_pay(&t.ctx, who, cost) => {
                        t.frames.push(Frame::Ask {
                            who,
                            kind: OptionalKind::PayUnless,
                            node: path.clone(),
                        });
                    }
                    _ => t.frames.push(Frame::Run(with(path, 0))),
                }
            }
            Effect::ForEachObject { what, .. } => {
                let left = self.set_now(&t.ctx, what).into_iter().collect();
                t.frames.push(Frame::ForEachObject {
                    body: with(path, 0),
                    left,
                    asked: false,
                });
            }
            Effect::ForEachPlayer { players, .. } => {
                // CR 101.4: APNAP order.
                let players = self
                    .turn_order_from(self.turn.active)
                    .into_iter()
                    .filter(|p| self.player_rel(*players, t.ctx.controller, *p))
                    .collect();
                t.frames.push(Frame::ForEach {
                    body: with(path, 0),
                    players,
                    next: 0,
                    outer: t.ctx.each,
                });
            }
            Effect::Pay { who, cost } => {
                if let Some(who) = self.player_ref(&t.ctx, who)
                    && self.can_pay(&t.ctx, who, cost)
                {
                    t.frames.push(pay_frame(who, &self.krrik_costs(who, cost)));
                }
            }
            Effect::PreventAllCombatDamage => {
                self.prevention.push((None, u32::MAX, true));
            }
            // A shield for each player, ending in the cleanup step with the
            // rest (CR 615.1a, 514.2).
            Effect::PreventAllCombatDamageToPlayers => {
                let players: Vec<PlayerId> = self.players.iter().map(|p| p.id).collect();
                for p in players {
                    self.prevention
                        .push((Some(Target::Player(p)), u32::MAX, true));
                }
            }
            Effect::PreventDamage { target, amount } => {
                let n = amount.as_ref().map_or(u32::MAX, |q| self.amount(&t.ctx, q));
                if let Some(&to) = t
                    .ctx
                    .targets
                    .get(usize::from(*target))
                    .and_then(|s| s.first())
                    && n > 0
                {
                    self.prevention.push((Some(to), n, false));
                }
            }
            // The other object deals the damage (CR 120.1); an illegal or
            // departed source deals none (CR 608.2b).
            Effect::DealDamageFrom { from, to, amount } => {
                let amount = self.amount(&t.ctx, amount);
                if let Some(source) = self.object_ref(&t.ctx, from)
                    && self.on_battlefield_now(source)
                {
                    for target in self.recipients(&t.ctx, to) {
                        self.deal_damage(source, target, amount, false);
                    }
                }
            }
            // CR 701.37a: only once; the counters, then the designation.
            Effect::Monstrosity(n) => {
                let id = t.ctx.source;
                let d = kiln_cards::ir::Designation::Monstrous;
                if self.on_battlefield_now(id) && !self.designations.contains(&(id, d)) {
                    let n = self.amount(&t.ctx, n);
                    self.add_counters(id, kiln_cards::ir::CounterKind::PlusOne, n);
                    self.designations.push((id, d));
                    self.log(Event::BecameMonstrous { object: id });
                }
            }
            Effect::ExileIfDiesThisTurn(what) => {
                for id in self.set_now(&t.ctx, what) {
                    if self.on_battlefield_now(id) && !self.exile_if_dies.contains(&id) {
                        self.exile_if_dies.push(id);
                    }
                }
            }
            Effect::Exploited => {
                self.log(Event::Exploited {
                    object: t.ctx.source,
                    def: t.ctx.ability.def,
                    controller: t.ctx.controller,
                });
            }
            Effect::Designate(d) => {
                let id = t.ctx.source;
                if self.on_battlefield_now(id) && !self.designations.contains(&(id, *d)) {
                    self.designations.push((id, *d));
                }
            }
            Effect::CreateTokenSized {
                token,
                size,
                controller,
            } => {
                let n = i32::try_from(self.quantity(&t.ctx, size).max(0)).unwrap_or(i32::MAX);
                if let (Some(def), Some(p)) =
                    (self.pool.token(token), self.player_ref(&t.ctx, controller))
                {
                    // CR 707.9b: X/X is part of its copiable values.
                    for id in self.create_tokens(def, p, 1) {
                        if let Some(mut cv) = self.copiable_values(id) {
                            cv.extra.base_pt = Some((n, n));
                            self.add_copy_effect(id, cv);
                        }
                    }
                }
            }
            Effect::SacrificeAnyNumber(filter) => {
                let who = t.ctx.controller;
                let candidates = self.own_permanents(&t.ctx, who, filter);
                let n = u32::try_from(candidates.len()).unwrap_or(u32::MAX);
                // CR 701.21a: none is a legal number too.
                t.ctx.remembered.retain(|(k, _)| k != "sacrificed");
                t.frames.push(Frame::Pick(Pick {
                    who,
                    purpose: CardPurpose::Sacrifice,
                    candidates,
                    picked: Vec::new(),
                    max: n,
                    min: 0,
                    then: AfterPick::Sacrifice,
                }));
                return Flow::Continue;
            }
            Effect::AttackThisCombatIfAble(what) => {
                for id in self.set_now(&t.ctx, what) {
                    if !self.must_attack_combat.contains(&id) {
                        self.must_attack_combat.push(id);
                    }
                }
            }
            // CR 701.54a, 701.54c-d: the emblem first, then the choice; the
            // Ring tempts you even with no creature to choose.
            Effect::RingTemptsYou => {
                let p = t.ctx.controller;
                self.ring_tempts(p);
                let candidates: Vec<ObjectId> = self
                    .battlefield
                    .iter()
                    .copied()
                    .filter(|id| {
                        self.on_battlefield_now(*id)
                            && self.chars(*id).is_some_and(|c| {
                                c.controller() == p && c.is(kiln_types::CardType::Creature)
                            })
                    })
                    .collect();
                if candidates.is_empty() {
                    self.choose_ring_bearer(p, None);
                } else {
                    t.frames.push(Frame::Pick(exact_pick(
                        p,
                        CardPurpose::Choose,
                        candidates,
                        1,
                        AfterPick::RingBearer(p),
                    )));
                }
            }
            // CR 702.179c-d.
            Effect::IncreaseSpeed(who) => {
                if let Some(p) = self.player_ref(&t.ctx, who) {
                    let s = self.speed_of(p);
                    self.set_speed(p, s.saturating_add(1));
                }
            }
            Effect::AttackThisTurnIfAble(what) => {
                for id in self.set_now(&t.ctx, what) {
                    if !self.must_attack_any.contains(&id) {
                        self.must_attack_any.push(id);
                    }
                }
            }
            Effect::MustAttack { what, player } => {
                if let Some(p) = self.player_ref(&t.ctx, player) {
                    for id in self.set_now(&t.ctx, what) {
                        if !self.must_attack.contains(&(id, p)) {
                            self.must_attack.push((id, p));
                        }
                    }
                }
            }
            Effect::Fight { a, b } => {
                // CR 701.14b: both must still be creatures on the battlefield
                // (an illegal target is gone from the context, CR 608.2b).
                let one = |g: &Self, s: &ObjectSet| {
                    g.set_now(&t.ctx, s).first().copied().filter(|id| {
                        g.on_battlefield_now(*id)
                            && g.chars(*id)
                                .is_some_and(|c| c.is(kiln_types::CardType::Creature))
                    })
                };
                if let (Some(x), Some(y)) = (one(self, a), one(self, b)) {
                    // CR 701.14a, 701.14c: each deals damage equal to its
                    // power to the other, at once (twice its power to itself).
                    let (px, py) = (self.power(x).max(0), self.power(y).max(0));
                    let (px, py) = (
                        u32::try_from(px).unwrap_or(0),
                        u32::try_from(py).unwrap_or(0),
                    );
                    // CR 120.4a, 120.6: the damage `y` is dealt beyond lethal
                    // ("excess damage", The Last Agni Kai); from a
                    // deathtouch source, 1 is lethal (CR 702.2c).
                    let before = self.obj(y).map_or(0, |o| o.damage);
                    let toughness = self.toughness(y);
                    let deathtouch = self.keywords(x).has(crate::card::Keywords::DEATHTOUCH);
                    self.deal_damage(x, Target::Object(y), px, false);
                    let dealt = self.obj(y).map_or(0, |o| o.damage).saturating_sub(before);
                    let room = u32::try_from(i64::from(toughness) - i64::from(before)).unwrap_or(0);
                    let lethal = if room == 0 {
                        0
                    } else if deathtouch {
                        1
                    } else {
                        room
                    };
                    t.ctx.vars.retain(|(k, _)| k != "excess");
                    t.ctx
                        .vars
                        .push(("excess".into(), i64::from(dealt.saturating_sub(lethal))));
                    self.deal_damage(y, Target::Object(x), py, false);
                }
            }
            Effect::DealDamage { to, amount } => {
                let amount = self.amount(&t.ctx, amount);
                let source = t.ctx.source;
                let recipients = self.recipients(&t.ctx, to);
                // CR 120.10: the damage dealt to one permanent beyond what
                // would be lethal, its loyalty or its defense ("if excess
                // damage was dealt to a permanent this way", Bottle-Cap Blast).
                if let [Target::Object(id)] = recipients.as_slice()
                    && self.on_battlefield_now(*id)
                {
                    let id = *id;
                    let lethal = self.excess_threshold(source, id);
                    let dealt = self.deal_damage_counted(source, Target::Object(id), amount, false);
                    let excess = lethal.map_or(0, |l| dealt.saturating_sub(l));
                    t.ctx.vars.retain(|(k, _)| k != "excess");
                    t.ctx.vars.push(("excess".into(), i64::from(excess)));
                    let damaged: SmallVec<[ObjectId; 2]> = if dealt > 0 {
                        smallvec::smallvec![id]
                    } else {
                        SmallVec::new()
                    };
                    t.ctx.remembered.retain(|(k, _)| k != "damaged");
                    t.ctx.remembered.push(("damaged".into(), damaged));
                } else {
                    // "each creature dealt damage this way" (CR 120.10): those
                    // dealt more than 0 after replacement and prevention.
                    let mut damaged: SmallVec<[ObjectId; 2]> = SmallVec::new();
                    for target in recipients {
                        let dealt = self.deal_damage_counted(source, target, amount, false);
                        if let Target::Object(id) = target
                            && dealt > 0
                        {
                            damaged.push(id);
                        }
                    }
                    t.ctx.remembered.retain(|(k, _)| k != "damaged");
                    t.ctx.remembered.push(("damaged".into(), damaged));
                }
            }
            Effect::Destroy(set) | Effect::DestroyNoRegen(set) => {
                // The destroyed permanents leave simultaneously (CR 603.10a).
                let no_regen = matches!(e, Effect::DestroyNoRegen(_));
                let ids = self.set_now(&t.ctx, set);
                self.begin_leaving(&ids);
                let mut n = 0;
                for id in ids {
                    n += i64::from(self.destroy(&mut t.ctx, id, no_regen));
                }
                self.end_leaving();
                // "for each permanent destroyed this way".
                t.ctx.vars.retain(|(k, _)| k != "destroyed");
                t.ctx.vars.push(("destroyed".into(), n));
            }
            Effect::Exile {
                what,
                remember,
                face_down,
            } => {
                let remember = remember.clone();
                let face_down = *face_down;
                if let Some(p) = self.pick_for(t, what, CardPurpose::Exile) {
                    t.frames.push(Frame::Pick(Pick {
                        then: AfterPick::Exile {
                            remember,
                            face_down,
                        },
                        ..p
                    }));
                    return Flow::Continue;
                }
                let ids = self.set_now(&t.ctx, what);
                self.exile_all(&mut t.ctx, &ids, remember, face_down);
            }
            // CR 122.6: each enters with the counters.
            Effect::MoveWithCounters {
                what,
                to,
                under_owners,
                counter,
                amount,
            } => {
                // "put a creature card exiled with ~ onto the battlefield …
                // with a finality counter on it" (Emperor of Bones).
                if let Some(p) = self.pick_for(t, what, purpose_for(*to)) {
                    let n = self.amount(&t.ctx, amount);
                    t.frames.push(Frame::ClearEnteringExtra);
                    t.frames.push(Frame::Pick(Pick {
                        then: AfterPick::Place(*to),
                        ..p
                    }));
                    t.ctx.entering_extra = Some((*counter, n));
                    return Flow::Continue;
                }
                // The usual placement (questions as it enters, CR 614.12),
                // one per owner; the clear runs after every placement.
                let ids = self.set_now(&t.ctx, what);
                t.frames.push(Frame::ClearEnteringExtra);
                if *under_owners {
                    let mut owners: Vec<PlayerId> = ids
                        .iter()
                        .filter_map(|id| self.obj(*id).map(|o| o.owner))
                        .collect();
                    owners.sort_unstable();
                    owners.dedup();
                    for p in owners.into_iter().rev() {
                        let mine = ids
                            .iter()
                            .copied()
                            .filter(|id| self.obj(*id).is_some_and(|o| o.owner == p))
                            .collect();
                        t.frames.push(Frame::Place {
                            ids: mine,
                            to: *to,
                            who: p,
                        });
                    }
                } else {
                    let who = t.ctx.each.unwrap_or(t.ctx.controller);
                    t.frames.push(Frame::Place { ids, to: *to, who });
                }
                let n = self.amount(&t.ctx, amount);
                t.ctx.entering_extra = Some((*counter, n));
            }
            Effect::Move {
                what,
                to,
                under_owners,
            } => {
                let to = *to;
                if let Some(p) = self.pick_for(t, what, purpose_for(to)) {
                    t.frames.push(Frame::Pick(Pick {
                        then: AfterPick::Place(to),
                        ..p
                    }));
                    return Flow::Continue;
                }
                let who = t.ctx.each.unwrap_or(t.ctx.controller);
                // One simultaneous move; commander owners answer first (CR 903.9b).
                let ids = self.set_now(&t.ctx, what);
                if *under_owners {
                    // One move per owner, in seat order.
                    let mut owners: Vec<PlayerId> = ids
                        .iter()
                        .filter_map(|id| self.obj(*id).map(|o| o.owner))
                        .collect();
                    owners.sort_unstable();
                    owners.dedup();
                    for p in owners.into_iter().rev() {
                        let mine = ids
                            .iter()
                            .copied()
                            .filter(|id| self.obj(*id).is_some_and(|o| o.owner == p))
                            .collect();
                        t.frames.push(Frame::Place {
                            ids: mine,
                            to,
                            who: p,
                        });
                    }
                } else if matches!(to, Destination::TopOfLibrary | Destination::BottomOfLibrary)
                    && ids.len() > 1
                    && !self.shuffled_next(&t.ctx, path)
                {
                    // CR 401.4: the owner of cards put on top (or the bottom)
                    // of a library at the same time arranges them.
                    let mut owners: Vec<PlayerId> = ids
                        .iter()
                        .filter_map(|id| self.obj(*id).map(|o| o.owner))
                        .collect();
                    owners.sort_unstable();
                    owners.dedup();
                    for p in owners.into_iter().rev() {
                        let mine: Vec<ObjectId> = ids
                            .iter()
                            .copied()
                            .filter(|id| self.obj(*id).is_some_and(|o| o.owner == p))
                            .collect();
                        if mine.len() < 2 {
                            t.frames.push(Frame::Place { ids: mine, to, who });
                            continue;
                        }
                        let n = u32::try_from(mine.len()).unwrap_or(u32::MAX);
                        t.frames.push(Frame::Pick(Pick {
                            who: p,
                            purpose: if to == Destination::TopOfLibrary {
                                CardPurpose::PutOnTop
                            } else {
                                CardPurpose::PutOnBottom
                            },
                            candidates: mine,
                            picked: Vec::new(),
                            max: n,
                            min: n,
                            then: AfterPick::Place(to),
                        }));
                    }
                } else {
                    t.frames.push(Frame::Place { ids, to, who });
                }
            }
            Effect::Pump {
                what,
                power,
                toughness,
            } => {
                // CR 611.2c: the affected set is locked in now.
                let affected: SmallVec<[ObjectId; 4]> = self
                    .set_now(&t.ctx, what)
                    .into_iter()
                    .filter(|id| self.on_battlefield_now(*id))
                    .collect();
                if !affected.is_empty() {
                    let clamp = |v: i64| {
                        i32::try_from(v).unwrap_or(if v < 0 { i32::MIN } else { i32::MAX })
                    };
                    let (power, toughness) = (
                        clamp(self.quantity(&t.ctx, power)),
                        clamp(self.quantity(&t.ctx, toughness)),
                    );
                    // CR 611.2a: until end of turn, ending in cleanup (CR 514.2).
                    self.add_effect(
                        affected,
                        crate::layers::LayerEffect::ModifyPt { power, toughness },
                        self.dur(&t.ctx, crate::layers::Duration::EndOfTurn),
                    );
                }
            }
            // "reveal a Mountain or Forest card from your hand" (CR 701.20a).
            Effect::Reveal(ObjectSet::ChosenFrom {
                who,
                zone: ZoneName::Hand,
                filter,
                count,
            }) => {
                let Some(p) = self.player_ref(&t.ctx, who) else {
                    return Flow::Continue;
                };
                let n = self.amount(&t.ctx, count);
                let candidates: Vec<ObjectId> = self
                    .player(p)
                    .hand
                    .iter()
                    .copied()
                    .filter(|id| self.matches_card(&t.ctx, *id, filter))
                    .collect();
                t.frames.push(Frame::Pick(exact_pick(
                    p,
                    CardPurpose::Choose,
                    candidates,
                    n,
                    AfterPick::Reveal,
                )));
            }
            Effect::Reveal(what) => {
                let objects = self.set_now(&t.ctx, what);
                if !objects.is_empty() {
                    let player = self.obj(objects[0]).map_or(t.ctx.controller, |o| o.owner);
                    self.log(Event::Revealed { player, objects });
                }
            }
            Effect::RevealUntil {
                who,
                filter,
                found_to,
                rest_to,
            } => {
                if let Some(p) = self.player_ref(&t.ctx, who) {
                    self.reveal_until(t, p, filter, *found_to, *rest_to);
                }
            }
            Effect::Sacrifice { who, what } => {
                let Some(who) = self.player_ref(&t.ctx, who) else {
                    return Flow::Continue;
                };
                if let ObjectSet::ChosenFrom { filter, count, .. } = what {
                    let count = self.amount(&t.ctx, count);
                    let candidates = self.own_sacrificeable(&t.ctx, who, filter);
                    t.frames.push(Frame::Pick(exact_pick(
                        who,
                        CardPurpose::Sacrifice,
                        candidates,
                        count,
                        AfterPick::Sacrifice,
                    )));
                    return Flow::Continue;
                }
                let ids: Vec<ObjectId> = self
                    .set_now(&t.ctx, what)
                    .into_iter()
                    .filter(|id| {
                        self.obj(*id)
                            .is_some_and(|o| o.zone == ZoneId::Battlefield && o.controller == who)
                    })
                    .collect();
                self.sacrifice_all(&mut t.ctx, &ids);
            }
            Effect::Counter(set) => {
                // "Counter that spell or ability" when it is an ability (ward).
                if let (ObjectSet::One(ObjectRef::Triggering), Some(source), Some(ability)) =
                    (set, t.ctx.triggering_object, t.ctx.triggering_ability)
                {
                    self.counter_ability(source, ability);
                    return Flow::Continue;
                }
                // Targeted abilities on the stack (Stifle, CR 701.6b).
                if let ObjectSet::One(ObjectRef::Target(n)) = set {
                    let abilities: Vec<Target> = t
                        .ctx
                        .targets
                        .get(usize::from(*n))
                        .map(|slot| {
                            slot.iter()
                                .copied()
                                .filter(|x| matches!(x, Target::StackAbility { .. }))
                                .collect()
                        })
                        .unwrap_or_default();
                    for a in abilities {
                        if let Some(pos) = self.stack_position(a) {
                            let item = self.stack.remove(pos);
                            self.log(Event::Countered {
                                object: item.object,
                            });
                        }
                    }
                }
                for id in self.set_now(&t.ctx, set) {
                    self.counter(&mut t.ctx, id);
                }
            }
            Effect::CounterAndExile(set) => {
                for id in self.set_now(&t.ctx, set) {
                    self.counter_to(&mut t.ctx, id, Some(ZoneId::Exile));
                }
            }
            // CR 701.6a, 614.1a: on top of its owner's library instead.
            Effect::CounterToTopOfLibrary(set) => {
                for id in self.set_now(&t.ctx, set) {
                    let to = self.obj(id).map(|o| ZoneId::Library(o.owner));
                    self.counter_to(&mut t.ctx, id, to);
                }
            }
            Effect::CastForMadness => {
                let id = t.ctx.source;
                let p = t.ctx.controller;
                if self.obj(id).is_some_and(|o| o.zone == ZoneId::Exile)
                    && let Some(task) =
                        self.cast_resolving(p, id, crate::decision::CastCost::Madness)
                {
                    return Flow::Yield(Box::new(task));
                }
            }
            // CR 702.49a, 702.49c: onto the battlefield tapped and attacking
            // what the returned creature attacked.
            Effect::Ninjutsu => {
                let id = t.ctx.source;
                let target = self
                    .returned_attackers
                    .iter()
                    .position(|x| x.0 == id)
                    .map(|i| self.returned_attackers.remove(i));
                if let Some((_, defending, planeswalker)) = target
                    && self
                        .obj(id)
                        .is_some_and(|o| matches!(o.zone, ZoneId::Hand(_)))
                    && let Some(new) = self.fx_move(&mut t.ctx, id, ZoneId::Battlefield, true)
                    // A replacement may have put it elsewhere (Containment Priest).
                    && self.on_battlefield_now(new)
                {
                    if let Some(o) = self.objects.get_mut(new) {
                        o.tapped = true;
                    }
                    self.bump_state_statics();
                    if self.combat.is_some() {
                        self.enter_attacking(new, defending, planeswalker);
                    }
                }
            }
            // CR 702.143a: face down, so only its owner may look at it.
            Effect::ForetellThis => {
                let id = t.ctx.source;
                if self
                    .obj(id)
                    .is_some_and(|o| matches!(o.zone, ZoneId::Hand(_)))
                {
                    self.exile_all(&mut t.ctx, &[id], None, true);
                    let new = t.ctx.source;
                    if self.obj(new).is_some_and(|o| o.zone == ZoneId::Exile) {
                        let turn = self.turn.number;
                        self.foretold.push((new, turn));
                    }
                }
            }
            // CR 702.170a: face up; it becomes plotted.
            Effect::PlotThis => {
                let id = t.ctx.source;
                if self
                    .obj(id)
                    .is_some_and(|o| matches!(o.zone, ZoneId::Hand(_)))
                {
                    self.exile_all(&mut t.ctx, &[id], None, false);
                    let new = t.ctx.source;
                    if self.obj(new).is_some_and(|o| o.zone == ZoneId::Exile) {
                        let turn = self.turn.number;
                        self.plotted.push((new, turn));
                    }
                }
            }
            // CR 702.170c: an effect exiles a card (a spell here) and makes it
            // plotted; its owner may cast it on a later turn (CR 702.170d).
            Effect::ExilePlotted(set) => {
                let turn = self.turn.number;
                for id in self.set_now(&t.ctx, set) {
                    if self.obj(id).is_some_and(|o| o.zone != ZoneId::Exile)
                        && let Some(new) = self.fx_move(&mut t.ctx, id, ZoneId::Exile, true)
                    {
                        self.plotted.push((new, turn));
                    }
                }
            }
            Effect::SuspendThis(n) => {
                let id = t.ctx.source;
                if self
                    .obj(id)
                    .is_some_and(|o| matches!(o.zone, ZoneId::Hand(_)))
                    && let Some(new) = self.fx_move(&mut t.ctx, id, ZoneId::Exile, true)
                {
                    self.add_counters(new, kiln_cards::ir::CounterKind::Time, *n);
                    self.suspend(new);
                }
            }
            Effect::CounterAndSuspend { what, counters } => {
                for id in self.set_now(&t.ctx, what) {
                    if let Some(new) = self.counter_to(&mut t.ctx, id, Some(ZoneId::Exile)) {
                        self.add_counters(new, kiln_cards::ir::CounterKind::Time, *counters);
                        self.suspend(new);
                    }
                }
            }
            Effect::DoubleLifeTotal(who) => {
                // CR 701.10d: gain or lose so the total doubles.
                if let Some(p) = self.player_ref(&t.ctx, who) {
                    let life = self.player(p).life;
                    let by = u32::try_from(life.unsigned_abs()).unwrap_or(u32::MAX);
                    if life > 0 {
                        self.gain_life(p, by);
                    } else if life < 0 {
                        self.lose_life(p, by);
                    }
                }
            }
            Effect::LookAtHand(who) => {
                // No game state changes; the look is logged (who saw whose hand).
                if let Some(p) = self.player_ref(&t.ctx, who) {
                    self.log(Event::LookedAtHand {
                        viewer: t.ctx.controller,
                        player: p,
                    });
                }
            }
            Effect::Draw { who, amount } => {
                let n = self.amount(&t.ctx, amount);
                if let Some(p) = self.player_ref(&t.ctx, who) {
                    return self.draws(t, p, n);
                }
            }
            Effect::Discard { who, what } => {
                let Some(p) = self.player_ref(&t.ctx, who) else {
                    return Flow::Continue;
                };
                self.discard(t, p, what);
            }
            Effect::GainLife { who, amount } => {
                let n = self.amount(&t.ctx, amount);
                if let Some(p) = self.player_ref(&t.ctx, who) {
                    self.gain_life(p, n);
                }
            }
            Effect::LoseLife { who, amount } => {
                let n = self.amount(&t.ctx, amount);
                if let Some(p) = self.player_ref(&t.ctx, who) {
                    // "the life lost this way" (Gray Merchant): `var: life_lost`.
                    let lost = i64::from(self.lose_life(p, n));
                    match t.ctx.vars.iter_mut().find(|(k, _)| k == "life_lost") {
                        Some((_, v)) => *v += lost,
                        None => t.ctx.vars.push(("life_lost".to_owned(), lost)),
                    }
                }
            }
            Effect::AddMana { mana, to, .. } => {
                let who = match to {
                    Some(r) => match self.player_ref(&t.ctx, r) {
                        Some(p) => p,
                        None => return Flow::Continue,
                    },
                    None => t.ctx.each.unwrap_or(t.ctx.controller),
                };
                let options = match (t.ctx.forced_mana, mana) {
                    (Some(bag), _) => vec![bag],
                    (None, ManaSpec::Colorless(q)) => {
                        let n = u8::try_from(self.amount(&t.ctx, q)).unwrap_or(u8::MAX);
                        vec![[0, 0, 0, 0, 0, n]]
                    }
                    // One mana of any type the triggering permanent produced.
                    (None, ManaSpec::TypeProducedByTrigger) => t
                        .ctx
                        .triggering_mana
                        .map(|bag| {
                            ManaType::ALL
                                .into_iter()
                                .filter(|m| bag[m.index()] > 0)
                                .map(|m| {
                                    let mut b = [0; 6];
                                    b[m.index()] = 1;
                                    b
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                    (None, spec) if crate::card::is_dynamic_spec(spec) => {
                        self.dynamic_mana_bags(spec, &t.ctx)
                    }
                    (None, _) => mana_bags(mana),
                };
                // Damping Sphere (CR 106.12b): a land tapped for two or more
                // mana makes {C} instead (a planned bag is already damped).
                let mut options = options;
                if t.ctx.forced_mana.is_none() && t.ctx.tapped_for_mana {
                    let mut changed = false;
                    for b in &mut options {
                        let d = self.damped_mana(t.ctx.source, true, *b);
                        changed |= d != *b;
                        *b = d;
                    }
                    if changed {
                        options.sort_unstable();
                        options.dedup();
                    }
                }
                match options.as_slice() {
                    [] => {}
                    [only] => self.mana_added(&t.ctx, who, only),
                    _ => t.frames.push(Frame::Mana { who, options }),
                }
            }
            Effect::Search {
                who,
                filter,
                count,
                to,
                reveal,
                max_mana_value,
                graveyard,
                rest_to,
                remember,
                up_to,
                different_names,
                split,
                library: whose,
                hold,
                min_mana_value,
            } => {
                let Some(p) = self.player_ref(&t.ctx, who) else {
                    return Flow::Continue;
                };
                let owner = whose
                    .as_ref()
                    .and_then(|r| self.player_ref(&t.ctx, r))
                    .unwrap_or(p);
                let split = match split {
                    Some(s) => match self.player_ref(&t.ctx, &s.chooser) {
                        Some(chooser) => {
                            Some((chooser, self.amount(&t.ctx, &s.count), s.chosen_to))
                        }
                        None => None,
                    },
                    None => None,
                };
                let count = self.amount(&t.ctx, count);
                let library = self.player(owner).library.clone();
                // Aven Mindcensor: an opponent of its controller searches the top four.
                let top_four = self.active_rule_statics().iter().any(|(_, controller, e)| {
                    *controller != p
                        && matches!(
                            e,
                            kiln_cards::ir::StaticEffect::Rule(
                                kiln_cards::ir::RuleMod::OpponentsSearchTopFour
                            )
                        )
                });
                let searched = if top_four { 4 } else { library.len() };
                // "with mana value X or less", worked out now.
                let cap = max_mana_value.as_ref().map(|q| self.amount(&t.ctx, q));
                let floor = min_mana_value.as_ref().map(|q| self.amount(&t.ctx, q));
                let fits = |id: &ObjectId| {
                    let mv = self.mana_value_of(*id);
                    cap.is_none_or(|c| mv <= c) && floor.is_none_or(|f| mv >= f)
                };
                let mut candidates: Vec<ObjectId> = library
                    .iter()
                    .rev()
                    .take(searched)
                    .copied()
                    .filter(|id| self.matches_card(&t.ctx, *id, filter) && fits(id))
                    .collect();
                // "your library and/or graveyard" (Finale of Devastation).
                if *graveyard {
                    candidates.extend(
                        self.player(p)
                            .graveyard
                            .iter()
                            .copied()
                            .filter(|id| self.matches_card(&t.ctx, *id, filter) && fits(id)),
                    );
                }
                // CR 701.23b/d: a search for a stated quality may fail to find;
                // a search for a quantity of cards must find as many as possible.
                let quality = *filter != ObjectFilter::default() || cap.is_some() || *up_to;
                let n = count.min(u32::try_from(candidates.len()).unwrap_or(u32::MAX));
                // CR 723.5: a player controlling the searcher makes the choices.
                let agent = self.search_controller(p);
                t.frames.push(Frame::Pick(Pick {
                    who: agent.map_or(p, |(_, q)| q),
                    purpose: CardPurpose::Search,
                    candidates,
                    picked: Vec::new(),
                    max: n,
                    min: if quality { 0 } else { n },
                    then: AfterPick::Search {
                        searcher: p,
                        agent: agent.map(|(a, _)| a),
                        to: *to,
                        rest_to: *rest_to,
                        reveal: *reveal,
                        remember: remember.clone(),
                        different_names: *different_names,
                        hold: *hold,
                        split,
                    },
                }));
            }
            Effect::Shuffle(who) => {
                if let Some(p) = self.player_ref(&t.ctx, who) {
                    self.shuffle_library(p);
                }
            }
            Effect::Scry { who, amount } => {
                let Some(p) = self.player_ref(&t.ctx, who) else {
                    return Flow::Continue;
                };
                let n = self.amount(&t.ctx, amount);
                let looked = self.top_cards(p, n);
                self.log(Event::Scried {
                    player: p,
                    count: u32::try_from(looked.len()).unwrap_or(0),
                });
                let len = u32::try_from(looked.len()).unwrap_or(0);
                t.frames.push(Frame::Pick(Pick {
                    who: p,
                    purpose: CardPurpose::PutOnBottom,
                    candidates: looked,
                    picked: Vec::new(),
                    max: len,
                    min: 0,
                    then: AfterPick::ScryBottom,
                }));
            }
            Effect::Surveil { who, amount } => {
                let Some(p) = self.player_ref(&t.ctx, who) else {
                    return Flow::Continue;
                };
                let n = self.amount(&t.ctx, amount);
                let looked = self.top_cards(p, n);
                let len = u32::try_from(looked.len()).unwrap_or(0);
                t.frames.push(Frame::Pick(Pick {
                    who: p,
                    purpose: CardPurpose::PutIntoGraveyard,
                    candidates: looked,
                    picked: Vec::new(),
                    max: len,
                    min: 0,
                    then: AfterPick::SurveilGraveyard,
                }));
            }
            Effect::Regenerate(what) => {
                let ids = self.set_now(&t.ctx, what);
                for id in ids {
                    if self.on_battlefield_now(id) {
                        self.regen_shields.push(id);
                    }
                }
            }
            Effect::LookAtTop {
                who,
                count,
                take,
                rest,
            } => {
                let Some(p) = self.player_ref(&t.ctx, who) else {
                    return Flow::Continue;
                };
                let n = self.amount(&t.ctx, count);
                let looked = self.top_cards(p, n);
                match take {
                    Some(take) => {
                        let candidates: Vec<ObjectId> = looked
                            .iter()
                            .copied()
                            .filter(|id| self.matches_card(&t.ctx, *id, &take.filter))
                            .collect();
                        let max = take
                            .up_to
                            .min(u32::try_from(candidates.len()).unwrap_or(u32::MAX));
                        t.frames.push(Frame::Pick(Pick {
                            who: p,
                            purpose: CardPurpose::Take,
                            candidates,
                            picked: Vec::new(),
                            max,
                            min: if take.exactly { max } else { 0 },
                            then: AfterPick::Take {
                                to: take.to,
                                rest: looked,
                                order: *rest,
                                remember: take.remember.clone(),
                            },
                        }));
                    }
                    None => self.order_rest(t, p, looked, *rest),
                }
            }
            Effect::LookAtTopEach {
                who,
                count,
                takes,
                rest,
            } => {
                let Some(p) = self.player_ref(&t.ctx, who) else {
                    return Flow::Continue;
                };
                let n = self.amount(&t.ctx, count);
                let looked = self.top_cards(p, n);
                self.take_next(t, p, takes.clone(), looked, *rest);
            }
            Effect::MoveCards {
                who,
                from,
                count,
                to,
                any_number,
            } => {
                let Some(p) = self.player_ref(&t.ctx, who) else {
                    return Flow::Continue;
                };
                let candidates = match from {
                    ZoneName::Hand => self.player(p).hand.clone(),
                    ZoneName::Graveyard => self.player(p).graveyard.clone(),
                    _ => Vec::new(),
                };
                let all = u32::try_from(candidates.len()).unwrap_or(u32::MAX);
                // "Any number": from none to all, counted as they move.
                let (min, max, then) = match any_number {
                    Some(var) => {
                        set_var(&mut t.ctx, var.clone(), 0);
                        (0, all, AfterPick::PlaceCounted(*to, var.clone()))
                    }
                    None => {
                        let n = self.amount(&t.ctx, count).min(all);
                        (n, n, AfterPick::Place(*to))
                    }
                };
                t.frames.push(Frame::Pick(Pick {
                    who: p,
                    purpose: purpose_for(*to),
                    candidates,
                    picked: Vec::new(),
                    max,
                    min,
                    then,
                }));
            }
            Effect::Tap(set) => {
                for id in self.set_now(&t.ctx, set) {
                    if self.on_battlefield_now(id) {
                        self.tap(id);
                    }
                }
            }
            Effect::Untap(set) => {
                for id in self.set_now(&t.ctx, set) {
                    if self.on_battlefield_now(id) {
                        self.untap(id);
                    }
                }
            }
            Effect::EndTheTurn => {
                t.frames.clear();
                self.end_the_turn();
            }
            Effect::Flicker(set) | Effect::FlickerYours(set) | Effect::FlickerTapped(set) => {
                let yours = matches!(e, Effect::FlickerYours(_));
                let to = if matches!(e, Effect::FlickerTapped(_)) {
                    Destination::BattlefieldTapped
                } else {
                    Destination::Battlefield
                };
                let mut back: Vec<(ObjectId, PlayerId)> = Vec::new();
                for id in self.set_now(&t.ctx, set) {
                    if !self.on_battlefield_now(id) {
                        continue;
                    }
                    let Some(owner) = self.obj(id).map(|o| o.owner) else {
                        continue;
                    };
                    // "under your control": the effect's controller.
                    let owner = if yours { t.ctx.controller } else { owner };
                    if let Some(new) = self.fx_move(&mut t.ctx, id, ZoneId::Exile, true) {
                        back.push((new, owner));
                    }
                }
                // Under each owner's control; as-enters choices are asked (CR 614.12).
                for (new, owner) in back.into_iter().rev() {
                    t.frames.push(Frame::Place {
                        ids: vec![new],
                        to,
                        who: owner,
                    });
                }
            }
            Effect::Become { .. } => self.apply_become(&t.ctx, e),
            // CR 506.4: removed from combat; it stays tapped or untapped.
            Effect::RemoveFromCombat(what) => {
                let ids = self.set_now(&t.ctx, what);
                if let Some(c) = &mut self.combat {
                    for id in ids {
                        c.remove(id);
                    }
                    self.bump_state_statics();
                }
            }
            // CR 205.1b: the chosen creature type replaces its creature types
            // until end of turn (layer 4, CR 611.2c).
            Effect::BecomeChosenCreatureType { what, store } => {
                let chosen = t
                    .ctx
                    .vars
                    .iter()
                    .rev()
                    .find(|(k, _)| k == store)
                    .and_then(|(_, i)| usize::try_from(*i).ok())
                    .and_then(|i| self.pool.creature_types().get(i).cloned());
                if let Some(st) = chosen {
                    let affected: SmallVec<[ObjectId; 4]> = self
                        .set_now(&t.ctx, what)
                        .into_iter()
                        .filter(|id| self.on_battlefield_now(*id))
                        .collect();
                    if !affected.is_empty() {
                        let duration = self.dur(&t.ctx, crate::layers::Duration::EndOfTurn);
                        self.add_effect(
                            affected,
                            crate::layers::LayerEffect::SetCreatureType(st),
                            duration,
                        );
                    }
                }
            }
            Effect::ReturnWithTotalManaValue {
                filter,
                count,
                max_total,
            } => {
                let who = t.ctx.controller;
                let candidates: Vec<ObjectId> = self
                    .player(who)
                    .graveyard
                    .iter()
                    .copied()
                    .filter(|id| self.matches_card(&t.ctx, *id, filter))
                    .collect();
                t.frames.push(Frame::Pick(Pick {
                    who,
                    purpose: CardPurpose::PutOntoBattlefield,
                    candidates,
                    picked: Vec::new(),
                    max: *count,
                    min: 0,
                    then: AfterPick::PlaceWithinBudget {
                        to: Destination::Battlefield,
                        budget: *max_total,
                    },
                }));
            }
            Effect::DealDividedDamage { slot, .. } => {
                let source = t.ctx.source;
                let shares: Vec<(Target, u32)> = self
                    .divisions
                    .iter()
                    .find(|(s, _)| *s == source)
                    .map(|(_, v)| v.clone())
                    .unwrap_or_default();
                // CR 608.2b: illegal targets aren't dealt their share.
                let legal: Vec<Target> = t
                    .ctx
                    .targets
                    .get(usize::from(*slot))
                    .map(|v| v.to_vec())
                    .unwrap_or_default();
                for (target, n) in shares {
                    if legal.contains(&target) {
                        self.deal_damage(source, target, n, false);
                    }
                }
                // An ability's division is keyed by its source: done with it.
                self.divisions.retain(|(s, _)| *s != source);
            }
            Effect::Mill {
                who,
                count,
                remember,
            } => {
                if let Some(p) = self.player_ref(&t.ctx, who) {
                    let n = self.amount(&t.ctx, count);
                    let cards = self.top_cards(p, n);
                    let mut milled: SmallVec<[ObjectId; 2]> = SmallVec::new();
                    self.begin_moving();
                    for id in cards {
                        if let Some(new) = self.fx_move(&mut t.ctx, id, ZoneId::Graveyard(p), true)
                        {
                            milled.push(new);
                        }
                    }
                    self.end_moving();
                    if let Some(name) = remember {
                        match t.ctx.remembered.iter_mut().find(|(k, _)| k == name) {
                            Some((_, v)) => v.extend(milled),
                            None => t.ctx.remembered.push((name.clone(), milled)),
                        }
                    }
                }
            }
            Effect::MayCastOneThisTurn(what) => {
                let group = self.next_timestamp();
                for id in self.set_now(&t.ctx, what) {
                    self.cast_permissions.push(crate::state::Permission {
                        card: id,
                        player: t.ctx.controller,
                        lands: false,
                        any_mana: false,
                        this_turn: true,
                        group: Some(group),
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
            }
            Effect::MoveAnyNumber {
                who,
                zone,
                filter,
                to,
            } => {
                let set = ObjectSet::ChosenFrom {
                    who: who.clone(),
                    zone: *zone,
                    filter: filter.clone(),
                    count: Quantity::Fixed(i64::from(u32::MAX)),
                };
                if let Some(p) = self.pick_for(t, &set, purpose_for(*to)) {
                    // "Any number": zero or more of them.
                    t.frames.push(Frame::Pick(Pick {
                        min: 0,
                        then: AfterPick::Place(*to),
                        ..p
                    }));
                    return Flow::Continue;
                }
            }
            Effect::NextSpellUncounterable(who) => {
                if let Some(p) = self.player_ref(&t.ctx, who) {
                    self.next_uncounterable.push(p);
                }
            }
            Effect::CantBlockThisTurn { blockers, attacker } => {
                if let Some(a) = self.object_ref(&t.ctx, attacker) {
                    for b in self.set_now(&t.ctx, blockers) {
                        if self.on_battlefield_now(b) && !self.cant_block_pairs.contains(&(b, a)) {
                            self.cant_block_pairs.push((b, a));
                        }
                    }
                }
            }
            // CR 702.39a: the requirement lasts this combat only.
            Effect::BlocksThisCombatIfAble { blockers, attacker } => {
                if let Some(a) = self.object_ref(&t.ctx, attacker) {
                    for b in self.set_now(&t.ctx, blockers) {
                        if self.on_battlefield_now(b) && !self.must_block_pairs.contains(&(b, a)) {
                            self.must_block_pairs.push((b, a));
                            self.must_block_combat.push((b, a));
                        }
                    }
                }
            }
            Effect::BlocksThisTurnIfAble { blockers, attacker } => {
                if let Some(a) = self.object_ref(&t.ctx, attacker) {
                    for b in self.set_now(&t.ctx, blockers) {
                        if self.on_battlefield_now(b) && !self.must_block_pairs.contains(&(b, a)) {
                            self.must_block_pairs.push((b, a));
                        }
                    }
                }
            }
            Effect::CantBeBlockedByPlayerThisTurn { what, player } => {
                if let Some(p) = self.player_ref(&t.ctx, player) {
                    for id in self.set_now(&t.ctx, what) {
                        if self.on_battlefield_now(id) && !self.unblockable_by.contains(&(id, p)) {
                            self.unblockable_by.push((id, p));
                        }
                    }
                }
            }
            Effect::NextSpellBoon {
                filter,
                flash,
                uncounterable,
                counter,
            } => {
                self.spell_boons.push(crate::engine::SpellBoon {
                    player: t.ctx.controller,
                    filter: filter.clone(),
                    flash: *flash,
                    uncounterable: *uncounterable,
                    counter: *counter,
                });
            }
            Effect::ChooseRandomOpponent { store } => {
                let me = t.ctx.controller;
                let opponents: Vec<PlayerId> = self
                    .players
                    .iter()
                    .filter(|q| q.in_game() && q.id != me)
                    .map(|q| q.id)
                    .collect();
                if !opponents.is_empty() {
                    let p = opponents[self.rng.index(opponents.len())];
                    set_var(&mut t.ctx, store.clone(), i64::from(p.0));
                }
            }
            Effect::DamagePlayerOrPlaneswalker { who, amount } => {
                let Some(p) = self.player_ref(&t.ctx, who) else {
                    return Flow::Continue;
                };
                let n = self.amount(&t.ctx, amount);
                let walkers: Vec<ObjectId> = self
                    .battlefield
                    .iter()
                    .copied()
                    .filter(|id| {
                        self.obj(*id).is_some_and(|o| o.controller == p)
                            && self
                                .chars(*id)
                                .is_some_and(|c| c.is(kiln_types::CardType::Planeswalker))
                    })
                    .collect();
                if walkers.is_empty() {
                    let source = t.ctx.source;
                    self.deal_damage(source, Target::Player(p), n, false);
                } else {
                    let max = 1;
                    t.frames.push(Frame::Pick(Pick {
                        who: t.ctx.controller,
                        purpose: CardPurpose::Damage,
                        candidates: walkers,
                        picked: Vec::new(),
                        max,
                        min: 0,
                        then: AfterPick::DamageOrPlayer {
                            player: p,
                            amount: n,
                        },
                    }));
                }
            }
            Effect::ExchangeTextBoxes { a, b, entering } => {
                let (Some(a), Some(b)) = (
                    self.object_ref(&t.ctx, a),
                    self.object_refs(&t.ctx, b).first().copied(),
                ) else {
                    return Flow::Continue;
                };
                if a == b || !self.on_battlefield_now(a) || !self.on_battlefield_now(b) {
                    return Flow::Continue;
                }
                // The text each has now (after copy effects, CR 707.2).
                let (Some(da), Some(db)) = (
                    self.chars(a).map(|c| c.def_id()),
                    self.chars(b).map(|c| c.def_id()),
                ) else {
                    return Flow::Continue;
                };
                self.add_effect(
                    SmallVec::from_elem(a, 1),
                    crate::layers::LayerEffect::TextBox(db),
                    crate::layers::Duration::Permanent,
                );
                self.add_effect(
                    SmallVec::from_elem(b, 1),
                    crate::layers::LayerEffect::TextBox(da),
                    crate::layers::Duration::Permanent,
                );
                // CR 603.6d: it entered with this text, so its "enters"
                // abilities see the event.
                if *entering && self.pool.has_triggers() {
                    let (owner, controller) = self
                        .obj(a)
                        .map(|o| (o.owner, o.controller))
                        .unwrap_or((t.ctx.controller, t.ctx.controller));
                    let e = Event::ZoneChange {
                        def: db,
                        owner,
                        controller,
                        power: self.power(a),
                        toughness: self.toughness(a),
                        from: ZoneId::Stack,
                        to: ZoneId::Battlefield,
                        old: a,
                        new: a,
                        noncreature: false,
                        keywords: None,
                    };
                    self.match_triggers_of(a, &e);
                }
            }
            Effect::CascadeExile { hit, all, max } => {
                // Cascade: less than this spell's mana value (CR 702.85a);
                // discover N: N or less (CR 701.57a).
                let n = match max {
                    Some(q) => u32::try_from(self.quantity(&t.ctx, q).max(-1) + 1).unwrap_or(0),
                    None => self.mana_value_of(t.ctx.source),
                };
                let p = t.ctx.controller;
                let mut exiled: SmallVec<[ObjectId; 2]> = SmallVec::new();
                let mut found: SmallVec<[ObjectId; 2]> = SmallVec::new();
                while let Some(&top) = self.player(p).library.last() {
                    let is_hit = self
                        .obj(top)
                        .is_some_and(|o| !self.def(o.def).is(kiln_types::CardType::Land))
                        && self.mana_value_of(top) < n;
                    let Some(new) = self.fx_move(&mut t.ctx, top, ZoneId::Exile, true) else {
                        break;
                    };
                    exiled.push(new);
                    if is_hit {
                        found.push(new);
                        break;
                    }
                }
                t.ctx.remembered.retain(|(k, _)| k != hit && k != all);
                t.ctx.remembered.push((hit.clone(), found));
                t.ctx.remembered.push((all.clone(), exiled));
            }
            Effect::BottomRandom(what) => {
                let mut ids: Vec<ObjectId> = self
                    .set_now(&t.ctx, what)
                    .into_iter()
                    .filter(|id| self.obj(*id).is_some_and(|o| o.zone == ZoneId::Exile))
                    .collect();
                self.rng.shuffle(&mut ids);
                for id in ids {
                    if let Some(owner) = self.obj(id).map(|o| o.owner) {
                        self.place(&mut t.ctx, id, Destination::BottomOfLibrary, owner);
                    }
                }
            }
            Effect::ReturnWithCounter { what, counter } => {
                let counter = *counter;
                for id in self.set_now(&t.ctx, what) {
                    if !self
                        .obj(id)
                        .is_some_and(|o| matches!(o.zone, ZoneId::Graveyard(_)))
                    {
                        continue;
                    }
                    // CR 122.6: it enters with the counter.
                    if let Some(new) =
                        self.move_object_with(id, ZoneId::Battlefield, true, |g, new| {
                            g.add_counters(new, counter, 1);
                        })
                        && let Some(owner) = self.obj(new).map(|o| o.owner)
                    {
                        self.set_controller(new, owner);
                    }
                }
            }
            Effect::Reflexive(ability) => {
                // CR 603.12: it triggers now; it's put on the stack the next
                // time a player would receive priority.
                // What the triggering event sacrificed ("the sacrificed
                // creature's toughness", Tip the Scales) is handed over as
                // `became`.
                // Otherwise it's the first target, followed to its new zone
                // (CR 400.7j): "return target creature card to the
                // battlefield. When you do, it fights …" (Back for More).
                let became = t
                    .ctx
                    .remembered
                    .iter()
                    .find(|(k, _)| k == "sacrificed")
                    .and_then(|(_, ids)| ids.first().copied())
                    .or_else(|| {
                        t.ctx.targets.first().and_then(|slot| {
                            slot.iter().find_map(|x| match x {
                                Target::Object(id) => Some(*id),
                                _ => None,
                            })
                        })
                    });
                if let Some(def) = self.pool.granted(ability) {
                    self.pending_triggers.push(crate::triggers::PendingTrigger {
                        source: t.ctx.source,
                        source_def: def,
                        ability: 0,
                        controller: t.ctx.controller,
                        info: crate::triggers::TriggerInfo {
                            became,
                            object: None,
                            player: None,
                            lki: None,
                            mana: None,
                            stack_ability: None,
                            amount: None,
                        },
                        delayed: None,
                    });
                }
            }
            Effect::ChangeATargetTo { what, to } => {
                let Some(to) = self.object_ref(&t.ctx, to) else {
                    return Flow::Continue;
                };
                let items: Vec<Target> = match what {
                    ObjectRef::Target(n) => t
                        .ctx
                        .targets
                        .get(usize::from(*n))
                        .map(|slot| slot.to_vec())
                        .unwrap_or_default(),
                    other => self
                        .object_refs(&t.ctx, other)
                        .into_iter()
                        .map(Target::Object)
                        .collect(),
                };
                for item in items.into_iter().rev() {
                    let eligible = self.retarget_slots(item, to);
                    if let Some((&index, rest)) = eligible.split_first() {
                        t.frames.push(Frame::ChangeATarget {
                            item,
                            index,
                            rest: rest.to_vec(),
                            to,
                            chooser: t.ctx.controller,
                        });
                    }
                }
            }
            Effect::ChangeTargetTo { what, to } => {
                let Some(to) = self.object_ref(&t.ctx, to) else {
                    return Flow::Continue;
                };
                for spell in self.object_refs(&t.ctx, what) {
                    let Some(i) = self
                        .stack
                        .iter()
                        .position(|s| s.is_spell() && s.object == spell)
                    else {
                        continue;
                    };
                    let item = &self.stack[i];
                    if item.targets.len() != 1 {
                        continue;
                    }
                    let def = self.def(item.source_def);
                    let Some(spec) =
                        crate::cast::targets_of(def, None).get(usize::from(item.slots[0]))
                    else {
                        continue;
                    };
                    let new = Target::Object(to);
                    if item.targets[0] != new
                        && self.target_still_legal(
                            &spec.what,
                            new,
                            item.controller,
                            Some(def),
                            Some(item.object),
                        )
                    {
                        self.stack[i].targets[0] = new;
                    }
                }
            }
            Effect::ExchangeSpellControl { spell, permanent } => {
                let (Some(sp), Some(perm)) = (
                    self.object_ref(&t.ctx, spell),
                    self.object_ref(&t.ctx, permanent),
                ) else {
                    return Flow::Continue;
                };
                let Some(i) = self
                    .stack
                    .iter()
                    .position(|s| s.is_spell() && s.object == sp)
                else {
                    return Flow::Continue;
                };
                let Some(pc) = self
                    .obj(perm)
                    .filter(|o| o.zone == ZoneId::Battlefield)
                    .map(|o| o.controller)
                else {
                    return Flow::Continue;
                };
                let sc = self.stack[i].controller;
                // CR 701.12b: the same controller means nothing changes.
                if sc != pc {
                    self.stack[i].controller = pc;
                    if let Some(o) = self.objects.get_mut(sp) {
                        o.controller = pc;
                    }
                    self.gain_control(perm, sc, crate::layers::Duration::Permanent);
                    self.bump_layers();
                    // CR 115.7d: its new controller may choose new targets.
                    t.frames.push(Frame::ChangeTargets {
                        item: Target::Object(sp),
                        index: 0,
                        chooser: pc,
                    });
                }
            }
            Effect::SourceCantActivateThisTurn(n) => {
                // The countered ability's source, if it's a permanent.
                for t in t
                    .ctx
                    .targets
                    .get(usize::from(*n))
                    .cloned()
                    .unwrap_or_default()
                {
                    if let Target::StackAbility { source, .. } = t
                        && self.on_battlefield(source)
                        && !self.no_activations_eot.contains(&source)
                    {
                        self.no_activations_eot.push(source);
                    }
                }
            }
            Effect::GainEnergy { who, amount } => {
                let n = self.amount(&t.ctx, amount);
                if let Some(p) = self.player_ref(&t.ctx, who) {
                    self.add_energy(p, i64::from(n));
                }
            }
            Effect::PutZoneOnBottom { who, zone } => {
                if let Some(p) = self.player_ref(&t.ctx, who) {
                    let mut cards: Vec<ObjectId> = match zone {
                        kiln_cards::ir::ZoneName::Graveyard => self.player(p).graveyard.clone(),
                        kiln_cards::ir::ZoneName::Hand => self.player(p).hand.clone(),
                        _ => Vec::new(),
                    };
                    self.rng.shuffle(&mut cards);
                    // Through `Place`, so a commander's owner may choose the
                    // command zone instead (CR 903.9b).
                    if !cards.is_empty() {
                        t.frames.push(Frame::Place {
                            ids: cards,
                            to: Destination::BottomOfLibrary,
                            who: p,
                        });
                    }
                }
            }
            Effect::ExileUntilSourceLeaves(set) => {
                let source = t.ctx.source;
                // CR 610.3c: if the source has already left, nothing is exiled.
                if self.on_battlefield(source) {
                    for id in self.set_now(&t.ctx, set) {
                        if self.obj(id).is_some_and(|o| o.zone != ZoneId::Exile)
                            && let Some(new) = self.fx_move(&mut t.ctx, id, ZoneId::Exile, true)
                        {
                            self.exiled_until.push((source, new));
                        }
                    }
                }
            }
            Effect::CantBeSacrificedThisTurn(set) => {
                for id in self.set_now(&t.ctx, set) {
                    if !self.cant_sacrifice.contains(&id) {
                        self.cant_sacrifice.push(id);
                    }
                }
            }
            // CR 701.28a: converting follows the transform rules.
            Effect::Transform(set) | Effect::Convert(set) => {
                for id in self.set_now(&t.ctx, set) {
                    if !self.on_battlefield_now(id) {
                        continue;
                    }
                    let Some(cur) = self.obj(id).map(|o| o.def) else {
                        continue;
                    };
                    let d = self.def(cur);
                    // CR 701.27c: only double-faced permanents transform
                    // (modal ones too, when an ability says so, CR 712.3).
                    let Some(other) = d.back.or(d.front) else {
                        continue;
                    };
                    // CR 701.27f: its own ability transforms it only if it
                    // hasn't transformed since (the ability came from this face).
                    if id == t.ctx.source && t.ctx.ability.def == other {
                        continue;
                    }
                    // CR 702.145b, e: only by day and night.
                    if self.pool.has_day_night()
                        && (self.has_keyword_ability(id, &kiln_cards::ir::Keyword::Daybound)
                            || self.has_keyword_ability(id, &kiln_cards::ir::Keyword::Nightbound))
                    {
                        continue;
                    }
                    // CR 701.27d: never into an instant or sorcery face.
                    let od = self.def(other);
                    if od.is(kiln_types::CardType::Instant) || od.is(kiln_types::CardType::Sorcery)
                    {
                        continue;
                    }
                    // CR 712.18: the same object, so effects on it continue.
                    if let Some(o) = self.objects.get_mut(id) {
                        o.def = other;
                    }
                    self.bump_layers();
                    self.log(Event::Transformed { object: id });
                }
            }
            // CR 701.15a, 701.15d: goading again by the same player does nothing.
            Effect::Goad(what) => {
                let by = t.ctx.controller;
                for id in self.set_now(&t.ctx, what) {
                    if self.on_battlefield_now(id)
                        && self.is_creature(id)
                        && !self.goaded.contains(&(id, by))
                    {
                        self.goaded.push((id, by));
                    }
                }
            }
            Effect::BecomeMonarch(who) => {
                if let Some(p) = self.player_ref(&t.ctx, who) {
                    self.become_monarch(p);
                }
            }
            Effect::CreateEmblem(ability) => {
                // CR 114.2: owned and controlled by the player who gets it.
                if let Some(def) = self.pool.emblem(ability) {
                    let owner = t.ctx.controller;
                    let timestamp = self.next_timestamp();
                    let id = self.objects.alloc(crate::state::GameObject {
                        def,
                        owner,
                        controller: owner,
                        zone: ZoneId::Command,
                        tapped: false,
                        damage: 0,
                        deathtouch_damage: false,
                        control_since: self.turn.number,
                        timestamp,
                    });
                    self.cmd.zone.push(id);
                    self.bump_layers();
                }
            }
            // CR 707.10: copy the targeted spell, or the targeted ability on
            // the stack; the copy's controller may choose new targets
            // (CR 707.10c).
            Effect::CopyTarget { what, new_targets } => {
                let who = t.ctx.controller;
                let ObjectRef::Target(slot) = what else {
                    return Flow::Continue;
                };
                let target = t
                    .ctx
                    .targets
                    .get(usize::from(*slot))
                    .and_then(|v| v.first())
                    .copied();
                let copy = match target {
                    Some(Target::Object(id)) => self.copy_spell(id, who).map(Target::Object),
                    Some(tg @ Target::StackAbility { .. }) => self.copy_stack_ability(tg, who),
                    _ => None,
                };
                if let Some(copy) = copy
                    && *new_targets
                {
                    t.frames.push(Frame::ChangeTargets {
                        item: copy,
                        index: 0,
                        chooser: who,
                    });
                }
            }
            Effect::CopyTriggeringAbility { new_targets } => {
                let who = t.ctx.controller;
                if let (Some(source), Some(ability)) =
                    (t.ctx.triggering_object, t.ctx.triggering_ability)
                    && let Some(copy) = self.copy_ability(source, ability, who)
                    && *new_targets
                {
                    // CR 707.10c: the copy's controller may choose new targets.
                    t.frames.push(Frame::ChangeTargets {
                        item: copy,
                        index: 0,
                        chooser: who,
                    });
                }
            }
            Effect::TapOrUntap(set) => {
                let ids: Vec<ObjectId> = self
                    .set_now(&t.ctx, set)
                    .into_iter()
                    .filter(|id| self.on_battlefield_now(*id))
                    .collect();
                if !ids.is_empty() {
                    t.frames.push(Frame::TapOrUntap { ids });
                }
            }
            Effect::Choose { what, store } => {
                t.frames.push(Frame::Choose {
                    who: t.ctx.each.unwrap_or(t.ctx.controller),
                    spec: what.clone(),
                    store: store.clone(),
                });
            }
            Effect::WinGame(who) => {
                if let Some(p) = self.player_ref(&t.ctx, who) {
                    self.win_by_effect(p);
                }
            }
            Effect::TurnFaceUp { megamorph } => {
                let id = t.ctx.source;
                // CR 708.8: the same object, its copiable values its card's again.
                if let Some(i) = self.morphed.iter().position(|(m, _)| *m == id) {
                    let (_, real) = self.morphed.remove(i);
                    if let Some(o) = self.objects.get_mut(id) {
                        o.def = real;
                    }
                    self.bump_layers();
                    // CR 702.37b, 708.11: megamorph's counter as it turns face up.
                    if *megamorph {
                        self.add_counters(id, kiln_cards::ir::CounterKind::PlusOne, 1);
                    }
                    self.log(Event::TurnedFaceUp { object: id });
                }
            }
            // CR 611.2c: the abilities the creature has now are the ones gained.
            Effect::GainActivatedAbilitiesOf { what, from } => {
                let affected: SmallVec<[ObjectId; 4]> = self
                    .set_now(&t.ctx, what)
                    .into_iter()
                    .filter(|id| self.on_battlefield_now(*id))
                    .collect();
                if let Some(src) = self.object_ref(&t.ctx, from)
                    && self.on_battlefield_now(src)
                    && !affected.is_empty()
                {
                    let refs: SmallVec<[AbilityRef; 4]> = self
                        .abilities_of(src)
                        .into_iter()
                        .filter(|(_, a)| matches!(a, kiln_cards::ir::Ability::Activated(_)))
                        .map(|(r, _)| r)
                        .collect();
                    if !refs.is_empty() {
                        self.add_effect(
                            affected,
                            crate::layers::LayerEffect::GrantRefs(refs),
                            self.dur(&t.ctx, crate::layers::Duration::EndOfTurn),
                        );
                    }
                }
            }
            Effect::BecomePrepared(what) => {
                for id in self.set_now(&t.ctx, what) {
                    self.make_prepared(id);
                }
            }
            // Jeweled Amulet: the type of mana spent on this activation.
            Effect::NoteManaSpent(name) => {
                let source = t.ctx.source;
                if let Some(i) = self.ability_mana.iter().position(|(s, _)| *s == source) {
                    let (_, spent) = self.ability_mana.remove(i);
                    if let Some(k) = spent.iter().position(|n| *n > 0) {
                        self.object_vars
                            .retain(|v| !(v.0 == source && v.1 == *name));
                        self.object_vars.push((
                            source,
                            name.clone(),
                            i64::try_from(k).unwrap_or(0),
                        ));
                    }
                }
            }
            Effect::PhaseOut { what } => {
                for id in self.set_now(&t.ctx, what) {
                    self.phase_out(id);
                }
            }
            Effect::PlayerRule {
                who,
                rule,
                until_end_of_turn,
                for_rest_of_game,
            } => {
                if let Some(p) = self.player_ref(&t.ctx, who) {
                    if *for_rest_of_game {
                        self.player_rules_forever.push((p, *rule));
                    } else if *until_end_of_turn {
                        self.player_rules_eot.push((p, *rule));
                    } else {
                        // "Until your next turn": ends as the controller's next turn begins.
                        let until = t.ctx.controller;
                        self.player_rules.push((p, *rule, until));
                    }
                }
            }
            Effect::Attach { what, to, bound } => {
                let what = match what {
                    None => Some(t.ctx.source),
                    Some(r) => self.object_refs(&t.ctx, r).first().copied(),
                };
                if let (Some(what), Some(&host)) = (what, self.object_refs(&t.ctx, to).first()) {
                    self.attach_source(what, host, *bound);
                }
            }
            // CR 303.4f-g: attached to that object as it enters, if legal.
            Effect::PutAttached { what, to } => {
                let host = self.object_refs(&t.ctx, to).first().copied();
                for id in self.set_now(&t.ctx, what) {
                    let Some(h) = host.filter(|h| {
                        self.on_battlefield_now(*h)
                            && self.aura_legal(id, Target::Object(*h), false)
                    }) else {
                        continue;
                    };
                    self.entering_hosts.push((id, Target::Object(h)));
                    let who = t.ctx.controller;
                    self.place(&mut t.ctx, id, Destination::Battlefield, who);
                    self.entering_hosts.retain(|(a, _)| *a != id);
                }
            }
            Effect::ReturnAttached => t.frames.push(Frame::ReturnAttached { tapped: false }),
            Effect::ReturnAttachedTapped => t.frames.push(Frame::ReturnAttached { tapped: true }),
            // CR 705.1: the controller flips; the result is random.
            Effect::FlipCoin { .. } => {
                let won = self.rng.index(2) == 0;
                self.log(Event::CoinFlipped {
                    player: t.ctx.controller,
                    won,
                });
                t.frames
                    .push(Frame::Run(with(path, if won { 0 } else { 1 })));
            }
            Effect::ReturnTransformed(set) => {
                for id in self.set_now(&t.ctx, set) {
                    let Some(o) = self.obj(id).copied() else {
                        continue;
                    };
                    // CR 712.14a: back face up (only a double-faced card).
                    let Some(back) = self.def(o.def).back else {
                        continue;
                    };
                    if let Some(x) = self.objects.get_mut(id) {
                        x.def = back;
                    }
                    self.place(&mut t.ctx, id, Destination::Battlefield, o.owner);
                    // CR 702.167c: the exiled cards used to craft it.
                    if let Some(new) = t
                        .ctx
                        .remembered
                        .iter()
                        .find(|(k, _)| k == "craft_self")
                        .and_then(|(_, v)| v.first().copied())
                        .filter(|n| self.on_battlefield(*n))
                        && let Some(crafted) = t
                            .ctx
                            .remembered
                            .iter()
                            .find(|(k, _)| k == "crafted")
                            .map(|(_, v)| v.clone())
                    {
                        self.linked.push((new, "crafted".into(), crafted));
                        self.bump_layers();
                    }
                    // It stayed where it was: its front face again (CR 712.8a).
                    if self.obj(id).is_some_and(|x| x.zone != ZoneId::Battlefield)
                        && let Some(x) = self.objects.get_mut(id)
                    {
                        x.def = o.def;
                        self.bump_layers();
                    }
                }
            }
            Effect::CastAndExile { what, remember } => {
                let p = t.ctx.controller;
                if let Some(&id) = self.set_now(&t.ctx, what).first()
                    && let Some(task) = self.cast_during_resolution(p, id)
                {
                    if let crate::engine::Task::Cast(c) = &task {
                        let spell = c.spell;
                        self.exile_if_graveyard.push(spell);
                        match t.ctx.remembered.iter_mut().find(|(k, _)| k == remember) {
                            Some((_, v)) => v.push(spell),
                            None => t
                                .ctx
                                .remembered
                                .push((remember.clone(), SmallVec::from_elem(spell, 1))),
                        }
                    }
                    return Flow::Yield(Box::new(task));
                }
            }
            Effect::AsPlayer { who, .. } => {
                if let Some(p) = self.player_ref(&t.ctx, who) {
                    t.frames.push(Frame::Controller(t.ctx.controller));
                    t.ctx.controller = p;
                    t.frames.push(Frame::Run(with(path, 0)));
                }
            }
            // CR 706.2: each die's natural result; odd and even are counted.
            Effect::RollDice {
                count,
                sides,
                odd,
                even,
            } => {
                let n = u32::try_from(self.quantity(&t.ctx, count).max(0)).unwrap_or(0);
                let (mut odds, mut evens) = (0i64, 0i64);
                for _ in 0..n {
                    let r = 1 + self.rng.below(u64::from(*sides).max(1));
                    if r % 2 == 1 {
                        odds += 1;
                    } else {
                        evens += 1;
                    }
                    self.log(Event::DieRolled {
                        player: t.ctx.controller,
                        sides: *sides,
                        result: u32::try_from(r).unwrap_or(0),
                    });
                }
                set_var(&mut t.ctx, odd.clone(), odds);
                set_var(&mut t.ctx, even.clone(), evens);
            }
            Effect::RandomNumber { min, max, store } => {
                let span = u64::try_from(max - min + 1).unwrap_or(1).max(1);
                let n = min + i64::try_from(self.rng.below(span)).unwrap_or(0);
                set_var(&mut t.ctx, store.clone(), n);
            }
            Effect::ExileUntil {
                until,
                named_differently_from,
                hit,
                all,
            } => {
                let p = t.ctx.controller;
                let avoid = named_differently_from
                    .as_ref()
                    .and_then(|r| self.object_ref(&t.ctx, r))
                    .and_then(|id| self.known(&t.ctx, id))
                    .map(|k| self.def(k.def).name.clone());
                let mut exiled: SmallVec<[ObjectId; 2]> = SmallVec::new();
                let mut found: SmallVec<[ObjectId; 2]> = SmallVec::new();
                while let Some(&top) = self.player(p).library.last() {
                    let is_hit = self.matches_card(&t.ctx, top, until)
                        && self
                            .obj(top)
                            .is_some_and(|o| avoid.as_ref() != Some(&self.def(o.def).name));
                    let Some(new) = self.fx_move(&mut t.ctx, top, ZoneId::Exile, true) else {
                        break;
                    };
                    exiled.push(new);
                    if is_hit {
                        found.push(new);
                        break;
                    }
                }
                // "Each player exiles …" adds to what the others exiled.
                for (name, ids) in [(hit, found), (all, exiled)] {
                    match t.ctx.remembered.iter_mut().find(|(k, _)| k == name) {
                        Some((_, v)) => v.extend(ids),
                        None => t.ctx.remembered.push((name.clone(), ids)),
                    }
                }
            }
            Effect::ReturnTopOfGraveyard { filter, remember } => {
                let p = t.ctx.controller;
                // The top of a graveyard is the end of its list.
                if let Some(id) = self
                    .player(p)
                    .graveyard
                    .iter()
                    .rev()
                    .copied()
                    .find(|id| self.matches_card(&t.ctx, *id, filter))
                {
                    t.ctx.remembered.retain(|(k, _)| k != remember);
                    t.ctx
                        .remembered
                        .push((remember.clone(), SmallVec::from_elem(id, 1)));
                    // CR 614.12: an "as it enters" choice is asked first.
                    self.place_or_defer(t, id, Destination::Battlefield, p);
                }
            }
            // CR 601.2f: X is locked in now (Rowan, Scion of War).
            Effect::CostLessThisTurn { spells, amount } => {
                let n = self.amount(&t.ctx, amount);
                if n > 0 {
                    self.turn_reductions
                        .push((t.ctx.controller, t.ctx.source, spells.clone(), n));
                }
            }
            Effect::CostLessUntilYourNextTurn { spells, amount } => {
                self.temp_reductions.push((
                    t.ctx.controller,
                    t.ctx.source,
                    spells.clone(),
                    *amount,
                ));
            }
            // CR 701.35a: until this player's next turn.
            Effect::Detain(what) => {
                let ids: SmallVec<[ObjectId; 4]> = self
                    .set_now(&t.ctx, what)
                    .into_iter()
                    .filter(|id| self.on_battlefield_now(*id))
                    .collect();
                for id in ids {
                    self.detained.push((t.ctx.controller, id));
                }
            }
            // A card-type mask, one bit per type in `CardType::ALL`.
            Effect::RememberCardTypes { of, store } => {
                let mut mask = 0i64;
                for id in self.object_refs(&t.ctx, of) {
                    mask |= self.card_type_mask(id);
                }
                set_var(&mut t.ctx, store.clone(), mask);
            }
            Effect::CostMoreUntilYourNextTurn { spells, amount } => {
                self.temp_increases
                    .push((t.ctx.controller, t.ctx.source, spells.clone(), *amount));
            }
            // CR 701.44a: the explorer's controller reveals their top card: a
            // land goes to their hand; otherwise a +1/+1 counter on the
            // explorer, and they may put the card into their graveyard.
            Effect::Explore(set) => {
                for id in self.set_now(&t.ctx, set) {
                    let who = self.obj(id).map_or(t.ctx.controller, |o| o.controller);
                    self.log(Event::Explored { object: id });
                    let Some(&top) = self.player(who).library.last() else {
                        // Nothing revealed: not a land (CR 701.44a, 701.44b).
                        if self.on_battlefield_now(id) {
                            self.add_counters(id, kiln_cards::ir::CounterKind::PlusOne, 1);
                        }
                        continue;
                    };
                    self.log(Event::Revealed {
                        player: who,
                        objects: vec![top],
                    });
                    let land = self
                        .obj(top)
                        .is_some_and(|o| self.def(o.def).is(kiln_types::CardType::Land));
                    if land {
                        self.fx_move(&mut t.ctx, top, ZoneId::Hand(who), true);
                    } else {
                        if self.on_battlefield_now(id) {
                            self.add_counters(id, kiln_cards::ir::CounterKind::PlusOne, 1);
                        }
                        t.frames.push(Frame::Ask {
                            who,
                            kind: OptionalKind::ExploreToGraveyard(top),
                            node: path.clone(),
                        });
                        // One explorer at a time (CR 701.44d).
                        break;
                    }
                }
            }
            // CR 701.34a: the permanents with counters first, then each player
            // with counters (poison, energy), asked in turn order.
            Effect::GetPoison { who, count } => {
                let n = self.amount(&t.ctx, count);
                if let Some(p) = self.player_ref(&t.ctx, who)
                    && self.in_game(p)
                    && n > 0
                {
                    self.player_mut(p).poison += n;
                }
            }
            // CR 701.46a: only if it has no +1/+1 counters.
            Effect::Adapt(n) => {
                let me = t.ctx.source;
                if self.on_battlefield_now(me)
                    && self.counters_on(me, kiln_cards::ir::CounterKind::PlusOne) == 0
                {
                    self.add_counters(me, kiln_cards::ir::CounterKind::PlusOne, *n);
                }
            }
            Effect::Proliferate => {
                let you = t.ctx.controller;
                let players: Vec<PlayerId> = self
                    .players
                    .iter()
                    .filter(|p| p.in_game() && (p.poison > 0 || self.energy_of(p.id) > 0))
                    .map(|p| p.id)
                    .collect();
                for p in players.into_iter().rev() {
                    t.frames.push(Frame::Ask {
                        who: you,
                        kind: OptionalKind::Proliferate(p),
                        node: path.clone(),
                    });
                }
                let candidates: Vec<ObjectId> = self
                    .battlefield
                    .iter()
                    .copied()
                    .filter(|id| self.on_battlefield_now(*id) && !self.counters_of(*id).is_empty())
                    .collect();
                if !candidates.is_empty() {
                    let max = u32::try_from(candidates.len()).unwrap_or(u32::MAX);
                    t.frames.push(Frame::Pick(Pick {
                        who: you,
                        purpose: CardPurpose::Choose,
                        candidates,
                        picked: Vec::new(),
                        max,
                        min: 0,
                        then: AfterPick::Proliferate,
                    }));
                }
            }
            Effect::ChoosePermanents {
                who,
                filter,
                up_to,
                remember,
            } => {
                let Some(p) = self.player_ref(&t.ctx, who) else {
                    return Flow::Continue;
                };
                let candidates: Vec<ObjectId> = self
                    .battlefield
                    .iter()
                    .copied()
                    .filter(|id| self.on_battlefield_now(*id))
                    .filter(|id| self.matches_card(&t.ctx, *id, filter))
                    .collect();
                let max = (*up_to).min(u32::try_from(candidates.len()).unwrap_or(u32::MAX));
                t.frames.push(Frame::Pick(Pick {
                    who: p,
                    purpose: CardPurpose::Choose,
                    candidates,
                    picked: Vec::new(),
                    max,
                    min: 0,
                    then: AfterPick::Remember(remember.clone()),
                }));
            }
            // Party Thrasher: "then choose one of them" (a forced pick when
            // there's only one).
            Effect::ChooseRemembered {
                from,
                count,
                remember,
            } => {
                let candidates: Vec<ObjectId> = t
                    .ctx
                    .remembered
                    .iter()
                    .find(|(k, _)| k == from)
                    .map(|(_, ids)| {
                        ids.iter()
                            .copied()
                            .filter(|id| self.obj(*id).is_some())
                            .collect()
                    })
                    .unwrap_or_default();
                let n = (*count).min(u32::try_from(candidates.len()).unwrap_or(u32::MAX));
                t.frames.push(Frame::Pick(Pick {
                    who: t.ctx.controller,
                    purpose: CardPurpose::Choose,
                    candidates,
                    picked: Vec::new(),
                    max: n,
                    min: n,
                    then: AfterPick::Remember(remember.clone()),
                }));
            }
            Effect::ChooseOneOf { what, remember } => {
                // CR 608.2d: chosen as it resolves; exactly one if any.
                let candidates: Vec<ObjectId> = self.set_now(&t.ctx, what).into_iter().collect();
                let max = u32::from(!candidates.is_empty());
                t.frames.push(Frame::Pick(Pick {
                    who: t.ctx.controller,
                    purpose: CardPurpose::Choose,
                    candidates,
                    picked: Vec::new(),
                    max,
                    min: max,
                    then: AfterPick::Remember(remember.clone()),
                }));
            }
            Effect::KeepOneOfEach {
                who,
                types,
                among,
                remember,
            } => {
                let Some(p) = self.player_ref(&t.ctx, who) else {
                    return Flow::Continue;
                };
                // One pick per type, in printed order (frames run last-in
                // first-out); a type the player has none of is skipped.
                for ty in types.iter().rev() {
                    let f = ObjectFilter {
                        types: vec![ty.clone()],
                        ..among.clone()
                    };
                    let candidates = self.own_permanents(&t.ctx, p, &f);
                    if candidates.is_empty() {
                        continue;
                    }
                    t.frames.push(Frame::Pick(exact_pick(
                        p,
                        CardPurpose::Choose,
                        candidates,
                        1,
                        AfterPick::RememberMore(remember.clone()),
                    )));
                }
            }
            Effect::CastTransformed(set) => {
                let p = t.ctx.controller;
                if let Some(&id) = self.set_now(&t.ctx, set).first()
                    && let Some(o) = self.obj(id).copied()
                    && let Some(back) = self.def(o.def).back
                {
                    // CR 712.11a: back face up on the stack.
                    if let Some(x) = self.objects.get_mut(id) {
                        x.def = back;
                    }
                    self.bump_layers();
                    if let Some(task) = self.cast_during_resolution(p, id) {
                        return Flow::Yield(Box::new(task));
                    }
                    // Not cast: its front face again (CR 712.8a).
                    if let Some(x) = self.objects.get_mut(id) {
                        x.def = o.def;
                    }
                    self.bump_layers();
                }
            }
            Effect::SetClassLevel(n) => {
                let id = t.ctx.source;
                if self.on_battlefield_now(id) {
                    self.class_levels.retain(|x| x.0 != id);
                    self.class_levels.push((id, *n));
                    self.bump_layers();
                    self.log(crate::events::Event::ClassLevel {
                        object: id,
                        level: *n,
                    });
                }
            }
            // CR 702.95c: both still creatures you control on the battlefield,
            // both unpaired.
            Effect::Pair(set) => {
                let me = t.ctx.source;
                let you = t.ctx.controller;
                if let Some(&other) = self.set_now(&t.ctx, set).first() {
                    let ok = |g: &Self, x: ObjectId| {
                        g.on_battlefield_now(x)
                            && g.is_creature(x)
                            && g.obj(x).is_some_and(|o| o.controller == you)
                            && g.partner(x).is_none()
                    };
                    if other != me && ok(self, me) && ok(self, other) {
                        self.pairs
                            .retain(|x| x.0 != me && x.1 != me && x.0 != other && x.1 != other);
                        self.pairs.push((me, other));
                        self.bump_layers();
                    }
                }
            }
            // CR 702.84a: the returned card gains haste and is exiled at the
            // beginning of the next end step (or instead of leaving).
            Effect::Unearthed => {
                let id = t.ctx.source;
                if self.on_battlefield_now(id)
                    && let Some(def) = self.obj(id).map(|o| o.def)
                {
                    if !self.unearthed.contains(&id) {
                        self.unearthed.push(id);
                    }
                    self.add_effect(
                        SmallVec::from_elem(id, 1),
                        crate::layers::LayerEffect::GrantKeyword(Box::new(
                            kiln_cards::ir::Keyword::Haste,
                        )),
                        crate::layers::Duration::Permanent,
                    );
                    self.delayed.push(crate::triggers::DelayedTrigger {
                        trigger: kiln_cards::ir::Trigger::BeginningOf {
                            step: kiln_cards::ir::StepName::End,
                            whose: kiln_cards::ir::PlayerRel::Any,
                        },
                        path: SmallVec::new(),
                        ctx: EffectCtx::new(
                            AbilityRef {
                                def,
                                ability: UNEARTH_EXILE,
                            },
                            id,
                            t.ctx.controller,
                        ),
                        object: None,
                    });
                }
            }
            Effect::HasteIfSpentOnCreature { .. } => {}
            // CR 500.5: this player's unspent mana of that type stays as
            // steps and phases end, until the turn ends.
            Effect::KeepUnspentMana(sym) => {
                if let Some(m) = ManaType::ALL.into_iter().find(|m| m.symbol() == sym) {
                    let key = (t.ctx.controller, m);
                    if !self.keep_unspent.contains(&key) {
                        self.keep_unspent.push(key);
                    }
                }
            }
            Effect::MarkDoneThisTurn => {
                let key = (t.ctx.source, t.ctx.ability.ability);
                if !self.done_this_turn.contains(&key) {
                    self.done_this_turn.push(key);
                }
            }
            Effect::Unattach => {
                if self.attached_to(t.ctx.source).is_some() {
                    self.unattach(t.ctx.source);
                }
            }
            Effect::GainControl {
                what,
                until_end_of_turn,
                to,
            } => {
                let p = match to {
                    Some(r) => match self.player_ref(&t.ctx, r) {
                        Some(p) => p,
                        None => return Flow::Continue,
                    },
                    None => t.ctx.controller,
                };
                let duration = if *until_end_of_turn {
                    self.dur(&t.ctx, crate::layers::Duration::EndOfTurn)
                } else {
                    crate::layers::Duration::Permanent
                };
                for id in self.set_now(&t.ctx, what) {
                    if self.on_battlefield_now(id) {
                        self.gain_control(id, p, duration);
                    } else if let Some(item) = self
                        .stack
                        .iter_mut()
                        .find(|s| s.is_spell() && s.object == id)
                    {
                        // CR 110.2: control of a spell changes; a permanent
                        // spell then enters under its new controller (CR 608.3a).
                        item.controller = p;
                        if let Some(o) = self.objects.get_mut(id) {
                            o.controller = p;
                        }
                        self.bump_layers();
                    }
                }
            }
            Effect::ProtectionFromChosenColor { what, store, kind } => {
                let i = t
                    .ctx
                    .vars
                    .iter()
                    .find(|(k, _)| k == store)
                    .map_or(0, |x| x.1);
                // 5 is "colorless" (Giver of Runes; CR 105.2c).
                let ability = if i == 5 {
                    crate::card::protection_from_colorless()
                } else {
                    let color = kiln_types::Color::ALL[usize::try_from(i).unwrap_or(0).min(4)];
                    crate::card::chosen_color_ability(color, *kind)
                };
                let affected: SmallVec<[ObjectId; 4]> = self
                    .set_now(&t.ctx, what)
                    .into_iter()
                    .filter(|id| self.on_battlefield_now(*id))
                    .collect();
                if let Some(gid) = self.pool.granted(&ability)
                    && !affected.is_empty()
                {
                    self.add_effect(
                        affected,
                        crate::layers::LayerEffect::GrantAbilities(gid),
                        self.dur(&t.ctx, crate::layers::Duration::EndOfTurn),
                    );
                }
            }
            // CR 701.23a, 201.2: the searcher finds any number of the cards
            // with that name; the graveyard is public, the hand and library
            // aren't (it looks at both).
            Effect::ExileSameName(of) => {
                if let Some(id) = self.object_ref(&t.ctx, of)
                    && let Some(owner) = self.obj(id).map(|o| o.owner)
                    && let Some(name) = self.object_name(id).map(str::to_owned)
                {
                    let who = t.ctx.controller;
                    let pl = self.player(owner);
                    let candidates: Vec<ObjectId> = pl
                        .graveyard
                        .iter()
                        .chain(pl.hand.iter())
                        .chain(pl.library.iter())
                        .copied()
                        .filter(|c| self.object_name(*c) == Some(name.as_str()))
                        .collect();
                    self.log(Event::LookedAtHand {
                        viewer: who,
                        player: owner,
                    });
                    if who == owner {
                        self.log(Event::Searched {
                            player: who,
                            found: 0,
                        });
                    }
                    let max = u32::try_from(candidates.len()).unwrap_or(0);
                    if max > 0 {
                        t.frames.push(Frame::Pick(Pick {
                            who,
                            purpose: CardPurpose::Exile,
                            candidates,
                            picked: Vec::new(),
                            max,
                            min: 0,
                            then: AfterPick::Place(Destination::Exile),
                        }));
                    }
                }
            }
            Effect::OwnersGainControl(f) => {
                let ids: Vec<ObjectId> = self
                    .battlefield
                    .iter()
                    .copied()
                    .filter(|id| self.matches_filter(*id, f, t.ctx.controller, Some(t.ctx.source)))
                    .collect();
                for id in ids {
                    if let Some(owner) = self.obj(id).map(|o| o.owner) {
                        self.gain_control(id, owner, crate::layers::Duration::Permanent);
                    }
                }
            }
            Effect::LookAtCards(what) => {
                for object in self.set_now(&t.ctx, what) {
                    self.log(Event::LookedAtCard {
                        viewer: t.ctx.controller,
                        object,
                    });
                }
            }
            Effect::LookAtRandomCard(who) => {
                if let Some(p) = self.player_ref(&t.ctx, who) {
                    let hand = self.player(p).hand.clone();
                    if !hand.is_empty() {
                        let object = hand[self.rng.index(hand.len())];
                        self.log(Event::LookedAtCard {
                            viewer: t.ctx.controller,
                            object,
                        });
                    }
                }
            }
            Effect::SwitchPt(what) => {
                let affected: SmallVec<[ObjectId; 4]> = self
                    .set_now(&t.ctx, what)
                    .into_iter()
                    .filter(|id| self.on_battlefield_now(*id))
                    .collect();
                if !affected.is_empty() {
                    self.add_effect(
                        affected,
                        crate::layers::LayerEffect::SwitchPt,
                        self.dur(&t.ctx, crate::layers::Duration::EndOfTurn),
                    );
                }
            }
            // "It doesn't untap during its controller's untap step for as long
            // as [this] remains tapped" (CR 502.3, 611.2b).
            Effect::DoesntUntapNext(what)
                if t.ctx.vars.iter().any(|(k, _)| k == "while_tapped") =>
            {
                let crate::layers::Duration::WhileTapped { source, controller } =
                    self.dur(&t.ctx, crate::layers::Duration::EndOfTurn)
                else {
                    return Flow::Continue;
                };
                for id in self.set_now(&t.ctx, what) {
                    if self.on_battlefield_now(id) {
                        self.held_tapped.push((id, source, controller));
                    }
                }
            }
            Effect::DoesntUntapNext(what) => {
                for id in self.set_now(&t.ctx, what) {
                    if self.on_battlefield_now(id) && !self.skip_untap.contains(&id) {
                        self.skip_untap.push(id);
                    }
                }
            }
            Effect::GainKeyword { what, keyword } => {
                let affected: SmallVec<[ObjectId; 4]> = self
                    .set_now(&t.ctx, what)
                    .into_iter()
                    .filter(|id| self.on_battlefield_now(*id))
                    .collect();
                if !affected.is_empty() {
                    let d = self.dur(&t.ctx, crate::layers::Duration::EndOfTurn);
                    self.grant_keyword(affected, keyword, d);
                }
            }
            // No duration: for as long as it stays on the battlefield.
            Effect::GainKeywordForever { what, keyword } => {
                let affected: SmallVec<[ObjectId; 4]> = self
                    .set_now(&t.ctx, what)
                    .into_iter()
                    .filter(|id| self.on_battlefield_now(*id))
                    .collect();
                if !affected.is_empty() {
                    self.grant_keyword(affected, keyword, crate::layers::Duration::Permanent);
                }
            }
            Effect::LoseKeyword { what, keyword } => {
                let affected: SmallVec<[ObjectId; 4]> = self
                    .set_now(&t.ctx, what)
                    .into_iter()
                    .filter(|id| self.on_battlefield_now(*id))
                    .collect();
                if !affected.is_empty() {
                    self.add_effect(
                        affected,
                        crate::layers::LayerEffect::LoseKeyword(Box::new(keyword.clone())),
                        self.dur(&t.ctx, crate::layers::Duration::EndOfTurn),
                    );
                }
            }
            Effect::UntapUpTo { filter, count } => {
                let you = t.ctx.controller;
                let source = t.ctx.source;
                let candidates: Vec<ObjectId> = self
                    .battlefield
                    .iter()
                    .copied()
                    .filter(|id| self.matches_filter(*id, filter, you, Some(source)))
                    .collect();
                let max = (*count).min(u32::try_from(candidates.len()).unwrap_or(u32::MAX));
                if max > 0 {
                    t.frames.push(Frame::Pick(Pick {
                        who: you,
                        purpose: CardPurpose::Untap,
                        candidates,
                        picked: Vec::new(),
                        max,
                        min: 0,
                        then: AfterPick::Untap,
                    }));
                }
            }
            Effect::LoseAllAbilities { what, permanent } => {
                let affected: SmallVec<[ObjectId; 4]> = self
                    .set_now(&t.ctx, what)
                    .into_iter()
                    .filter(|id| self.on_battlefield_now(*id))
                    .collect();
                if !affected.is_empty() {
                    self.add_effect(
                        affected,
                        crate::layers::LayerEffect::LoseAllAbilities,
                        if *permanent {
                            crate::layers::Duration::Permanent
                        } else {
                            self.dur(&t.ctx, crate::layers::Duration::EndOfTurn)
                        },
                    );
                }
            }
            Effect::GainAbility {
                what,
                ability,
                permanent,
            } => {
                let affected: SmallVec<[ObjectId; 4]> = self
                    .set_now(&t.ctx, what)
                    .into_iter()
                    .filter(|id| self.on_battlefield_now(*id))
                    .collect();
                if let Some(gid) = self.pool.granted(ability)
                    && !affected.is_empty()
                {
                    self.add_effect(
                        affected,
                        crate::layers::LayerEffect::GrantAbilities(gid),
                        if *permanent {
                            crate::layers::Duration::Permanent
                        } else {
                            self.dur(&t.ctx, crate::layers::Duration::EndOfTurn)
                        },
                    );
                }
            }
            Effect::EnterAsCopy {
                of, max_mana_value, ..
            } => {
                // CR 707.9, 614.12a: choose as it would enter ("you may").
                let this = t.ctx.source;
                let you = t.ctx.controller;
                let cap = max_mana_value
                    .as_ref()
                    .map(|q| u32::try_from(self.quantity(&t.ctx, q)).unwrap_or(0));
                // "a copy of any land card in a graveyard" (Echoing Deeps).
                let pool: Vec<ObjectId> = if of.zone == Some(kiln_cards::ir::ZoneName::Graveyard) {
                    self.players
                        .iter()
                        .flat_map(|p| p.graveyard.iter().copied())
                        .collect()
                } else {
                    self.battlefield.clone()
                };
                let candidates: Vec<ObjectId> = pool
                    .into_iter()
                    .filter(|id| *id != this && self.matches_filter(*id, of, you, Some(this)))
                    .filter(|id| {
                        cap.is_none_or(|n| {
                            self.chars(*id)
                                .is_some_and(|c| self.def(c.def_id()).mana_value() <= n)
                        })
                    })
                    .collect();
                t.frames.push(Frame::Pick(Pick {
                    who: you,
                    purpose: CardPurpose::Copy,
                    candidates,
                    picked: Vec::new(),
                    max: 1,
                    min: 0,
                    then: AfterPick::EnterAsCopy { node: path.clone() },
                }));
            }
            // CR 702.116a: each opponent other than the defending player (the
            // triggering player), in turn order.
            Effect::Myriad => {
                let you = t.ctx.controller;
                let defending = t.ctx.triggering_player;
                let left: SmallVec<[PlayerId; 4]> = self
                    .turn_order_from(you)
                    .into_iter()
                    .filter(|p| *p != you && Some(*p) != defending && self.in_game(*p))
                    .collect();
                t.frames.push(Frame::Myriad { left, asked: None });
            }
            Effect::CreateTokenCopy {
                of,
                except,
                remember,
                controller,
                count,
            } => {
                let n = count.as_ref().map_or(1, |q| self.amount(&t.ctx, q));
                // "its controller creates …": as the object last existed on
                // the battlefield (Saw in Half).
                let you = match controller {
                    Some(PlayerRef::ControllerOf(r)) => self
                        .object_ref(&t.ctx, r)
                        .and_then(|id| self.battlefield_lki(&t.ctx, id))
                        .map_or(t.ctx.controller, |k| k.controller),
                    Some(r) => self.player_ref(&t.ctx, r).unwrap_or(t.ctx.controller),
                    None => t.ctx.controller,
                };
                let granter = t.ctx.ability.def;
                let mut made: SmallVec<[ObjectId; 2]> = SmallVec::new();
                // "a copy of this card" after a cost exiled it (encore): the
                // card's printed values (CR 707.2; nothing copies it in exile).
                let printed = matches!(of, ObjectSet::One(ObjectRef::This))
                    && self.obj(t.ctx.source).is_none();
                let ids = if printed {
                    std::iter::once(t.ctx.source).collect()
                } else {
                    self.set_now(&t.ctx, of)
                };
                for id in ids {
                    let cv = if printed {
                        self.printed_copy_values(t.ctx.ability.def, except, granter)
                    } else if except.half_pt {
                        // CR 707.9b: half its last power and toughness,
                        // rounded up (Saw in Half).
                        let half = self.battlefield_lki(&t.ctx, id).map(|k| {
                            [(k.power + 1).div_euclid(2), (k.toughness + 1).div_euclid(2)]
                        });
                        let e = kiln_cards::ir::CopyExcept {
                            base_pt: half.or(except.base_pt),
                            ..except.clone()
                        };
                        self.copy_values_with(id, &e, granter)
                    } else {
                        // "Return target creature to its owner's hand. You
                        // create a token that's a copy of that creature"
                        // (Supplant Form): it has left, so the copy uses the
                        // card as it last existed on the battlefield
                        // (CR 608.2h, 707.2).
                        self.copy_values_with(id, except, granter).or_else(|| {
                            t.ctx
                                .lki
                                .iter()
                                .rev()
                                .find(|k| k.id == id && k.zone == ZoneId::Battlefield)
                                .and_then(|k| self.printed_copy_values(k.def, except, granter))
                        })
                    };
                    // CR 707.2: each token copies the same values.
                    if let Some(cv) = cv {
                        for _ in 0..n {
                            if let Some(token) = self.create_token_copy(cv.clone(), you) {
                                made.push(token);
                            }
                        }
                    }
                }
                if let Some(name) = remember {
                    t.ctx.remembered.retain(|(k, _)| k != name);
                    t.ctx.remembered.push((name.clone(), made));
                }
            }
            Effect::CopySpell {
                what,
                new_targets,
                count,
                controller,
            } => {
                let n = count.as_ref().map_or(1, |q| self.amount(&t.ctx, q));
                let owner = match controller {
                    Some(r) => match self.player_ref(&t.ctx, r) {
                        Some(p) => p,
                        None => return Flow::Continue,
                    },
                    None => t.ctx.controller,
                };
                for id in self.set_now(&t.ctx, what) {
                    for _ in 0..n {
                        if let Some(copy) = self.copy_spell(id, owner)
                            && *new_targets
                        {
                            // CR 707.10c: the copy's controller may choose new targets.
                            t.frames.push(Frame::ChangeTargets {
                                item: Target::Object(copy),
                                index: 0,
                                chooser: owner,
                            });
                        }
                    }
                }
            }
            Effect::Repeat(_) => {
                t.frames.push(Frame::Ask {
                    who: t.ctx.controller,
                    kind: OptionalKind::Repeat,
                    node: path.clone(),
                });
                t.frames.push(Frame::Run(with(path, 0)));
            }
            Effect::AnyNumberOfTimes(body) => {
                // Asked again after each time (see the `Repeat` answer).
                let first = match &**body {
                    Effect::Seq(v) => v.first().unwrap_or(body),
                    other => other,
                };
                if self.can_do(&t.ctx, t.ctx.controller, first) {
                    t.frames.push(Frame::Ask {
                        who: t.ctx.controller,
                        kind: OptionalKind::Repeat,
                        node: path.clone(),
                    });
                }
            }
            Effect::ShuffleBelowTop { who, keep } => {
                if let Some(p) = self.player_ref(&t.ctx, who) {
                    // The library's top is its last card.
                    let lib = &mut self.player_mut(p).library;
                    let top = lib.split_off(lib.len().saturating_sub(*keep as usize));
                    let mut rest = std::mem::take(lib);
                    self.rng.shuffle(&mut rest);
                    rest.extend(top);
                    self.player_mut(p).library = rest;
                    self.log(Event::Shuffled { player: p });
                }
            }
            Effect::MayCastThisTurn(what) => {
                for id in self.set_now(&t.ctx, what) {
                    self.cast_permissions.push(crate::state::Permission {
                        card: id,
                        player: t.ctx.controller,
                        lands: false,
                        any_mana: false,
                        this_turn: true,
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
            }
            Effect::MayPlayUntilYourUpkeep(what) => {
                for id in self.set_now(&t.ctx, what) {
                    self.cast_permissions.push(crate::state::Permission {
                        card: id,
                        player: t.ctx.controller,
                        lands: true,
                        any_mana: false,
                        this_turn: false,
                        group: None,
                        next_turn_after: None,
                        until_end_step: false,
                        until_upkeep: true,
                        free: false,
                        owner_draws: false,
                        after_turn: None,
                        exiled_with: None,
                        cond: None,
                    });
                }
            }
            Effect::MayPlay {
                what,
                lands,
                any_mana,
                while_exiled,
                until_next_turn,
                until_end_step,
                free,
                only,
                owner_draws,
                until_another_exiled,
                if_control,
            } => {
                // "if you control a Wizard": kept with the game, checked as
                // the card would be played.
                let cond = if_control.as_ref().map(|f| {
                    match self.permission_filters.iter().position(|x| x == f) {
                        Some(i) => u16::try_from(i).unwrap_or(u16::MAX),
                        None => {
                            self.permission_filters.push(f.clone());
                            u16::try_from(self.permission_filters.len() - 1).unwrap_or(u16::MAX)
                        }
                    }
                });
                let turn = self.turn.number;
                // Unstable Amulet: exiling another card with the source ends
                // the permission for the card exiled with it before.
                let exiled_with = until_another_exiled.then_some(t.ctx.source);
                if exiled_with.is_some() {
                    self.cast_permissions
                        .retain(|x| x.exiled_with != exiled_with);
                }
                for id in self.set_now(&t.ctx, what) {
                    if only
                        .as_ref()
                        .is_some_and(|f| !self.matches_card(&t.ctx, id, f))
                    {
                        continue;
                    }
                    self.cast_permissions.push(crate::state::Permission {
                        card: id,
                        player: t.ctx.controller,
                        lands: *lands,
                        any_mana: *any_mana,
                        this_turn: !*while_exiled
                            && !*until_next_turn
                            && !*until_end_step
                            && !*until_another_exiled,
                        group: None,
                        next_turn_after: until_next_turn.then_some(turn),
                        until_end_step: *until_end_step,
                        until_upkeep: false,
                        free: *free,
                        owner_draws: *owner_draws,
                        after_turn: None,
                        exiled_with,
                        cond,
                    });
                }
            }
            Effect::BecomeCopy {
                what,
                of,
                permanent,
                except,
            } => {
                // CR 707.2: the copiable values of the object as it is now,
                // with the exceptions (CR 707.9).
                let granter = t.ctx.ability.def;
                let cv = self
                    .set_now(&t.ctx, of)
                    .first()
                    .and_then(|id| self.copiable_values(*id))
                    .and_then(|cv| self.apply_copy_except(cv, except, granter));
                if let Some(cv) = cv {
                    let affected: SmallVec<[ObjectId; 4]> = self
                        .set_now(&t.ctx, what)
                        .into_iter()
                        .filter(|id| self.on_battlefield_now(*id))
                        .collect();
                    if !affected.is_empty() {
                        // CR 611.2a: without a stated duration, it lasts
                        // indefinitely.
                        let d = if *permanent {
                            crate::layers::Duration::Permanent
                        } else {
                            crate::layers::Duration::EndOfTurn
                        };
                        self.add_effect(
                            affected,
                            crate::layers::LayerEffect::Copy(Box::new(cv)),
                            self.dur(&t.ctx, d),
                        );
                    }
                }
            }
            Effect::GainFlashback(what) => {
                for id in self.set_now(&t.ctx, what) {
                    if !self.granted_flashback.contains(&id) {
                        self.granted_flashback.push(id);
                    }
                }
            }
            Effect::ChangeTarget(r) => {
                let items: Vec<Target> = match r {
                    ObjectRef::Target(n) => t
                        .ctx
                        .targets
                        .get(usize::from(*n))
                        .map(|slot| slot.to_vec())
                        .unwrap_or_default(),
                    other => self
                        .object_refs(&t.ctx, other)
                        .into_iter()
                        .map(Target::Object)
                        .collect(),
                };
                for item in items.into_iter().rev() {
                    t.frames.push(Frame::ChangeTargetsMust {
                        item,
                        index: 0,
                        chooser: t.ctx.controller,
                    });
                }
            }
            Effect::ChangeTargets(r) => {
                let items: Vec<Target> = match r {
                    ObjectRef::Target(n) => t
                        .ctx
                        .targets
                        .get(usize::from(*n))
                        .map(|slot| slot.to_vec())
                        .unwrap_or_default(),
                    other => self
                        .object_refs(&t.ctx, other)
                        .into_iter()
                        .map(Target::Object)
                        .collect(),
                };
                for item in items.into_iter().rev() {
                    t.frames.push(Frame::ChangeTargets {
                        item,
                        index: 0,
                        chooser: t.ctx.controller,
                    });
                }
            }
            Effect::CopyCard { what, remember } => {
                let ids = self.set_now(&t.ctx, what);
                let copies: SmallVec<[ObjectId; 2]> = ids
                    .iter()
                    .filter_map(|id| self.copy_card(*id, t.ctx.controller))
                    .collect();
                t.ctx.remembered.retain(|(k, _)| k != remember);
                t.ctx.remembered.push((remember.clone(), copies));
            }
            // "You may cast a spell with mana value 5 or less from your hand
            // without paying its mana cost" (Rishkar's Expertise): the card is
            // chosen first (a pick), then this node runs again to cast it.
            Effect::Cast {
                what:
                    ObjectSet::ChosenFrom {
                        zone: ZoneName::Hand,
                        filter,
                        ..
                    },
                without_paying: true,
            } => {
                let p = t.ctx.controller;
                if let Some(i) = t
                    .ctx
                    .remembered
                    .iter()
                    .position(|(k, _)| k == "cast_choice")
                {
                    let (_, ids) = t.ctx.remembered.remove(i);
                    if let Some(&id) = ids.first()
                        && let Some(task) = self.cast_during_resolution(p, id)
                    {
                        return Flow::Yield(Box::new(task));
                    }
                    return Flow::Continue;
                }
                let candidates: Vec<ObjectId> = self
                    .player(p)
                    .hand
                    .iter()
                    .copied()
                    .filter(|id| {
                        self.matches_card(&t.ctx, *id, filter)
                            && self.can_cast_resolving(
                                p,
                                *id,
                                crate::decision::CastCost::WithoutPaying,
                            )
                    })
                    .collect();
                if !candidates.is_empty() {
                    t.frames.push(Frame::Run(path.clone()));
                    t.frames.push(Frame::Pick(exact_pick(
                        p,
                        CardPurpose::Choose,
                        candidates,
                        1,
                        AfterPick::Remember("cast_choice".into()),
                    )));
                }
            }
            Effect::CastAnyNumberFree(what) => {
                // One spell at a time, then this node again (CR 608.2g):
                // its controller stops by choosing none.
                let p = t.ctx.controller;
                if let Some(i) = t
                    .ctx
                    .remembered
                    .iter()
                    .position(|(k, _)| k == "cast_any_choice")
                {
                    let (_, ids) = t.ctx.remembered.remove(i);
                    if let Some(&id) = ids.first()
                        && let Some(task) = self.cast_during_resolution(p, id)
                    {
                        t.frames.push(Frame::Run(path.clone()));
                        return Flow::Yield(Box::new(task));
                    }
                    return Flow::Continue;
                }
                let candidates: Vec<ObjectId> = self
                    .set_now(&t.ctx, what)
                    .into_iter()
                    .filter(|id| {
                        self.obj(*id).is_some_and(|o| o.zone == ZoneId::Exile)
                            && self.can_cast_resolving(
                                p,
                                *id,
                                crate::decision::CastCost::WithoutPaying,
                            )
                    })
                    .collect();
                if !candidates.is_empty() {
                    t.frames.push(Frame::Run(path.clone()));
                    t.frames.push(Frame::Pick(Pick {
                        who: p,
                        purpose: CardPurpose::Choose,
                        candidates,
                        picked: Vec::new(),
                        max: 1,
                        min: 0,
                        then: AfterPick::Remember("cast_any_choice".into()),
                    }));
                }
            }
            Effect::Cast { what, .. } => {
                let p = t.ctx.controller;
                if let Some(&id) = self.set_now(&t.ctx, what).first()
                    && let Some(task) = self.cast_during_resolution(p, id)
                {
                    return Flow::Yield(Box::new(task));
                }
            }
            Effect::ExchangeControl { a, b, otherwise } => {
                // CR 701.12a-b: both permanents, controlled by different
                // players who are still in the game; otherwise nothing changes.
                let x = self.object_refs(&t.ctx, a).first().copied();
                let y = self.object_refs(&t.ctx, b).first().copied();
                let pair = x.zip(y).filter(|(x, y)| {
                    self.on_battlefield_now(*x) && self.on_battlefield_now(*y) && x != y
                });
                let controllers = pair.and_then(|(x, y)| {
                    let (cx, cy) = (self.obj(x)?.controller, self.obj(y)?.controller);
                    (cx != cy && self.in_game(cx) && self.in_game(cy)).then_some((cx, cy))
                });
                match (pair, controllers) {
                    (Some((x, y)), Some((cx, cy))) => {
                        self.gain_control(x, cy, crate::layers::Duration::Permanent);
                        self.gain_control(y, cx, crate::layers::Duration::Permanent);
                    }
                    _ => {
                        if otherwise.is_some() {
                            t.frames.push(Frame::Run(with(path, 0)));
                        }
                    }
                }
            }
            Effect::LoseGame(who) => {
                // CR 104.3e
                if let Some(p) = self.player_ref(&t.ctx, who) {
                    self.players_lose(&[(p, crate::state::LossReason::Effect)]);
                }
            }
            Effect::ExtraTurn {
                who,
                at_end,
                skip_untap,
                unpreventable,
            } => {
                if let Some(player) = self.player_ref(&t.ctx, who) {
                    // CR 603.7: "that turn's end step", set up as the turn begins.
                    let at_end = at_end.as_ref().map(|_| crate::triggers::DelayedTrigger {
                        trigger: kiln_cards::ir::Trigger::BeginningOf {
                            step: kiln_cards::ir::StepName::End,
                            whose: kiln_cards::ir::PlayerRel::Any,
                        },
                        path: with(path, 0),
                        ctx: t.ctx.clone(),
                        object: None,
                    });
                    self.extra_turns.push(crate::state::ExtraTurn {
                        player,
                        at_end,
                        skip_untap: *skip_untap,
                        unpreventable: *unpreventable,
                    });
                }
            }
            Effect::Delayed { at, about, .. } => {
                // CR 603.7a: created now, with this effect's context.
                let object = about
                    .as_ref()
                    .and_then(|r| self.object_refs(&t.ctx, r).first().copied());
                if about.is_none() || object.is_some() {
                    self.delayed.push(crate::triggers::DelayedTrigger {
                        trigger: at.clone(),
                        path: with(path, 0),
                        ctx: t.ctx.clone(),
                        object,
                    });
                }
            }
            Effect::Amass { subtype, amount } => {
                return self.amass(t, subtype, amount);
            }
            Effect::PutCounters {
                what,
                counter,
                amount,
            } => {
                let n = self.amount(&t.ctx, amount);
                // "Put N counters on a creature you control": a choice made as
                // it resolves (bolster, CR 701.39a).
                if let ObjectSet::ChosenFrom {
                    who,
                    zone: kiln_cards::ir::ZoneName::Battlefield,
                    filter,
                    count,
                } = what
                {
                    let Some(who) = self.player_ref(&t.ctx, who) else {
                        return Flow::Continue;
                    };
                    let count = self.amount(&t.ctx, count);
                    let candidates = self.own_permanents(&t.ctx, who, filter);
                    t.frames.push(Frame::Pick(exact_pick(
                        who,
                        CardPurpose::PutCounters,
                        candidates,
                        count,
                        AfterPick::PutCountersOfKind(*counter, n),
                    )));
                    return Flow::Continue;
                }
                for id in self.set_now(&t.ctx, what) {
                    // CR 616.1: the permanent's controller orders a
                    // multiplier and an addition (Doubling Season and
                    // Hardened Scales).
                    let left = if n > 0 {
                        self.counter_replacements(id, *counter)
                    } else {
                        Vec::new()
                    };
                    if left.iter().any(|r| r.4) && left.iter().any(|r| !r.4) {
                        t.frames.push(Frame::CounterOrder {
                            id,
                            kind: *counter,
                            n,
                            left,
                        });
                    } else {
                        self.add_counters(id, *counter, n);
                    }
                }
            }
            Effect::RemoveCounters {
                what,
                counter,
                amount,
            } => {
                let n = self.amount(&t.ctx, amount);
                for id in self.set_now(&t.ctx, what) {
                    self.remove_counters(id, *counter, n);
                }
            }
            // CR 122.1, 608.2h: the counters it has, or had as it left the
            // battlefield (last known information).
            Effect::PutItsCounters { from, to } => {
                let from: Vec<ObjectId> = self.object_refs(&t.ctx, from).into_vec();
                let mut kinds: Vec<(kiln_cards::ir::CounterKind, u32)> = Vec::new();
                for src in from {
                    let live: Vec<_> = self
                        .counters
                        .iter()
                        .filter(|(o, _, n)| *o == src && *n > 0)
                        .map(|(_, k, n)| (*k, *n))
                        .collect();
                    if live.is_empty() {
                        kinds.extend(
                            self.left_counters
                                .iter()
                                .filter(|(o, _, n)| *o == src && *n > 0)
                                .map(|(_, k, n)| (*k, *n)),
                        );
                    } else {
                        kinds.extend(live);
                    }
                }
                for id in self.set_now(&t.ctx, to) {
                    if !self.battlefield.contains(&id) {
                        continue;
                    }
                    for (kind, n) in &kinds {
                        // CR 616.1: as for "put N counters" above.
                        let left = self.counter_replacements(id, *kind);
                        if left.iter().any(|r| r.4) && left.iter().any(|r| !r.4) {
                            t.frames.push(Frame::CounterOrder {
                                id,
                                kind: *kind,
                                n: *n,
                                left,
                            });
                        } else {
                            self.add_counters(id, *kind, *n);
                        }
                    }
                }
            }
            // CR 111.10j–r, 303.4i: a Role is created attached; with no
            // creature to enchant it isn't created. Several Roles from
            // token replacements leave only the newest (CR 704.5y), so
            // their order (CR 616.1) changes nothing but the count.
            Effect::CreateRole { role, on, .. } => {
                let host = self
                    .set_now(&t.ctx, &ObjectSet::One(on.clone()))
                    .into_iter()
                    .find(|id| self.on_battlefield_now(*id) && self.is_creature(*id));
                if let (Some(host), Some(def)) = (
                    host,
                    self.pool
                        .token(&kiln_cards::ir::TokenSpec::Predefined(role.clone())),
                ) {
                    for id in self.create_tokens(def, t.ctx.controller, 1) {
                        self.attach(id, Target::Object(host), false);
                    }
                }
            }
            Effect::CreateToken {
                token,
                count,
                controller,
                attacking,
                tapped,
                remember,
            } => {
                let n = self.amount(&t.ctx, count);
                if let (Some(def), Some(p)) =
                    (self.pool.token(token), self.player_ref(&t.ctx, controller))
                {
                    self.make_tokens(t, def, p, n, remember.clone(), *tapped, *attacking);
                }
            }
            // CR 608.2d: the controller chooses which token as it resolves.
            Effect::CreateTokenChoice(tokens) => {
                let store = "token_choice".to_owned();
                let names = tokens
                    .iter()
                    .map(|token| match token {
                        kiln_cards::ir::TokenSpec::Predefined(n) => n.clone(),
                        _ => "Token".to_owned(),
                    })
                    .collect();
                t.frames.push(Frame::ChosenToken {
                    tokens: tokens.clone(),
                    store: store.clone(),
                });
                t.frames.push(Frame::Choose {
                    who: t.ctx.controller,
                    spec: ChoiceSpec::Named(names),
                    store,
                });
            }
            Effect::AdditionalCombatPhase => self.extra_combats += 1,
            // CR 500.8: only during a main phase ("after this main phase").
            Effect::AdditionalCombatAndMainAfterMain => {
                if matches!(
                    self.turn.step,
                    crate::Step::PrecombatMain | crate::Step::PostcombatMain
                ) {
                    self.extra_main_combats = self.extra_main_combats.saturating_add(1);
                }
            }
            Effect::ControlNextTurn(who) => {
                if let Some(p) = self.player_ref(&t.ctx, who) {
                    // CR 723.1a: the last one created works.
                    self.player_control.retain(|(target, _)| *target != p);
                    self.player_control.push((p, t.ctx.controller));
                }
            }
            Effect::ControlNextTurnThenExtraTurn(who) => {
                if let Some(p) = self.player_ref(&t.ctx, who) {
                    self.player_control.retain(|(target, _)| *target != p);
                    self.player_control.push((p, t.ctx.controller));
                    self.extra_after_control.push(p);
                }
            }
            Effect::Vote { choices, .. } => {
                // CR 701.38a: starting with the controller, in turn order.
                let voters = self.turn_order_from(t.ctx.controller).to_vec();
                t.frames.push(Frame::Vote {
                    node: path.clone(),
                    voters,
                    next: 0,
                    tally: vec![0; choices.len()],
                    extra: false,
                });
            }
            Effect::Escape(x) => {
                // `support::check` admits only registered escapes.
                if let Some(f) = crate::escapes::lookup(&x.function) {
                    f(self, t);
                }
            }
            // `support::check` rejects these until their phase lands.
            Effect::EntersTapped | Effect::EntersWithCounters { .. } => {
                debug_assert!(false, "unsupported effect reached the interpreter: {e:?}");
            }
        }
        Flow::Continue
    }

    // ---- references, quantities, conditions -----------------------------

    /// The objects a reference denotes (a target slot can hold several, "up to N").
    fn object_refs(&self, ctx: &EffectCtx, r: &ObjectRef) -> SmallVec<[ObjectId; 2]> {
        match r {
            ObjectRef::This => SmallVec::from_slice(&[ctx.source]),
            // "Enchanted creature" (CR 303.4b), also after the source left (LKI).
            ObjectRef::AttachedTo => match self.attached_to(ctx.source) {
                Some(Target::Object(h)) => SmallVec::from_slice(&[h]),
                _ => SmallVec::new(),
            },
            ObjectRef::Target(n) => ctx
                .targets
                .get(usize::from(*n))
                .map(|slot| {
                    slot.iter()
                        .filter_map(|t| match t {
                            Target::Object(id) => Some(*id),
                            Target::Player(_) | Target::StackAbility { .. } => None,
                        })
                        .collect()
                })
                .unwrap_or_default(),
            // CR 607.2a: otherwise, objects a linked ability of the source remembered.
            ObjectRef::Remembered(name) => ctx
                .remembered
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
                .or_else(|| {
                    self.linked
                        .iter()
                        .find(|(s, k, _)| *s == ctx.source && k == name)
                        .map(|(_, _, v)| v.clone())
                })
                .unwrap_or_default(),
            ObjectRef::Triggering => ctx.triggering_object.into_iter().collect(),
        }
    }

    fn object_ref(&self, ctx: &EffectCtx, r: &ObjectRef) -> Option<ObjectId> {
        self.object_refs(ctx, r).first().copied()
    }

    /// A player reference; `None` if it denotes nobody (an illegal target, CR 608.2b).
    pub(crate) fn player_ref(&self, ctx: &EffectCtx, r: &PlayerRef) -> Option<PlayerId> {
        let p = match r {
            PlayerRef::You => Some(ctx.controller),
            PlayerRef::Target(n) => ctx.targets.get(usize::from(*n)).and_then(|slot| {
                slot.iter().find_map(|t| match t {
                    Target::Player(p) => Some(*p),
                    Target::Object(_) | Target::StackAbility { .. } => None,
                })
            }),
            PlayerRef::ControllerOf(o) => self
                .object_ref(ctx, o)
                .and_then(|id| self.known(ctx, id).map(|k| k.controller)),
            PlayerRef::OwnerOf(o) => self
                .object_ref(ctx, o)
                .and_then(|id| self.known(ctx, id).map(|k| k.owner)),
            PlayerRef::Each => ctx.each,
            PlayerRef::Triggering => ctx.triggering_player,
            PlayerRef::Chosen(name) => ctx
                .vars
                .iter()
                .find(|(k, _)| k == name)
                .and_then(|(_, v)| u8::try_from(*v).ok())
                .map(PlayerId),
            PlayerRef::GiftRecipient => self
                .gifts
                .iter()
                .find(|(s, _)| *s == ctx.source)
                .map(|(_, p)| *p),
            // CR 506.2: the source attacker's defending player; for a trigger
            // on another attacker ("whenever a creature you control attacks,
            // defending player loses 1 life"), that attacker's. One removed
            // from combat (sacrificed, say) keeps the player it was
            // attacking (CR 508.5).
            PlayerRef::Defending => self.combat.as_ref().and_then(|c| {
                let of = |id: ObjectId| {
                    c.attacker(id).map(|a| a.defending).or_else(|| {
                        c.removed_attackers
                            .iter()
                            .find(|(o, _)| *o == id)
                            .map(|(_, p)| *p)
                    })
                };
                of(ctx.source).or_else(|| ctx.triggering_object.and_then(of))
            }),
        };
        p.filter(|p| self.in_game(*p))
    }

    /// Current information about an object, or its last known information (CR 608.2h).
    fn known(&self, ctx: &EffectCtx, id: ObjectId) -> Option<Lki> {
        if let Some(o) = self.obj(id) {
            return Some(Lki {
                id,
                def: o.def,
                owner: o.owner,
                controller: o.controller,
                zone: o.zone,
                power: self.power(id),
                toughness: self.toughness(id),
            });
        }
        ctx.lki.iter().find(|l| l.id == id).copied()
    }

    fn recipients(&self, ctx: &EffectCtx, r: &Recipient) -> SmallVec<[Target; 2]> {
        match r {
            Recipient::Target(n) => ctx
                .targets
                .get(usize::from(*n))
                .map(|s| s.iter().copied().collect())
                .unwrap_or_default(),
            Recipient::Player(p) => self
                .player_ref(ctx, p)
                .map(Target::Player)
                .into_iter()
                .collect(),
            Recipient::Object(o) => self
                .object_refs(ctx, o)
                .into_iter()
                .map(Target::Object)
                .collect(),
            Recipient::Each(f) => self
                .set_now(ctx, &ObjectSet::All(f.clone()))
                .into_iter()
                .map(Target::Object)
                .collect(),
            Recipient::Set(s) => self
                .set_now(ctx, s)
                .into_iter()
                .map(Target::Object)
                .collect(),
        }
    }

    /// A non-negative amount (CR 107.1b: a negative result counts as 0 for counts).
    pub(crate) fn amount(&self, ctx: &EffectCtx, q: &Quantity) -> u32 {
        u32::try_from(self.quantity(ctx, q).max(0)).unwrap_or(u32::MAX)
    }

    pub(crate) fn quantity(&self, ctx: &EffectCtx, q: &Quantity) -> i64 {
        match q {
            Quantity::Fixed(n) => *n,
            Quantity::Expr(e) => match e {
                QuantityExpr::X => i64::from(ctx.x),
                QuantityExpr::PowerOf(o) => self
                    .object_ref(ctx, o)
                    .and_then(|id| self.known(ctx, id))
                    .map_or(0, |k| i64::from(k.power)),
                QuantityExpr::ToughnessOf(o) => self
                    .object_ref(ctx, o)
                    .and_then(|id| self.known(ctx, id))
                    .map_or(0, |k| i64::from(k.toughness)),
                QuantityExpr::ManaValueOf(o) => self
                    .object_ref(ctx, o)
                    .and_then(|id| self.known(ctx, id))
                    .map_or(0, |k| i64::from(self.def(k.def).mana_value())),
                // CR 201.2: different names among the matching permanents.
                QuantityExpr::DistinctNames(f) => {
                    let mut names: Vec<&str> = self
                        .battlefield
                        .iter()
                        .filter(|id| self.matches_filter(**id, f, ctx.controller, Some(ctx.source)))
                        .filter_map(|id| self.object_name(*id))
                        .collect();
                    names.sort_unstable();
                    names.dedup();
                    i64::try_from(names.len()).unwrap_or(i64::MAX)
                }
                QuantityExpr::Count(f) => i64::try_from(
                    self.objects
                        .iter()
                        .filter(|(id, o)| {
                            zone_matches(f.zone.unwrap_or(ZoneName::Battlefield), o.zone)
                                && self.matches_filter(*id, f, ctx.controller, Some(ctx.source))
                                // "for each card put into your graveyard this
                                // way" (Glimpse the Impossible): the cards
                                // this effect remembers.
                                && f.remembered.as_ref().is_none_or(|name| {
                                    ctx.remembered
                                        .iter()
                                        .any(|(k, v)| k == name && v.contains(id))
                                })
                                && f.not_remembered.as_ref().is_none_or(|name| {
                                    !ctx.remembered
                                        .iter()
                                        .any(|(k, v)| k == name && v.contains(id))
                                })
                                && !(f.not_triggering && ctx.triggering_object == Some(*id))
                        })
                        .count(),
                )
                .unwrap_or(0),
                QuantityExpr::Devotion(colors) => self.devotion(ctx.controller, colors),
                // CR 903.4: no commander, no colors.
                QuantityExpr::CommanderIdentityColors => {
                    self.commander_identity(ctx.controller).map_or(0, |cs| {
                        kiln_types::Color::ALL
                            .iter()
                            .filter(|c| cs.contains(**c))
                            .count() as i64
                    })
                }
                QuantityExpr::CardsInLibrary(p) => self.player_ref(ctx, p).map_or(0, |p| {
                    i64::try_from(self.player(p).library.len()).unwrap_or(0)
                }),
                QuantityExpr::MostDiscardedThisWay => ctx
                    .discarded
                    .iter()
                    .map(|(_, n)| i64::from(*n))
                    .max()
                    .unwrap_or(0),
                // The effect's own choices, then the source's "as this enters" choice.
                QuantityExpr::Var(name) => ctx
                    .vars
                    .iter()
                    .find(|(k, _)| k == name)
                    .map(|(_, v)| *v)
                    .or_else(|| self.object_var(ctx.source, name))
                    .unwrap_or(0),
                QuantityExpr::LinkedInExile(name) => self
                    .linked
                    .iter()
                    .filter(|(s, k, _)| *s == ctx.source && k == name)
                    .flat_map(|(_, _, v)| v.iter())
                    .filter(|id| self.obj(**id).is_some_and(|o| o.zone == ZoneId::Exile))
                    .count()
                    .try_into()
                    .unwrap_or(0),
                QuantityExpr::NumberRemembered(name) => ctx
                    .remembered
                    .iter()
                    .find(|(k, _)| k == name)
                    .map_or(0, |(_, v)| i64::try_from(v.len()).unwrap_or(0)),
                QuantityExpr::Plus(q, n) => self.quantity(ctx, q) + n,
                QuantityExpr::Times(q, n) => self.quantity(ctx, q) * n,
                // A permanent that left: the counters it had (CR 603.10a).
                QuantityExpr::CountersOn { what, counter } => {
                    self.object_ref(ctx, what).map_or(0, |id| {
                        let now = self.counters_on(id, *counter);
                        let had = if now == 0 {
                            self.left_counters
                                .iter()
                                .find(|(o, k, _)| *o == id && k == counter)
                                .map_or(0, |x| x.2)
                        } else {
                            now
                        };
                        i64::from(had)
                    })
                }
                // Rejected by `support::check` until combat history is tracked (M4).
                QuantityExpr::TriggeringAmount => i64::from(ctx.triggering_amount.unwrap_or(0)),
                QuantityExpr::SacrificedThisTurn(types) => {
                    let mut want = 0u8;
                    for t in types {
                        want |= match t.as_str() {
                            "artifact" => 1,
                            "creature" => 2,
                            "enchantment" => 4,
                            "land" => 8,
                            "planeswalker" => 16,
                            "battle" => 32,
                            _ => 0,
                        };
                    }
                    let n = self
                        .sacrificed_this_turn
                        .iter()
                        .filter(|(p, m, paid)| {
                            *p == ctx.controller && m & want != 0 && *paid != Some(ctx.source)
                        })
                        .count();
                    i64::try_from(n).unwrap_or(i64::MAX)
                }
                // Morbid (CR 700.4): creatures as they died this turn.
                QuantityExpr::CreaturesDiedThisTurn(f) => {
                    let n = self
                        .died_this_turn
                        .iter()
                        .filter(|(p, def)| {
                            crate::triggers::def_matches(self, *def, *p, f, ctx.controller)
                        })
                        .count();
                    i64::try_from(n).unwrap_or(i64::MAX)
                }
                // Rampage (CR 702.23a): creatures blocking it now: the
                // triggering creature ("whenever a Beast becomes blocked, it
                // gets …"), else the source.
                QuantityExpr::BlockingThis => {
                    let it = ctx.triggering_object.unwrap_or(ctx.source);
                    let n = self
                        .combat
                        .iter()
                        .flat_map(|c| c.blocks.iter())
                        .filter(|(b, a)| *a == it && self.on_battlefield(*b))
                        .count();
                    i64::try_from(n).unwrap_or(0)
                }
                QuantityExpr::OpponentsAttackedThisCombat => {
                    let mut seen: SmallVec<[PlayerId; 4]> = SmallVec::new();
                    for a in self.combat.iter().flat_map(|c| c.attackers.iter()) {
                        if a.defending != ctx.controller
                            && self
                                .obj(a.object)
                                .is_some_and(|o| o.controller == ctx.controller)
                            && !seen.contains(&a.defending)
                        {
                            seen.push(a.defending);
                        }
                    }
                    i64::try_from(seen.len()).unwrap_or(0)
                }
                QuantityExpr::SpellsCastThisTurn { by, color, types } => i64::try_from(
                    self.cast_this_turn
                        .iter()
                        .filter(|r| self.player_rel(*by, ctx.controller, r.player))
                        .filter(|r| {
                            types.is_empty()
                                || types.iter().any(|w| {
                                    kiln_types::CardType::ALL
                                        .iter()
                                        .find(|ct| ct.word().eq_ignore_ascii_case(w))
                                        .is_some_and(|ct| self.def(r.def).is(*ct))
                                })
                        })
                        .filter(|r| {
                            color.as_ref().is_none_or(|letters| {
                                letters
                                    .chars()
                                    .filter_map(Color::from_letter)
                                    .any(|c| r.colors.contains(c))
                            })
                        })
                        .count(),
                )
                .unwrap_or(0),
                QuantityExpr::HalfRoundedUp(q) => {
                    let n = self.quantity(ctx, q);
                    n / 2 + n % 2
                }
                QuantityExpr::HalfRoundedDown(q) => self.quantity(ctx, q) / 2,
                QuantityExpr::Sum(v) => v.iter().map(|q| self.quantity(ctx, q)).sum(),
                // CR 601.2f: "if it targets [filter]"; while the slot is
                // still empty, whether some legal target matches.
                QuantityExpr::IfTargets {
                    target,
                    filter,
                    then,
                } => {
                    let hits = |v: &[Target]| {
                        v.iter().any(|x| {
                            matches!(x, Target::Object(id)
                                if self.matches_filter(*id, filter, ctx.controller, Some(ctx.source)))
                        })
                    };
                    let hit = match ctx.targets.get(usize::from(*target)) {
                        Some(v) if !v.is_empty() => hits(v),
                        _ => {
                            let def = self.pool.get(ctx.ability.def);
                            crate::cast::targets_of(def, None)
                                .get(usize::from(*target))
                                .is_some_and(|spec| {
                                    hits(&self.legal_targets(
                                        &spec.what,
                                        ctx.controller,
                                        Some(ctx.source),
                                        Some(def),
                                    ))
                                })
                        }
                    };
                    if hit { self.quantity(ctx, then) } else { 0 }
                }
                QuantityExpr::IfAtLeast {
                    value,
                    at_least,
                    then,
                    otherwise,
                } => {
                    if self.quantity(ctx, value) >= *at_least {
                        self.quantity(ctx, then)
                    } else {
                        self.quantity(ctx, otherwise)
                    }
                }
                QuantityExpr::CardTypesAmong(set) => {
                    let mut types: Vec<kiln_types::CardType> = Vec::new();
                    for id in self.set_now(ctx, set) {
                        if let Some(c) = self.chars(id) {
                            for t in &c.type_line().card_types {
                                if !types.contains(t) {
                                    types.push(*t);
                                }
                            }
                        }
                    }
                    i64::try_from(types.len()).unwrap_or(0)
                }
                QuantityExpr::GraveyardsWithAtLeast(n) => {
                    let n = usize::try_from(*n).unwrap_or(usize::MAX);
                    let count = self
                        .players
                        .iter()
                        .filter(|pl| pl.in_game() && pl.graveyard.len() >= n)
                        .count();
                    i64::try_from(count).unwrap_or(0)
                }
                QuantityExpr::CardTypesInGraveyard(p) => self.player_ref(ctx, p).map_or(0, |p| {
                    let mut types: Vec<kiln_types::CardType> = Vec::new();
                    for &id in &self.player(p).graveyard {
                        if let Some(c) = self.chars(id) {
                            for t in &c.type_line().card_types {
                                if !types.contains(t) {
                                    types.push(*t);
                                }
                            }
                        }
                    }
                    i64::try_from(types.len()).unwrap_or(0)
                }),
                QuantityExpr::CardsInHand(p) => self
                    .player_ref(ctx, p)
                    .map_or(0, |p| i64::try_from(self.player(p).hand.len()).unwrap_or(0)),
                QuantityExpr::LifeOf(p) => {
                    self.player_ref(ctx, p).map_or(0, |p| self.player(p).life)
                }
                QuantityExpr::GreatestPower { filter, except } => {
                    let skip = except.as_ref().and_then(|r| self.object_ref(ctx, r));
                    self.battlefield
                        .iter()
                        .copied()
                        .filter(|id| Some(*id) != skip && self.is_creature(*id))
                        .filter(|id| self.matches_card(ctx, *id, filter))
                        .map(|id| i64::from(self.power(id)))
                        .max()
                        .unwrap_or(0)
                }
                // CR 700.8a-b: the best assignment of creatures to roles.
                QuantityExpr::LifeLostThisTurn(who) => match self.player_ref(ctx, who) {
                    Some(p) => self
                        .life_lost_turn
                        .iter()
                        .find(|x| x.0 == p)
                        .map_or(0, |x| i64::from(x.1)),
                    None => 0,
                },
                QuantityExpr::PartySize(who) => match self.player_ref(ctx, who) {
                    Some(p) => i64::from(self.party_size(p)),
                    None => 0,
                },
                // CR 105.2: the distinct colors among the matching permanents.
                QuantityExpr::ColorsAmong(f) => {
                    let all = self
                        .battlefield
                        .iter()
                        .filter(|id| self.matches_filter(**id, f, ctx.controller, Some(ctx.source)))
                        .filter_map(|id| self.chars(*id).map(|c| c.colors()))
                        .fold(kiln_types::Colors::COLORLESS, kiln_types::Colors::union);
                    i64::try_from(
                        kiln_types::Color::ALL
                            .iter()
                            .filter(|x| all.contains(**x))
                            .count(),
                    )
                    .unwrap_or(0)
                }
                QuantityExpr::ColorsOf(r) => self.object_refs(ctx, r).first().map_or(0, |id| {
                    let colors = self
                        .chars(*id)
                        .map(|c| c.colors())
                        .or_else(|| {
                            ctx.lki
                                .iter()
                                .find(|l| l.id == *id)
                                .map(|l| self.def(l.def).colors)
                        })
                        .unwrap_or_default();
                    i64::try_from(
                        kiln_types::Color::ALL
                            .iter()
                            .filter(|c| colors.contains(**c))
                            .count(),
                    )
                    .unwrap_or(0)
                }),
                QuantityExpr::ManaSpentOf { what, mana } => {
                    let unit = crate::card::mana_output(&ManaSpec::Fixed(mana.clone()))
                        .ok()
                        .and_then(|alts| alts.into_iter().next())
                        .and_then(|u| u.first().copied());
                    let spent = self
                        .object_refs(ctx, what)
                        .first()
                        .and_then(|o| self.mana_spent_types.iter().find(|(s, _)| s == o))
                        .map(|(_, v)| *v)
                        .unwrap_or_default();
                    unit.map_or(0, |u| {
                        crate::card::ManaType::ALL
                            .iter()
                            .filter(|t| t.bit() == u)
                            .map(|t| i64::from(spent[t.index()]))
                            .sum()
                    })
                }
                // "each creature that attacked this turn" (CR 508.1).
                QuantityExpr::CreaturesAttackedThisTurn => {
                    i64::try_from(self.attackers_this_turn.len()).unwrap_or(0)
                }
                // Domain (CR 207.2c): basic land types among your lands.
                QuantityExpr::Domain => {
                    let lands: Vec<ObjectId> = self
                        .battlefield
                        .iter()
                        .copied()
                        .filter(|id| {
                            self.obj(*id)
                                .is_some_and(|o| o.controller == ctx.controller)
                                && self
                                    .chars(*id)
                                    .is_some_and(|c| c.is(kiln_types::CardType::Land))
                        })
                        .collect();
                    let n = ["Plains", "Island", "Swamp", "Mountain", "Forest"]
                        .iter()
                        .filter(|t| lands.iter().any(|id| self.has_subtype(*id, t)))
                        .count();
                    i64::try_from(n).unwrap_or(0)
                }
                // CR 702.44a: the colors of mana spent (W, U, B, R, G; not C).
                QuantityExpr::ColorsSpentToCast(r) => self
                    .object_refs(ctx, r)
                    .first()
                    .and_then(|o| self.mana_spent_types.iter().find(|(s, _)| s == o))
                    .map_or(0, |(_, v)| {
                        i64::try_from(
                            v[..crate::card::ManaType::Colorless.index()]
                                .iter()
                                .filter(|n| **n > 0)
                                .count(),
                        )
                        .unwrap_or(0)
                    }),
                QuantityExpr::ManaSpentToCast(r) => self
                    .object_refs(ctx, r)
                    .first()
                    .and_then(|o| self.mana_spent.iter().find(|(s, _)| s == o))
                    .map_or(0, |(_, n)| i64::from(*n)),
                QuantityExpr::Opponents => i64::try_from(
                    self.players
                        .iter()
                        .filter(|p| p.id != ctx.controller && self.in_game(p.id))
                        .count(),
                )
                .unwrap_or(0),
                QuantityExpr::TopOfLibraryManaValue(p) => self
                    .player_ref(ctx, p)
                    .and_then(|p| self.player(p).library.last().copied())
                    .map_or(0, |top| i64::from(self.mana_value_of(top))),
                QuantityExpr::MostSpellsCastByAnOpponent => self
                    .players
                    .iter()
                    .filter(|p| p.id != ctx.controller)
                    .map(|p| {
                        i64::try_from(
                            self.cast_this_turn
                                .iter()
                                .filter(|r| r.player == p.id)
                                .count(),
                        )
                        .unwrap_or(0)
                    })
                    .max()
                    .unwrap_or(0),
                QuantityExpr::CountOf { filter, controller } => {
                    let Some(p) = self.player_ref(ctx, controller) else {
                        return 0;
                    };
                    let mut f = filter.clone();
                    f.controller = kiln_cards::ir::PlayerRel::Any;
                    i64::try_from(
                        self.battlefield
                            .iter()
                            .filter(|id| {
                                self.obj(**id).is_some_and(|o| o.controller == p)
                                    && self.matches_filter(
                                        **id,
                                        &f,
                                        ctx.controller,
                                        Some(ctx.source),
                                    )
                            })
                            .count(),
                    )
                    .unwrap_or(0)
                }
                QuantityExpr::Neg(q) => -self.quantity(ctx, q),
                // CR 119.3: opponents (every other player, CR 102.3) who
                // lost life this turn.
                QuantityExpr::OpponentsLostLifeThisTurn => {
                    let n = self
                        .life_lost_turn
                        .iter()
                        .filter(|(q, n)| *q != ctx.controller && *n > 0)
                        .count();
                    i64::try_from(n).unwrap_or(i64::MAX)
                }
                QuantityExpr::OpponentsDealtCombatDamageThisTurn => {
                    i64::from((self.combat_damaged & !(1u8 << ctx.controller.0)).count_ones())
                }
                // The repeatable cost's count is kept per object (squad or
                // multikicker; a card has at most one).
                QuantityExpr::SquadPaid | QuantityExpr::TimesKicked => {
                    i64::from(self.squad_count(ctx.source))
                }
            },
        }
    }

    /// CR 700.5: mana symbols of the given colors among mana costs of permanents `p` controls.
    fn devotion(&self, p: PlayerId, colors: &str) -> i64 {
        let wanted: Vec<Color> = colors.chars().filter_map(Color::from_letter).collect();
        let mut n = 0;
        for &id in &self.battlefield {
            let Some(o) = self.obj(id) else { continue };
            if o.controller != p {
                continue;
            }
            if let Some(cost) = &self.def(o.def).mana_cost {
                n += cost
                    .symbols()
                    .iter()
                    .filter(|s| wanted.iter().any(|c| s.colors().contains(*c)))
                    .count();
            }
        }
        i64::try_from(n).unwrap_or(0)
    }

    /// "Cast this spell only during [window]" (CR 601.3): the current step
    /// is in the window, on the right player's turn; `attacked_you`: a
    /// creature attacks `p` (CR 508.1b).
    fn in_window(
        &self,
        p: PlayerId,
        window: kiln_cards::ir::TurnWindow,
        whose: kiln_cards::ir::PlayerRel,
        attacked_you: bool,
    ) -> bool {
        use crate::state::Step as S;
        use kiln_cards::ir::{PlayerRel, TurnWindow as W};
        let s = self.turn.step;
        let turn_ok = match whose {
            PlayerRel::Any => true,
            PlayerRel::You => self.turn.active == p,
            PlayerRel::Opponent => self.player_rel(PlayerRel::Opponent, p, self.turn.active),
        };
        let step_ok = match window {
            W::Turn => true,
            W::Upkeep => s == S::Upkeep,
            W::End => s == S::End,
            W::Combat => matches!(
                s,
                S::BeginCombat
                    | S::DeclareAttackers
                    | S::DeclareBlockers
                    | S::FirstStrikeDamage
                    | S::CombatDamage
                    | S::EndCombat
            ),
            W::DeclareAttackers => s == S::DeclareAttackers,
            W::DeclareBlockers => s == S::DeclareBlockers,
            W::CombatBeforeBlockers => matches!(s, S::BeginCombat | S::DeclareAttackers),
            W::CombatAfterBlockers => matches!(
                s,
                S::DeclareBlockers | S::FirstStrikeDamage | S::CombatDamage | S::EndCombat
            ),
            W::AfterCombat => matches!(s, S::PostcombatMain | S::End | S::Cleanup),
            W::BeforeAttackers => {
                self.combats_ended == 0
                    && matches!(
                        s,
                        S::Untap | S::Upkeep | S::Draw | S::PrecombatMain | S::BeginCombat
                    )
            }
        };
        let attacked_ok = !attacked_you
            || self.combat.as_ref().is_some_and(|c| {
                c.attackers
                    .iter()
                    .any(|a| a.defending == p && a.planeswalker.is_none())
            });
        turn_ok && step_ok && attacked_ok
    }

    pub(crate) fn condition(&self, ctx: &EffectCtx, c: &Condition) -> bool {
        match c {
            Condition::PlayerIsOpponent(p) => self.player_ref(ctx, p).is_some_and(|q| {
                self.player_rel(kiln_cards::ir::PlayerRel::Opponent, ctx.controller, q)
            }),
            Condition::PlayersDiffer(a, b) => {
                matches!((self.player_ref(ctx, a), self.player_ref(ctx, b)), (Some(x), Some(y)) if x != y)
            }
            Condition::WhileTriggered(w) => self.condition(ctx, w),
            Condition::YourTurn => self.turn.active == ctx.controller,
            Condition::YourUpkeep => {
                self.turn.active == ctx.controller && self.turn.step == crate::state::Step::Upkeep
            }
            // CR 508.1: before the declare attackers step of the turn's first
            // combat (once a combat has ended, attackers have been declared).
            Condition::YourTurnBeforeAttackers => {
                use crate::state::Step;
                self.turn.active == ctx.controller
                    && self.combats_ended == 0
                    && matches!(
                        self.turn.step,
                        Step::Untap
                            | Step::Upkeep
                            | Step::Draw
                            | Step::PrecombatMain
                            | Step::BeginCombat
                    )
            }
            Condition::Window {
                window,
                whose,
                attacked_you,
            } => self.in_window(ctx.controller, *window, *whose, *attacked_you),
            Condition::HadNoCounters(k) => self.had_no_counters(ctx.source, *k),
            Condition::ItHadCounters => {
                let id = ctx.triggering_object.unwrap_or(ctx.source);
                self.counters.iter().any(|(o, _, n)| *o == id && *n > 0)
                    || self
                        .left_counters
                        .iter()
                        .any(|(o, _, n)| *o == id && *n > 0)
            }
            Condition::YourTurnNumberAtMost(n) => {
                self.turn.active == ctx.controller && self.player(ctx.controller).turns_taken <= *n
            }
            Condition::ThisTapped => self.obj(ctx.source).is_some_and(|o| o.tapped),
            Condition::ResolvedThisTurn(n) => {
                let key = (ctx.source, ctx.ability.ability);
                self.resolved_this_turn
                    .iter()
                    .filter(|x| **x == key)
                    .count()
                    == usize::try_from(*n).unwrap_or(usize::MAX)
            }
            Condition::ThisEnteredThisTurn => self.entered_this_turn.contains(&ctx.source),
            Condition::ThisInCommandZoneOrOnBattlefield => self
                .obj(ctx.source)
                .is_some_and(|o| matches!(o.zone, ZoneId::Battlefield | ZoneId::Command)),
            Condition::ThisInGraveyard => self
                .obj(ctx.source)
                .is_some_and(|o| matches!(o.zone, ZoneId::Graveyard(_))),
            // CR 400.7: a permanent that left and came back is a new object.
            Condition::ThisOnBattlefield => self.on_battlefield_now(ctx.source),
            Condition::CitysBlessing => self.has_city_blessing(ctx.controller),
            Condition::MaxSpeed => self.speed_of(ctx.controller) >= 4,
            Condition::RingTemptedAtLeast(n) => self.ring_tempted(ctx.controller) >= *n,
            Condition::GainedLifeThisTurn => self.gained_life_turn.contains(&ctx.controller),
            Condition::ChoiceIn { store, indices } => self
                .object_vars
                .iter()
                .any(|v| v.0 == ctx.source && v.1 == *store && indices.contains(&v.2)),
            Condition::InCombat => {
                use crate::state::Step;
                matches!(
                    self.turn.step,
                    Step::BeginCombat
                        | Step::DeclareAttackers
                        | Step::DeclareBlockers
                        | Step::FirstStrikeDamage
                        | Step::CombatDamage
                        | Step::EndCombat
                )
            }
            Condition::ThisAttacking => self
                .combat
                .as_ref()
                .is_some_and(|c| c.attackers.iter().any(|a| a.object == ctx.source)),
            Condition::AtLeast(a, b) => self.quantity(ctx, a) >= self.quantity(ctx, b),
            // Recorded when the ability adds mana (see `mana_added`).
            Condition::Kicked => self.kicked.contains(&ctx.source),
            Condition::Awakened => self.awakened.contains(&ctx.source),
            Condition::CastWhenSorceryCouldnt => self.instant_cast.contains(&ctx.source),
            Condition::AnyOf(cs) => cs.iter().any(|c| self.condition(ctx, c)),
            Condition::Designated(d) => self.designations.contains(&(ctx.source, *d)),
            Condition::SpellsCastLastTurn(n) => self.cast_last_turn.iter().any(|(_, k)| k >= n),
            Condition::OpponentDealtDamageThisTurn => self.opponent_damaged(ctx.controller),
            Condition::FaceDown => self.face_down_card(ctx.source).is_some(),
            Condition::Bargained => self.bargained.contains(&ctx.source),
            Condition::GiftPromised => self.gifts.iter().any(|(s, _)| *s == ctx.source),
            Condition::WasCast => self.cast_permanents.contains(&ctx.source),
            Condition::ThisAttached => self.attached_to(ctx.source).is_some(),
            Condition::ThisUnpaired => self.partner(ctx.source).is_none(),
            // CR 721.2a: a station symbol.
            Condition::Station(n) => {
                self.counters_on(ctx.source, kiln_cards::ir::CounterKind::Charge) >= *n
            }
            Condition::ClassLevelAtLeast(n) => {
                self.class_levels
                    .iter()
                    .find(|x| x.0 == ctx.source)
                    .map_or(1, |x| x.1)
                    >= *n
            }
            Condition::ActivePlayerControlsAttached => matches!(
                self.attached_to(ctx.source),
                Some(Target::Object(h)) if self.obj(h).is_some_and(|o| o.controller == self.turn.active)
            ),
            Condition::AttachedToMatches(f) => matches!(
                self.attached_to(ctx.source),
                Some(Target::Object(h)) if self.matches_filter(h, f, ctx.controller, Some(ctx.source))
            ),
            Condition::TriggeringFirstTappedThisTurn => ctx.triggering_object.is_some_and(|id| {
                self.tapped_this_turn
                    .iter()
                    .find(|x| x.0 == id)
                    .is_some_and(|x| x.1 == 1)
            }),
            Condition::NotDoneThisTurn => !self
                .done_this_turn
                .contains(&(ctx.source, ctx.ability.ability)),
            Condition::TriggeringMatches(f) => ctx
                .triggering_object
                .is_some_and(|id| self.matches_card(ctx, id, f)),
            // Dethrone: it attacks that player, not a planeswalker or battle
            // the player controls or protects (CR 702.105a, 506.2).
            Condition::TriggeringPlayerMostLife => {
                ctx.triggering_player.is_some_and(|p| {
                    let life = self.player(p).life;
                    self.players
                        .iter()
                        .filter(|q| q.in_game())
                        .all(|q| q.life <= life)
                }) && !ctx.triggering_object.is_some_and(|o| {
                    self.combat.as_ref().is_some_and(|c| {
                        c.attackers
                            .iter()
                            .any(|a| a.object == o && a.planeswalker.is_some())
                    })
                })
            }
            Condition::AnyPlayerLifeAtMost(n) => {
                self.players.iter().any(|p| p.in_game() && p.life <= *n)
            }
            Condition::YouAreMonarch => self.monarch_player() == Some(ctx.controller),
            // CR 500.8: no combat phase has ended this turn.
            Condition::FirstCombatPhase => self.combats_ended == 0,
            Condition::OpponentControlsMore(f) => {
                let mine = ObjectFilter {
                    controller: kiln_cards::ir::PlayerRel::You,
                    ..f.clone()
                };
                let controlled = |p: PlayerId| {
                    self.objects
                        .iter()
                        .filter(|(id, o)| {
                            zone_matches(ZoneName::Battlefield, o.zone)
                                && self.matches_filter(*id, &mine, p, Some(ctx.source))
                        })
                        .count()
                };
                let you = controlled(ctx.controller);
                self.players
                    .iter()
                    .filter(|p| p.in_game() && p.id != ctx.controller)
                    .any(|p| controlled(p.id) > you)
            }
            // CR 702.30a: since the beginning of its controller's last upkeep.
            Condition::CameUnderControlSinceLastUpkeep => self.obj(ctx.source).is_some_and(|o| {
                let prev = self
                    .prev_turns
                    .iter()
                    .find(|x| x.0 == o.controller)
                    .map_or(0, |x| x.1);
                o.control_since >= prev
            }),
            Condition::CastFromGraveyard => {
                self.graveyard_casts.iter().any(|(s, _)| *s == ctx.source)
            }
            Condition::Evoked => self.evoked.contains(&ctx.source),
            Condition::Escaped => self.escaped.contains(&ctx.source),
            Condition::TargetsLegal(n) => {
                (0..usize::from(*n)).all(|i| ctx.targets.get(i).is_some_and(|s| !s.is_empty()))
            }
            Condition::TargetMatches { target, filter } => ctx
                .targets
                .get(usize::from(*target))
                .and_then(|slot| slot.first())
                .is_some_and(|t| match t {
                    Target::Object(id) => self.matches_card(ctx, *id, filter),
                    Target::Player(_) | Target::StackAbility { .. } => false,
                }),
            Condition::RememberedMatches { name, filter } => ctx
                .remembered
                .iter()
                .find(|(k, _)| k == name)
                .is_some_and(|(_, ids)| ids.iter().any(|id| self.matches_card(ctx, *id, filter))),
            Condition::YouAttackedThisTurn => self.attacked_this_turn.contains(&ctx.controller),
            Condition::AttackedWithAtLeast(n) => {
                self.attackers_this_turn
                    .iter()
                    .filter(|(p, _)| *p == ctx.controller)
                    .count()
                    >= *n as usize
            }
            Condition::CreatedTokenThisTurn => {
                self.tokens_created_this_turn.contains(&ctx.controller)
            }
            Condition::UnusedThisTurn => !self
                .activated_this_turn
                .contains(&(ctx.source, ctx.ability.ability)),
            Condition::TopOfLibraryMatches { who, filter } => self
                .player_ref(ctx, who)
                .and_then(|p| self.player(p).library.last().copied())
                .is_some_and(|top| self.matches_card(ctx, top, filter)),
            Condition::Not(c) => !self.condition(ctx, c),
            Condition::TriggeringPlayersTurn => ctx.triggering_player == Some(self.turn.active),
            Condition::All(cs) => cs.iter().all(|c| self.condition(ctx, c)),
            // CR 903.3d: a commander on the battlefield the controller controls.
            Condition::ControlCommander => self.controls_commander(ctx.controller),
        }
    }

    /// Outcomes of a mana spec the game computes now (M6 plan C10), for the
    /// ability in `ctx`. Distinct bags, in WUBRG order; none if it makes no mana.
    pub(crate) fn dynamic_mana_bags(&self, spec: &ManaSpec, ctx: &EffectCtx) -> Vec<ManaBag> {
        let one_each = |cs: kiln_types::Colors| -> Vec<ManaBag> {
            cs.iter()
                .map(|c| {
                    let mut b = [0; 6];
                    b[ManaType::of_color(c).index()] = 1;
                    b
                })
                .collect()
        };
        let n = |q: &Quantity| u8::try_from(self.amount(ctx, q)).unwrap_or(u8::MAX);
        match spec {
            // CR 903.4f: no commander, no mana; a colorless identity, none either.
            ManaSpec::CommanderIdentity => self
                .commander_identity(ctx.controller)
                .map(one_each)
                .unwrap_or_default(),
            ManaSpec::ColorOf(r) => one_each(
                self.object_refs(ctx, r)
                    .iter()
                    .filter_map(|id| self.chars(*id).map(|c| c.colors()))
                    .fold(kiln_types::Colors::COLORLESS, kiln_types::Colors::union),
            ),
            ManaSpec::ColorsAmong(f) => one_each(
                self.battlefield
                    .iter()
                    .filter(|id| self.matches_filter(**id, f, ctx.controller, Some(ctx.source)))
                    .filter_map(|id| self.chars(*id).map(|c| c.colors()))
                    .fold(kiln_types::Colors::COLORLESS, kiln_types::Colors::union),
            ),
            ManaSpec::OpponentLandColors => one_each(self.opponent_land_colors(ctx.controller)),
            ManaSpec::YourLandTypes => self
                .land_mana_types(ctx.controller, true)
                .iter()
                .enumerate()
                .filter(|(_, has)| **has)
                .map(|(i, _)| {
                    let mut b = [0; 6];
                    b[i] = 1;
                    b
                })
                .collect(),
            // Vivid: one of each color at once, a single outcome.
            ManaSpec::EachColorAmong(f) => {
                let colors = self
                    .battlefield
                    .iter()
                    .filter(|id| self.matches_filter(**id, f, ctx.controller, Some(ctx.source)))
                    .filter_map(|id| self.chars(*id).map(|c| c.colors()))
                    .fold(kiln_types::Colors::COLORLESS, kiln_types::Colors::union);
                let mut bag = [0u8; 6];
                for c in colors.iter() {
                    bag[ManaType::of_color(c).index()] = 1;
                }
                if bag.iter().all(|x| *x == 0) {
                    Vec::new()
                } else {
                    vec![bag]
                }
            }
            ManaSpec::NotedType(name) => self
                .object_var(ctx.source, name)
                .and_then(|i| ManaType::ALL.get(usize::try_from(i).ok()?).copied())
                .map(|t| {
                    let mut bag = [0u8; 6];
                    bag[t.index()] = 1;
                    vec![bag]
                })
                .unwrap_or_default(),
            // Thriving lands: the fixed mana, or the chosen color's.
            ManaSpec::FixedOrChosenColor { fixed, store } => {
                let mut out: Vec<ManaBag> = Vec::new();
                if let Some(unit) = crate::card::mana_output(&ManaSpec::Fixed(fixed.clone()))
                    .ok()
                    .and_then(|alts| alts.into_iter().next())
                {
                    let mut bag = [0u8; 6];
                    for t in ManaType::ALL {
                        let k = unit.iter().filter(|u| **u == t.bit()).count();
                        bag[t.index()] = u8::try_from(k).unwrap_or(0);
                    }
                    out.push(bag);
                }
                if let Some(c) = self
                    .object_var(ctx.source, store)
                    .and_then(|i| Color::ALL.get(usize::try_from(i).ok()?).copied())
                {
                    out.extend(one_each(kiln_types::Colors::single(c)));
                }
                // WUBRG, then colorless (descending bag order).
                out.sort_unstable_by(|a, b| b.cmp(a));
                out.dedup();
                out
            }
            ManaSpec::ChosenColor(name) => self
                .object_var(ctx.source, name)
                .and_then(|i| Color::ALL.get(usize::try_from(i).ok()?).copied())
                .map(|c| one_each(kiln_types::Colors::single(c)))
                .unwrap_or_default(),
            ManaSpec::Times { mana, times } => {
                let times = n(times);
                let Some(unit) = crate::card::mana_output(&ManaSpec::Fixed(mana.clone()))
                    .ok()
                    .and_then(|alts| alts.into_iter().next())
                else {
                    return Vec::new();
                };
                let mut bag = [0u8; 6];
                for t in ManaType::ALL {
                    let per = unit.iter().filter(|u| **u == t.bit()).count();
                    bag[t.index()] = u8::try_from(per).unwrap_or(0).saturating_mul(times);
                }
                if bag.iter().all(|x| *x == 0) {
                    Vec::new()
                } else {
                    vec![bag]
                }
            }
            // Nykthos: a color, and as much of it as your devotion to it
            // (CR 700.5). A color with no devotion adds nothing.
            ManaSpec::DevotionOfChosen => {
                let mut out = Vec::new();
                for c in Color::ALL {
                    let k = self.devotion(ctx.controller, &c.letter().to_string());
                    if k > 0 {
                        let mut bag = [0u8; 6];
                        bag[ManaType::of_color(c).index()] = u8::try_from(k).unwrap_or(u8::MAX);
                        out.push(bag);
                    }
                }
                out
            }
            // Metalworker: the player reveals any number of the matching
            // cards in their hand (CR 701.20a); each number revealed is an
            // option. Which cards are revealed changes only what the other
            // players know, so the option is the number.
            ManaSpec::PerRevealed { mana, filter } => {
                let k = self
                    .player(ctx.controller)
                    .hand
                    .iter()
                    .filter(|id| self.matches_card(ctx, **id, filter))
                    .count();
                let Some(unit) = crate::card::mana_output(&ManaSpec::Fixed(mana.clone()))
                    .ok()
                    .and_then(|alts| alts.into_iter().next())
                else {
                    return Vec::new();
                };
                let mut out = Vec::new();
                for times in (1..=k).rev() {
                    let mut bag = [0u8; 6];
                    for t in ManaType::ALL {
                        let per = unit.iter().filter(|u| **u == t.bit()).count();
                        bag[t.index()] = u8::try_from(per.saturating_mul(times)).unwrap_or(u8::MAX);
                    }
                    out.push(bag);
                }
                out
            }
            // "X {G} or X {W}": all X of one of them.
            ManaSpec::SameOfTimes { options, times } => {
                let k = usize::from(n(times));
                if k == 0 {
                    return Vec::new();
                }
                let mut out = Vec::new();
                for o in options {
                    if let Ok(alts) = crate::card::mana_output(&ManaSpec::Fixed(o.clone()))
                        && let Some(units) = alts.into_iter().next()
                        && let Some(&u) = units.first()
                    {
                        out.extend(
                            crate::card::expand_bags(&smallvec::smallvec![
                                smallvec::SmallVec::from_elem(u, k)
                            ])
                            .into_vec(),
                        );
                    }
                }
                out.sort_unstable();
                out.dedup();
                out
            }
            ManaSpec::OneOfTimes { options, times } => {
                let k = usize::from(n(times));
                let mask = options
                    .iter()
                    .filter_map(|o| crate::card::mana_output(&ManaSpec::Fixed(o.clone())).ok())
                    .filter_map(|alts| alts.into_iter().next())
                    .flatten()
                    .fold(0, |m, u| m | u);
                if k == 0 || mask == 0 {
                    return Vec::new();
                }
                crate::card::expand_bags(&smallvec::smallvec![smallvec::SmallVec::from_elem(
                    mask, k
                )])
                .into_vec()
            }
            ManaSpec::AnyOneColor(q) => {
                let k = n(q);
                if k == 0 {
                    return Vec::new();
                }
                one_each(kiln_types::Colors::ALL)
                    .into_iter()
                    .map(|mut b| {
                        for x in &mut b {
                            *x = x.saturating_mul(k);
                        }
                        b
                    })
                    .collect()
            }
            ManaSpec::AnyColor(q) => {
                let k = usize::from(n(q));
                crate::card::expand_bags(&smallvec::smallvec![smallvec::SmallVec::from_elem(
                    crate::card::ANY_COLOR,
                    k
                )])
                .into_iter()
                .filter(|b| b.iter().any(|x| *x > 0))
                .collect()
            }
            ManaSpec::Colorless(q) => {
                let k = n(q);
                if k == 0 {
                    Vec::new()
                } else {
                    vec![[0, 0, 0, 0, 0, k]]
                }
            }
            other => mana_bags(other),
        }
    }

    /// The mana a mana ability's effect would make now: its `AddMana`, or the
    /// branch of an "if ..., instead" that applies.
    pub(crate) fn mana_effect_bags(&self, e: &Effect, ctx: &EffectCtx) -> Vec<ManaBag> {
        match e {
            Effect::AddMana { mana, .. } => {
                if crate::card::is_dynamic_spec(mana) {
                    self.dynamic_mana_bags(mana, ctx)
                } else {
                    mana_bags(mana)
                }
            }
            Effect::Seq(v) => v
                .iter()
                .flat_map(|x| self.mana_effect_bags(x, ctx))
                .collect(),
            // "where X is …": X first, then the mana.
            Effect::WithX { x, effect } => {
                let mut c = ctx.clone();
                c.x = self.amount(ctx, x);
                self.mana_effect_bags(effect, &c)
            }
            Effect::If {
                condition,
                then,
                otherwise,
            } => {
                if self.condition(ctx, condition) {
                    self.mana_effect_bags(then, ctx)
                } else {
                    otherwise
                        .as_deref()
                        .map(|o| self.mana_effect_bags(o, ctx))
                        .unwrap_or_default()
                }
            }
            _ => Vec::new(),
        }
    }

    /// A choice made as `id` entered (CR 614.12).
    pub(crate) fn object_var(&self, id: ObjectId, name: &str) -> Option<i64> {
        self.object_vars
            .iter()
            .find(|(o, k, _)| *o == id && k == name)
            .map(|(_, _, v)| *v)
    }

    /// CR 106.7: the colors lands `p`'s opponents control could produce.
    /// Abilities of the same kind ("a land an opponent controls could
    /// produce") are ignored: they define no type of mana for each other.
    fn opponent_land_colors(&self, p: PlayerId) -> kiln_types::Colors {
        let types = self.land_mana_types(p, false);
        let mut out = kiln_types::Colors::COLORLESS;
        for c in Color::ALL {
            if types[ManaType::of_color(c).index()] {
                out.insert(c);
            }
        }
        out
    }

    /// The types of mana lands could produce (CR 106.7): lands `p`'s
    /// opponents control (`yours` false) or lands `p` controls. Lands whose
    /// mana is itself "any type a land could produce" add nothing.
    fn land_mana_types(&self, p: PlayerId, yours: bool) -> [bool; 6] {
        let mut out = [false; 6];
        for &id in &self.battlefield {
            let Some(o) = self.obj(id) else { continue };
            let is_land = self
                .chars(id)
                .is_some_and(|c| c.type_line().has_type(kiln_types::CardType::Land));
            if (o.controller == p) != yours || !self.in_game(o.controller) || !is_land {
                continue;
            }
            for (r, m) in self.mana_abilities_of(id) {
                let bags: Vec<ManaBag> = if m.dynamic {
                    let ctx = EffectCtx::new(r, id, o.controller);
                    let mut v = Vec::new();
                    if let Some(Ability::Activated(x)) = self.ability_at(r) {
                        x.effect.walk(&mut |e| {
                            if let Effect::AddMana { mana, .. } = e
                                && !matches!(
                                    mana,
                                    ManaSpec::OpponentLandColors | ManaSpec::YourLandTypes
                                )
                            {
                                v.extend(self.dynamic_mana_bags(mana, &ctx));
                            }
                        });
                    }
                    v
                } else {
                    m.bags.to_vec()
                };
                for b in bags {
                    for (i, n) in b.iter().enumerate() {
                        if *n > 0 {
                            out[i] = true;
                        }
                    }
                }
            }
        }
        out
    }

    /// A card filter with names resolved from the context (`named` refers to a chosen name).
    /// The card types `id` has, one bit per type in `CardType::ALL`.
    fn card_type_mask(&self, id: ObjectId) -> i64 {
        let Some(c) = self.chars(id) else { return 0 };
        let mut mask = 0i64;
        for (i, t) in kiln_types::CardType::ALL.iter().enumerate() {
            if c.type_line().card_types.contains(t) {
                mask |= 1 << i;
            }
        }
        mask
    }

    fn matches_card(&self, ctx: &EffectCtx, id: ObjectId, f: &ObjectFilter) -> bool {
        // "each other creature" after "target creature" in a spell: not that
        // target (CR 608.2c).
        if let Some(k) = f.not_target
            && self
                .object_refs(ctx, &ObjectRef::Target(k))
                .into_vec()
                .contains(&id)
        {
            return false;
        }
        // "shares a card type with it" (CR 205.2a).
        if let Some(store) = &f.card_type_in {
            let noted = ctx
                .vars
                .iter()
                .find(|(k, _)| k == store)
                .map_or(0, |(_, v)| *v);
            if noted & self.card_type_mask(id) == 0 {
                return false;
            }
        }
        if let Some(store) = &f.named {
            let def = self.obj(id).map(|o| o.def);
            match ctx.names.iter().find(|(k, _)| k == store) {
                Some((_, chosen)) => {
                    if chosen.is_none() || def != *chosen {
                        return false;
                    }
                }
                // No name was chosen under this key: a printed name ("a card
                // named Lore Weaver", partner with, CR 702.124j).
                None => {
                    if def.is_none_or(|d| self.def(d).name.to_lowercase() != store.to_lowercase()) {
                        return false;
                    }
                }
            }
        }
        if let Some(name) = &f.not_remembered
            && ctx
                .remembered
                .iter()
                .any(|(k, v)| k == name && v.contains(&id))
        {
            return false;
        }
        // "from among those cards", or what a linked ability of the source
        // exiled ("a creature card exiled with ~", CR 607.2a).
        if let Some(name) = &f.remembered
            && !match ctx.remembered.iter().find(|(k, _)| k == name) {
                Some((_, v)) => v.contains(&id),
                None => self
                    .linked
                    .iter()
                    .any(|(s, k, v)| *s == ctx.source && k == name && v.contains(&id)),
            }
        {
            return false;
        }
        let mut f2 = f.clone();
        f2.named = None;
        f2.zone = None;
        // "with mana value X or less" inside an effect: the effect's X (a
        // `with_x`'s, Birthing Ritual), not a stack item's announced one.
        if f2.max_power_x || f2.max_mana_value_x || f2.mana_value_x {
            let x = i64::from(ctx.x);
            let mv = i64::from(self.mana_value_of(id));
            if (f2.max_power_x && i64::from(self.power(id)) > x)
                || (f2.max_mana_value_x && mv > x)
                || (f2.mana_value_x && mv != x)
            {
                return false;
            }
            f2.max_power_x = false;
            f2.max_mana_value_x = false;
            f2.mana_value_x = false;
        }
        // "with mana value equal to [amount]" (Aether Vial; CR 202.3).
        if let Some(q) = f2.mana_value_is.take()
            && i64::from(self.mana_value_of(id)) != self.quantity(ctx, &q)
        {
            return false;
        }
        self.matches_filter(id, &f2, ctx.controller, Some(ctx.source))
    }

    // ---- object sets -------------------------------------------------------

    /// Objects a set denotes right now. `ChosenFrom` sets go through [`Game::pick_for`].
    fn set_now(&self, ctx: &EffectCtx, set: &ObjectSet) -> Vec<ObjectId> {
        match set {
            ObjectSet::Zone { owner, zone } => {
                self.player_ref(ctx, owner).map_or_else(Vec::new, |p| {
                    let pl = self.player(p);
                    match zone {
                        ZoneName::Graveyard => pl.graveyard.clone(),
                        ZoneName::Hand => pl.hand.clone(),
                        ZoneName::Library => pl.library.clone(),
                        _ => Vec::new(),
                    }
                })
            }
            ObjectSet::One(r) => self.object_refs(ctx, r).into_vec(),
            ObjectSet::All(f) => {
                let zone = f.zone.unwrap_or(ZoneName::Battlefield);
                self.objects_in_named_zone(zone)
                    .into_iter()
                    .filter(|id| self.matches_card(ctx, *id, f))
                    .collect()
            }
            ObjectSet::TopOfLibrary { owner, count } => match self.player_ref(ctx, owner) {
                Some(p) => self.top_cards(p, self.amount(ctx, count)),
                None => Vec::new(),
            },
            ObjectSet::ChosenFrom { .. } => Vec::new(),
            ObjectSet::ControlledBy { who, filter } => match self.player_ref(ctx, who) {
                Some(p) => self
                    .battlefield
                    .iter()
                    .copied()
                    .filter(|id| {
                        self.obj(*id).is_some_and(|o| o.controller == p)
                            && self.matches_card(ctx, *id, filter)
                    })
                    .collect(),
                None => Vec::new(),
            },
        }
    }

    fn objects_in_named_zone(&self, z: ZoneName) -> Vec<ObjectId> {
        match z {
            ZoneName::Battlefield => self.battlefield.clone(),
            ZoneName::Exile => self.exile.clone(),
            ZoneName::Stack => self
                .stack
                .iter()
                .filter(|s| s.is_spell())
                .map(|s| s.object)
                .collect(),
            ZoneName::Command => self.cmd.zone.clone(),
            ZoneName::Hand | ZoneName::Library | ZoneName::Graveyard => self
                .players
                .iter()
                .flat_map(|p| match z {
                    ZoneName::Hand => p.hand.clone(),
                    ZoneName::Library => p.library.clone(),
                    _ => p.graveyard.clone(),
                })
                .collect(),
        }
    }

    /// For a `ChosenFrom` set: the pick that chooses its members.
    fn pick_for(&self, t: &EffectTask, set: &ObjectSet, purpose: CardPurpose) -> Option<Pick> {
        let ObjectSet::ChosenFrom {
            who,
            zone,
            filter,
            count,
        } = set
        else {
            return None;
        };
        let who = self.player_ref(&t.ctx, who)?;
        let candidates: Vec<ObjectId> = match zone {
            ZoneName::Hand => self.player(who).hand.clone(),
            ZoneName::Graveyard => self.player(who).graveyard.clone(),
            ZoneName::Library => self.player(who).library.clone(),
            ZoneName::Battlefield => self
                .battlefield
                .iter()
                .copied()
                .filter(|id| self.obj(*id).is_some_and(|o| o.controller == who))
                .collect(),
            // CR 903.3: the commanders `who` owns in the command zone.
            ZoneName::Command => self
                .cmd
                .zone
                .iter()
                .copied()
                .filter(|id| {
                    self.obj(*id).is_some_and(|o| o.owner == who) && self.is_commander(*id)
                })
                .collect(),
            // "a creature card exiled with ~" (CR 607.2a): exile is shared.
            ZoneName::Exile => self.exile.clone(),
            ZoneName::Stack => Vec::new(),
        }
        .into_iter()
        .filter(|id| self.matches_card(&t.ctx, *id, filter))
        .collect();
        let count = self.amount(&t.ctx, count);
        Some(exact_pick(
            who,
            purpose,
            candidates,
            count,
            AfterPick::Discard,
        ))
    }

    /// [`Game::own_permanents`] that can be sacrificed now.
    fn own_sacrificeable(&self, ctx: &EffectCtx, who: PlayerId, f: &ObjectFilter) -> Vec<ObjectId> {
        let mut v = self.own_permanents(ctx, who, f);
        if !self.cant_sacrifice.is_empty() {
            v.retain(|id| !self.cant_sacrifice.contains(id));
        }
        v
    }

    fn own_permanents(&self, ctx: &EffectCtx, who: PlayerId, f: &ObjectFilter) -> Vec<ObjectId> {
        self.battlefield
            .iter()
            .copied()
            .filter(|id| {
                self.obj(*id).is_some_and(|o| o.controller == who) && self.matches_card(ctx, *id, f)
            })
            .collect()
    }

    pub(crate) fn on_battlefield_now(&self, id: ObjectId) -> bool {
        // A phased-out permanent is treated as though it doesn't exist (CR 702.26b).
        self.obj(id).is_some_and(|o| o.zone == ZoneId::Battlefield)
            && self.battlefield.contains(&id)
    }

    /// The top `n` cards of `p`'s library, top first.
    fn top_cards(&self, p: PlayerId, n: u32) -> Vec<ObjectId> {
        self.player(p)
            .library
            .iter()
            .rev()
            .take(n as usize)
            .copied()
            .collect()
    }

    // ---- primitive actions ------------------------------------------------

    /// Moves an object, recording last known information first (CR 608.2h).
    fn fx_move(
        &mut self,
        ctx: &mut EffectCtx,
        id: ObjectId,
        to: ZoneId,
        top: bool,
    ) -> Option<ObjectId> {
        self.fx_move_with(ctx, id, to, top, |_, _| {})
    }

    fn fx_move_with(
        &mut self,
        ctx: &mut EffectCtx,
        id: ObjectId,
        to: ZoneId,
        top: bool,
        entering: impl FnOnce(&mut Self, ObjectId),
    ) -> Option<ObjectId> {
        if let Some(k) = self.known(ctx, id) {
            ctx.lki.push(k);
        }
        let new = self.move_object_with(id, to, top, entering);
        follow_source(ctx, id, new, to);
        follow_remembered(ctx, id, new, to);
        new
    }

    /// The zone a destination means for `id` (its owner's zones).
    fn destination_zone(&self, id: ObjectId, to: Destination) -> Option<ZoneId> {
        let owner = self.obj(id)?.owner;
        Some(match to {
            Destination::TopOfLibrary
            | Destination::BottomOfLibrary
            | Destination::SecondFromTop => ZoneId::Library(owner),
            Destination::Hand => ZoneId::Hand(owner),
            Destination::Graveyard => ZoneId::Graveyard(owner),
            Destination::Exile | Destination::ExileFaceDown => ZoneId::Exile,
            Destination::Battlefield
            | Destination::BattlefieldTapped
            | Destination::BattlefieldAttacking => ZoneId::Battlefield,
            Destination::CommandZone => ZoneId::Command,
        })
    }

    /// [`Game::place`], unless a commander's owner must first answer
    /// CR 903.9b: then a `Place` frame asks and moves it after this step.
    fn place_or_defer(&mut self, t: &mut EffectTask, id: ObjectId, to: Destination, who: PlayerId) {
        let needs = self
            .destination_zone(id, to)
            .is_some_and(|z| self.commander_choice_needed(id, z).is_some())
            || (matches!(
                to,
                Destination::Battlefield
                    | Destination::BattlefieldTapped
                    | Destination::BattlefieldAttacking
            ) && (self.entering_question(id, who).is_some()
                || self.aura_hosts(id).is_some_and(|h| h.len() > 1)));
        if needs {
            t.frames.push(Frame::Place {
                ids: vec![id],
                to,
                who,
            });
        } else {
            self.place(&mut t.ctx, id, to, who);
        }
    }

    /// Puts an object into a destination. Cards already in their owner's
    /// library are reordered in place (moving within a zone isn't a zone change).
    fn place(&mut self, ctx: &mut EffectCtx, id: ObjectId, to: Destination, who: PlayerId) {
        let Some(o) = self.obj(id).copied() else {
            return;
        };
        // CR 702.26b: a phased-out permanent is treated as though it doesn't exist.
        if o.zone == ZoneId::Battlefield && !self.on_battlefield_now(id) {
            return;
        }
        let owner = o.owner;
        match to {
            Destination::TopOfLibrary | Destination::BottomOfLibrary => {
                let top = to == Destination::TopOfLibrary;
                if o.zone == ZoneId::Library(owner) {
                    let lib = &mut self.player_mut(owner).library;
                    lib.retain(|x| *x != id);
                    if top { lib.push(id) } else { lib.insert(0, id) }
                } else {
                    self.fx_move(ctx, id, ZoneId::Library(owner), top);
                }
            }
            // On top, then under the card that was on top (the library's
            // top is its last element). With one other card that's the
            // bottom, as CR 401.7 says; with none it's the only card.
            Destination::SecondFromTop => {
                let new = if o.zone == ZoneId::Library(owner) {
                    let lib = &mut self.player_mut(owner).library;
                    lib.retain(|x| *x != id);
                    lib.push(id);
                    Some(id)
                } else {
                    self.fx_move(ctx, id, ZoneId::Library(owner), true)
                };
                let lib = &mut self.player_mut(owner).library;
                let n = lib.len();
                if n >= 2 && new.is_some_and(|x| lib[n - 1] == x) {
                    lib.swap(n - 1, n - 2);
                }
            }
            Destination::Hand => {
                self.fx_move(ctx, id, ZoneId::Hand(owner), true);
            }
            Destination::Graveyard => {
                self.fx_move(ctx, id, ZoneId::Graveyard(owner), true);
            }
            Destination::Exile => {
                self.fx_move(ctx, id, ZoneId::Exile, true);
            }
            // CR 408: a commander returned to the command zone.
            Destination::CommandZone => {
                self.fx_move(ctx, id, ZoneId::Command, true);
            }
            // CR 406.3: no player may look at it.
            Destination::ExileFaceDown => {
                if let Some(new) = self.fx_move(ctx, id, ZoneId::Exile, true) {
                    self.face_down.push(new);
                }
            }
            Destination::Battlefield
            | Destination::BattlefieldTapped
            | Destination::BattlefieldAttacking => {
                // Grafdigger's Cage: it stays where it is.
                if self.entering_prohibited(id) {
                    return;
                }
                // CR 303.4f-g: an Aura enters attached to what it enchants, or
                // stays where it is if nothing is legal.
                let host = match self.aura_hosts(id) {
                    None => self
                        .entering_hosts
                        .iter()
                        .position(|(a, _)| *a == id)
                        .map(|i| self.entering_hosts.remove(i).1),
                    Some(hosts) => match hosts.as_slice() {
                        [] => return,
                        [only] => Some(Target::Object(*only)),
                        // Every path asks first (invariant 11 catches a miss).
                        _ => {
                            self.unasked_entering += 1;
                            return;
                        }
                    },
                };
                // CR 614.1a: "if this would enter, … instead" (R4: it runs after this effect).
                let applied = ctx.applied.clone();
                if self.replace_entering(id, who, &applied) {
                    return;
                }
                if let Some(k) = self.known(ctx, id) {
                    ctx.lki.push(k);
                }
                let attacking = to == Destination::BattlefieldAttacking;
                // "Tapped and attacking" enters tapped (CR 508.4).
                let tapped = attacking
                    || to == Destination::BattlefieldTapped
                        && !self
                            .obj(id)
                            .is_some_and(|o| self.enters_untapped(o.def, who));
                let counters = self.entering_counters(id, ZoneId::Battlefield);
                let extra = ctx.entering_extra;
                // CR 110.2: it enters under the control of the player putting
                // it there; CR 110.5b: tapped if the effect says so.
                let new = self.move_object_with(id, ZoneId::Battlefield, true, |g, new| {
                    if let Some(n) = g.objects.get_mut(new) {
                        n.controller = who;
                        n.tapped |= tapped;
                    }
                    g.bump_layers();
                    g.add_entering_counters(new, &counters);
                    if let Some((kind, n)) = extra {
                        g.add_counters(new, kind, n);
                    }
                });
                if let (Some(new), Some(h)) = (new, host) {
                    self.attach(new, h, false);
                }
                follow_source(ctx, id, new, ZoneId::Battlefield);
                follow_remembered(ctx, id, new, ZoneId::Battlefield);
                // CR 508.4: what it attacks is chosen once the move is done.
                if attacking && let Some(new) = new {
                    ctx.entered_attacking.push(new);
                    self.bump_state_statics();
                }
            }
        }
    }

    /// CR 701.8a; indestructible permanents aren't destroyed (CR 702.12b).
    /// Whether it was destroyed (a replacement may still send it elsewhere).
    fn destroy(&mut self, ctx: &mut EffectCtx, id: ObjectId, no_regen: bool) -> bool {
        let Some(o) = self.obj(id).copied() else {
            return false;
        };
        if o.zone != ZoneId::Battlefield
            || self.keywords(id).has(crate::card::Keywords::INDESTRUCTIBLE)
        {
            return false;
        }
        // CR 122.1c: destruction by an effect removes a shield counter instead.
        if self.counters_on(id, kiln_cards::ir::CounterKind::Shield) > 0 {
            self.remove_counters(id, kiln_cards::ir::CounterKind::Shield, 1);
            return false;
        }
        if !no_regen && self.try_regenerate(id) {
            return false;
        }
        self.log(Event::Destroyed { object: id });
        self.fx_move(ctx, id, ZoneId::Graveyard(o.owner), true);
        true
    }

    fn exile_all(
        &mut self,
        ctx: &mut EffectCtx,
        ids: &[ObjectId],
        remember: Option<String>,
        face_down: bool,
    ) {
        let mut new_ids = SmallVec::new();
        for &id in ids {
            if self.obj(id).is_some_and(|o| o.zone != ZoneId::Exile)
                && let Some(new) = self.fx_move_with(ctx, id, ZoneId::Exile, true, |game, new| {
                    if face_down {
                        game.face_down.push(new);
                    }
                })
            {
                new_ids.push(new);
            }
        }
        if let Some(name) = remember {
            // CR 607.2a: a permanent's ability that exiles links the cards to
            // the permanent's other abilities.
            // Every card the ability exiles stays linked ("cards exiled with
            // this", accumulating).
            if self.on_battlefield(ctx.source) {
                let source = ctx.source;
                match self
                    .linked
                    .iter_mut()
                    .find(|(s, k, _)| *s == source && *k == name)
                {
                    Some((_, _, v)) => v.extend(new_ids.iter().copied()),
                    None => self.linked.push((source, name.clone(), new_ids.clone())),
                }
                self.bump_layers();
            }
            ctx.remembered.retain(|(k, _)| *k != name);
            ctx.remembered.push((name, new_ids));
        }
    }

    /// A keyword for a while (layer 6, CR 613.1f): as a flag, or as the
    /// keyword ability itself when the flag can't carry it (protection from
    /// a quality, ward, exalted…).
    fn grant_keyword(
        &mut self,
        affected: SmallVec<[ObjectId; 4]>,
        keyword: &kiln_cards::ir::Keyword,
        duration: crate::layers::Duration,
    ) {
        if !crate::card::is_flag_keyword(keyword)
            && let Some(gid) = self
                .pool
                .granted(&kiln_cards::ir::Ability::Keyword(keyword.clone()))
        {
            self.add_effect(
                affected,
                crate::layers::LayerEffect::GrantAbilities(gid),
                duration,
            );
            return;
        }
        self.add_effect(
            affected,
            crate::layers::LayerEffect::GrantKeyword(Box::new(keyword.clone())),
            duration,
        );
    }

    /// Craft's materials (CR 702.167b): permanents `who` controls other than
    /// the source, and cards in their graveyard, that match.
    fn craft_candidates(&self, ctx: &EffectCtx, who: PlayerId, f: &ObjectFilter) -> Vec<ObjectId> {
        let mut out: Vec<ObjectId> = self
            .own_permanents(ctx, who, f)
            .into_iter()
            .filter(|id| *id != ctx.source)
            .collect();
        out.extend(
            self.player(who)
                .graveyard
                .iter()
                .copied()
                .filter(|id| self.matches_card(ctx, *id, f)),
        );
        out
    }

    /// Records what a craft cost exiled on the ability being paid for, read
    /// back as remembered objects when it resolves (CR 702.167c).
    fn note_craft_paid(&mut self, name: &str, ctx: &EffectCtx, ids: &[ObjectId]) {
        let known: Vec<Lki> = ids.iter().filter_map(|id| self.known(ctx, *id)).collect();
        if let Some(item) = self
            .stack
            .iter_mut()
            .rev()
            .find(|i| !i.is_spell() && i.trigger.is_none())
        {
            for k in known {
                item.paid.0.push((name.to_owned(), k));
            }
        }
    }

    /// `id` as it last existed on the battlefield: itself if it's there,
    /// otherwise this effect's last-known information about the same card
    /// (CR 608.2h; a creature it destroyed).
    fn battlefield_lki(&self, ctx: &EffectCtx, id: ObjectId) -> Option<Lki> {
        let o = self.obj(id)?;
        if o.zone == ZoneId::Battlefield {
            return self.known(ctx, id);
        }
        ctx.lki
            .iter()
            .rev()
            .find(|k| k.zone == ZoneId::Battlefield && k.def == o.def && k.owner == o.owner)
            .copied()
            .or_else(|| self.known(ctx, id))
    }

    /// K'rrik: each {B} in `who`'s cost may be paid with 2 life, as {B/P}
    /// (CR 107.4f). Applied once, as the payment starts.
    pub(crate) fn krrik_costs(&self, who: PlayerId, cost: &[CostPart]) -> Vec<CostPart> {
        if !cost
            .iter()
            .any(|c| matches!(c, CostPart::Mana(s) if s.contains("{B}")))
            || !self.player_has_rule(who, kiln_cards::ir::PlayerRuleKind::BlackManaAsTwoLife)
        {
            return cost.to_vec();
        }
        cost.iter()
            .map(|c| match c {
                CostPart::Mana(s) => CostPart::Mana(s.replace("{B}", "{B/P}")),
                other => other.clone(),
            })
            .collect()
    }

    /// Records a sacrifice for "you've sacrificed this turn" (Dargo).
    pub(crate) fn note_sacrificed(
        &mut self,
        id: ObjectId,
        by: PlayerId,
        paid_for: Option<ObjectId>,
    ) {
        let Some(c) = self.chars(id) else {
            return;
        };
        let mut mask = 0u8;
        for (bit, t) in [
            (1u8, kiln_types::CardType::Artifact),
            (2, kiln_types::CardType::Creature),
            (4, kiln_types::CardType::Enchantment),
            (8, kiln_types::CardType::Land),
            (16, kiln_types::CardType::Planeswalker),
            (32, kiln_types::CardType::Battle),
        ] {
            if c.is(t) {
                mask |= bit;
            }
        }
        self.sacrificed_this_turn.push((by, mask, paid_for));
    }

    pub(crate) fn sacrifice_all(&mut self, ctx: &mut EffectCtx, ids: &[ObjectId]) {
        // A spell's effects can find what its cost sacrificed (CR 400.7j):
        // remembered as "sacrificed", with last known information
        // (Eldritch Evolution).
        let for_spell = ctx.paying
            && self
                .stack
                .iter()
                .any(|i| i.is_spell() && i.object == ctx.source);
        // An activated ability being paid for is the topmost item (CR 602.2).
        let for_ability = ctx.paying
            && !for_spell
            && self
                .stack
                .last()
                .is_some_and(|i| !i.is_spell() && i.object == ctx.source && i.trigger.is_none());
        self.begin_leaving(ids);
        let mut sacrificed: SmallVec<[ObjectId; 2]> = SmallVec::new();
        for &id in ids {
            let Some(o) = self.obj(id).copied() else {
                continue;
            };
            if o.zone != ZoneId::Battlefield || self.cant_sacrifice.contains(&id) {
                continue;
            }
            if for_spell && let Some(k) = self.known(ctx, id) {
                self.cost_paid
                    .push((ctx.source, "sacrificed".to_owned(), k));
            }
            if for_ability
                && let Some(k) = self.known(ctx, id)
                && let Some(item) = self.stack.last_mut()
            {
                item.paid.0.push(("sacrificed".to_owned(), k));
            }
            self.note_sacrificed(id, o.controller, for_spell.then_some(ctx.source));
            self.log(Event::Sacrificed { object: id });
            if let Some(new) = self.fx_move(ctx, id, ZoneId::Graveyard(o.owner), true) {
                sacrificed.push(new);
            }
        }
        self.end_leaving();
        // "the sacrificed artifact" later in the effect (Transmute Artifact).
        if !sacrificed.is_empty() && !for_spell {
            ctx.remembered.retain(|(k, _)| k != "sacrificed");
            ctx.remembered.push(("sacrificed".to_owned(), sacrificed));
        }
    }

    /// A player's energy counters (CR 122.1).
    pub fn energy_of(&self, p: PlayerId) -> u32 {
        self.energy
            .iter()
            .find(|(q, _)| *q == p)
            .map_or(0, |(_, n)| *n)
    }

    /// Gives (or, negative, removes) energy counters (CR 122.1).
    fn add_energy(&mut self, p: PlayerId, n: i64) {
        let now = i64::from(self.energy_of(p));
        let next = u32::try_from((now + n).max(0)).unwrap_or(0);
        self.energy.retain(|(q, _)| *q != p);
        if next > 0 {
            let i = self.energy.partition_point(|(q, _)| *q < p);
            self.energy.insert(i, (p, next));
        }
    }

    /// CR 701.6a: a countered spell goes to its owner's graveyard.
    fn counter(&mut self, ctx: &mut EffectCtx, id: ObjectId) {
        self.counter_to(ctx, id, None);
    }

    /// Autumn's Veil: `p`'s spells can't be countered by spells of the
    /// rule's colors (the countering source is a spell on the stack).
    fn veiled_from_counter(&self, ctx: &EffectCtx, p: PlayerId) -> bool {
        if self.player_rules_eot.is_empty()
            || !self
                .stack
                .iter()
                .any(|s| s.object == ctx.source && s.is_spell())
        {
            return false;
        }
        let colors = self
            .obj(ctx.source)
            .map(|o| self.def(o.def).colors)
            .unwrap_or_default();
        self.player_rules_eot.iter().any(|(q, r)| {
            *q == p
                && matches!(r, kiln_cards::ir::PlayerRuleKind::SpellsCantBeCounteredBy(cs)
                    if Color::ALL.iter().any(|c| cs.contains(*c) && colors.contains(*c)))
        })
    }

    /// Counters spell `id`, into exile if `exile` (Force of Negation).
    /// Counters `id` (CR 701.6a), putting it into `to` instead of its
    /// owner's graveyard when given (on top, for a library).
    fn counter_to(
        &mut self,
        ctx: &mut EffectCtx,
        id: ObjectId,
        to: Option<ZoneId>,
    ) -> Option<ObjectId> {
        let o = self.obj(id).copied()?;
        // CR 101.2: "can't be countered" takes precedence.
        if o.zone != ZoneId::Stack
            || self.def(o.def).cant_be_countered()
            || self.uncounterable.contains(&id)
            || self.static_uncounterable(id)
            || self.has_player_rule(
                o.controller,
                kiln_cards::ir::PlayerRuleKind::SpellsCantBeCountered,
            )
            || self.veiled_from_counter(ctx, o.controller)
        {
            return None;
        }
        self.log(Event::Countered { object: id });
        let to = to.unwrap_or(ZoneId::Graveyard(o.owner));
        self.fx_move(ctx, id, to, true)
    }

    /// CR 702.62a-b: `id`, in exile, is suspended: at the beginning of its
    /// owner's upkeep a time counter comes off.
    pub(crate) fn suspend(&mut self, id: ObjectId) {
        let Some(o) = self.obj(id).copied() else {
            return;
        };
        if !self.suspended.contains(&id) {
            self.suspended.push(id);
        }
        self.delayed.push(crate::triggers::DelayedTrigger {
            trigger: kiln_cards::ir::Trigger::BeginningOf {
                step: kiln_cards::ir::StepName::Upkeep,
                whose: kiln_cards::ir::PlayerRel::You,
            },
            path: SmallVec::new(),
            ctx: EffectCtx::new(
                AbilityRef {
                    def: o.def,
                    ability: SUSPEND_UPKEEP,
                },
                id,
                o.owner,
            ),
            object: None,
        });
    }

    /// Suspend's upkeep trigger (CR 702.62a): "if this card is suspended,
    /// remove a time counter from it"; removing the last one triggers its
    /// cast ability, otherwise it waits for the next upkeep.
    pub(crate) fn suspend_upkeep(&mut self, t: &mut EffectTask) {
        let id = t.ctx.source;
        let Some(o) = self.obj(id).copied() else {
            return;
        };
        let time = kiln_cards::ir::CounterKind::Time;
        // CR 702.62b: suspended = exiled, has suspend, has a time counter.
        if o.zone != ZoneId::Exile
            || !self.suspended.contains(&id)
            || self.counters_on(id, time) == 0
        {
            return;
        }
        self.remove_counters(id, time, 1);
        if self.counters_on(id, time) > 0 {
            self.suspend(id);
            return;
        }
        let ctx = EffectCtx::new(
            AbilityRef {
                def: o.def,
                ability: SUSPEND_CAST,
            },
            id,
            o.owner,
        );
        self.log(Event::Triggered {
            source: id,
            def: o.def,
            ability: SUSPEND_CAST,
            controller: o.owner,
        });
        self.pending_triggers.push(crate::triggers::PendingTrigger {
            source: id,
            source_def: o.def,
            ability: SUSPEND_CAST,
            controller: o.owner,
            info: crate::triggers::TriggerInfo {
                became: None,
                object: None,
                player: None,
                lki: None,
                mana: None,
                stack_ability: None,
                amount: None,
            },
            delayed: Some(Box::new(crate::triggers::DelayedTrigger {
                trigger: kiln_cards::ir::Trigger::BeginningOf {
                    step: kiln_cards::ir::StepName::Upkeep,
                    whose: kiln_cards::ir::PlayerRel::You,
                },
                path: SmallVec::new(),
                ctx,
                object: None,
            })),
        });
    }

    /// After suspend's free cast: a creature spell cast this way gains
    /// haste (CR 702.62a).
    /// CR 702.185a: exile the warped permanent (if it's still the same
    /// object, CR 400.7); its owner may cast the card from exile once this
    /// turn has ended, for as long as it remains exiled.
    pub(crate) fn warp_exile(&mut self, t: &mut EffectTask) {
        let id = t.ctx.source;
        if !self.on_battlefield_now(id) {
            return;
        }
        let owner = self.obj(id).map(|o| o.owner);
        let turn = self.turn.number;
        if let Some(owner) = owner
            && let Some(new) = self.fx_move(&mut t.ctx, id, ZoneId::Exile, true)
            && self.obj(new).is_some_and(|o| o.zone == ZoneId::Exile)
        {
            self.cast_permissions.push(crate::state::Permission {
                card: new,
                player: owner,
                lands: false,
                any_mana: false,
                this_turn: false,
                group: None,
                next_turn_after: None,
                until_end_step: false,
                until_upkeep: false,
                free: false,
                owner_draws: false,
                after_turn: Some(turn),
                exiled_with: None,
                cond: None,
            });
        }
    }

    pub(crate) fn suspend_haste(&mut self, _t: &mut EffectTask) {
        if let Some(item) = self.stack.last()
            && item.is_spell()
            && item.cost == crate::decision::CastCost::WithoutPaying
            && self
                .chars(item.object)
                .is_some_and(|c| c.is(kiln_types::CardType::Creature))
        {
            let id = item.object;
            self.suspend_haste.push(id);
        }
    }

    /// CR 701.6a: an ability is countered by removing it from the stack (the
    /// most recent one with this source and ability index).
    fn counter_ability(&mut self, source: ObjectId, ability: u8) {
        if let Some(pos) = self
            .stack
            .iter()
            .rposition(|s| s.object == source && s.ability == Some(ability))
        {
            self.stack.remove(pos);
            self.log(Event::Countered { object: source });
        }
    }

    fn discard(&mut self, t: &mut EffectTask, p: PlayerId, what: &DiscardSpec) {
        match what {
            DiscardSpec::Hand => {
                let hand = self.player(p).hand.clone();
                self.discard_all(&mut t.ctx, p, &hand);
            }
            DiscardSpec::Chosen { count, filter } => {
                let n = self.amount(&t.ctx, count);
                let candidates: Vec<ObjectId> = self
                    .player(p)
                    .hand
                    .clone()
                    .into_iter()
                    .filter(|id| self.matches_card(&t.ctx, *id, filter))
                    .collect();
                t.frames.push(Frame::Pick(exact_pick(
                    p,
                    CardPurpose::Discard,
                    candidates,
                    n,
                    AfterPick::Discard,
                )));
            }
            // CR 701.9b: the hand is revealed; the effect's controller chooses.
            DiscardSpec::YouChoose { filter } => {
                let hand = self.player(p).hand.clone();
                self.log(Event::Revealed {
                    player: p,
                    objects: hand.clone(),
                });
                let candidates: Vec<ObjectId> = hand
                    .into_iter()
                    .filter(|id| self.matches_card(&t.ctx, *id, filter))
                    .collect();
                t.frames.push(Frame::Pick(exact_pick(
                    t.ctx.controller,
                    CardPurpose::Discard,
                    candidates,
                    1,
                    AfterPick::DiscardFrom(p),
                )));
            }
            DiscardSpec::Random(q) => {
                let n = self.amount(&t.ctx, q);
                let mut hand = self.player(p).hand.clone();
                let mut chosen = Vec::new();
                for _ in 0..n {
                    if hand.is_empty() {
                        break;
                    }
                    let i = self.rng.index(hand.len());
                    chosen.push(hand.remove(i));
                }
                self.discard_all(&mut t.ctx, p, &chosen);
            }
        }
    }

    fn discard_all(&mut self, ctx: &mut EffectCtx, p: PlayerId, ids: &[ObjectId]) {
        self.begin_moving();
        self.discard_all_moves(ctx, p, ids);
        self.end_moving();
    }

    fn discard_all_moves(&mut self, ctx: &mut EffectCtx, p: PlayerId, ids: &[ObjectId]) {
        let mut n = 0;
        let mut discarded: SmallVec<[ObjectId; 2]> = SmallVec::new();
        for &id in ids {
            // CR 702.35a: a card with madness is discarded into exile, and its
            // owner may cast it as the trigger resolves.
            let madness = self
                .obj(id)
                .is_some_and(|o| self.def(o.def).madness_cost().is_some());
            let to = if madness {
                ZoneId::Exile
            } else {
                ZoneId::Graveyard(p)
            };
            // CR 702.29c: discarded to pay its own cycling cost.
            let cycled = ctx.paying
                && id == ctx.source
                && self.obj(id).is_some_and(|o| {
                    o.def == ctx.ability.def
                        && crate::card::is_cycling_ability(self.def(o.def), ctx.ability.ability)
                });
            if let Some(new) = self.fx_move(ctx, id, to, true) {
                n += 1;
                discarded.push(new);
                self.log(Event::Discarded {
                    player: p,
                    object: new,
                });
                if cycled {
                    self.log(Event::Cycled {
                        player: p,
                        object: new,
                    });
                }
                if madness && let Some(def) = self.obj(new).map(|o| o.def) {
                    self.log(Event::Triggered {
                        source: new,
                        def,
                        ability: MADNESS_CAST,
                        controller: p,
                    });
                    self.pending_triggers.push(crate::triggers::PendingTrigger {
                        source: new,
                        source_def: def,
                        ability: MADNESS_CAST,
                        controller: p,
                        info: crate::triggers::TriggerInfo {
                            became: None,
                            object: None,
                            player: None,
                            lki: None,
                            mana: None,
                            stack_ability: None,
                            amount: None,
                        },
                        // A pseudo ability: its context travels with it.
                        delayed: Some(Box::new(crate::triggers::DelayedTrigger {
                            trigger: kiln_cards::ir::Trigger::AnyOf(Vec::new()),
                            path: SmallVec::new(),
                            ctx: EffectCtx::new(
                                AbilityRef {
                                    def,
                                    ability: MADNESS_CAST,
                                },
                                new,
                                p,
                            ),
                            object: None,
                        })),
                    });
                }
            }
        }
        match ctx.discarded.iter_mut().find(|(q, _)| *q == p) {
            Some((_, c)) => *c = c.saturating_add(n),
            None => ctx.discarded.push((p, n)),
        }
        // "cards discarded this way" across every player's discard (Kefka).
        match ctx
            .remembered
            .iter_mut()
            .find(|(k, _)| k == "discarded_all")
        {
            Some((_, all)) => all.extend(discarded.iter().copied()),
            None => ctx
                .remembered
                .push(("discarded_all".to_owned(), discarded.clone())),
        }
        // "the discarded card" later in the effect (Malcolm).
        ctx.remembered.retain(|(k, _)| k != "discarded");
        ctx.remembered.push(("discarded".to_owned(), discarded));
    }

    // ---- escapes (escapes.rs) ----------------------------------------------

    /// Doomsday: "Search your library and graveyard for five cards and exile
    /// the rest. Put the chosen cards on top of your library in any order."
    pub(crate) fn doomsday(&mut self, t: &mut EffectTask) {
        let who = t.ctx.controller;
        let pl = self.player(who);
        let pool: Vec<ObjectId> = pl.library.iter().chain(&pl.graveyard).copied().collect();
        t.frames.push(Frame::Pick(exact_pick(
            who,
            CardPurpose::Search,
            pool.clone(),
            5,
            AfterPick::Doomsday { pool },
        )));
    }

    /// Sylvan Library (after the two extra draws): choose two cards in hand
    /// drawn this turn; for each, pay 4 life or put it on top of the library.
    pub(crate) fn sylvan_library(&mut self, t: &mut EffectTask) {
        let who = t.ctx.controller;
        let drawn: Vec<ObjectId> = self
            .drawn_this_turn
            .iter()
            .filter(|(p, id)| {
                *p == who && self.obj(*id).is_some_and(|o| o.zone == ZoneId::Hand(who))
            })
            .map(|(_, id)| *id)
            .collect();
        t.frames.push(Frame::Pick(exact_pick(
            who,
            CardPurpose::Take,
            drawn,
            2,
            AfterPick::Sylvan,
        )));
    }

    /// Tainted Pact: exile the top card; you may put it into your hand
    /// unless its name matches another card exiled this way; repeat until a
    /// card is taken or two exiled cards share a name.
    pub(crate) fn tainted_pact(&mut self, t: &mut EffectTask) {
        t.frames.push(Frame::TaintedPact {
            names: Vec::new(),
            last: None,
        });
    }

    fn tainted_pact_step(
        &mut self,
        t: &mut EffectTask,
        mut names: Vec<DefId>,
        last: Option<ObjectId>,
    ) -> Flow {
        debug_assert!(
            last.is_none(),
            "an asked Tainted Pact frame is answered, not run"
        );
        let who = t.ctx.controller;
        let Some(&top) = self.player(who).library.last() else {
            return Flow::Continue;
        };
        let Some(new) = self.fx_move(&mut t.ctx, top, ZoneId::Exile, true) else {
            return Flow::Continue;
        };
        let Some(name) = self.obj(new).map(|o| o.def) else {
            return Flow::Continue;
        };
        // Two cards with the same name: the process stops.
        if names
            .iter()
            .any(|d| self.def(*d).name == self.def(name).name)
        {
            return Flow::Continue;
        }
        names.push(name);
        t.frames.push(Frame::TaintedPact {
            names,
            last: Some(new),
        });
        Flow::Decide(
            who,
            DecisionKind::Optional {
                source: new,
                kind: OptionalKind::May,
            },
            "608.2d",
        )
    }

    pub(crate) fn shuffle_library(&mut self, p: PlayerId) {
        let mut lib = std::mem::take(&mut self.player_mut(p).library);
        self.rng.shuffle(&mut lib);
        self.player_mut(p).library = lib;
        self.forget_library(p);
        self.log(Event::Shuffled { player: p });
    }

    /// A continuous effect's duration: `default`, or "for as long as [the
    /// source] remains tapped" inside [`Effect::WhileSourceTapped`].
    pub(crate) fn dur(
        &self,
        ctx: &EffectCtx,
        default: crate::layers::Duration,
    ) -> crate::layers::Duration {
        match ctx.vars.iter().find(|(k, _)| k == "while_tapped") {
            // "For as long as you control ~" (CR 611.2b).
            Some((_, 3)) => crate::layers::Duration::WhileControlled {
                source: ctx.source,
                controller: ctx.controller,
            },
            Some((_, v)) => crate::layers::Duration::WhileTapped {
                source: ctx.source,
                controller: (*v == 2).then_some(ctx.controller),
            },
            None => default,
        }
    }

    /// The cards a "cast" effect could cast: its set, or for a card chosen
    /// from a hand, the hand's matching cards.
    fn cast_candidates(&self, ctx: &EffectCtx, what: &ObjectSet) -> Vec<ObjectId> {
        match what {
            ObjectSet::ChosenFrom {
                zone: ZoneName::Hand,
                filter,
                ..
            } => self
                .player(ctx.controller)
                .hand
                .iter()
                .copied()
                .filter(|id| self.matches_card(ctx, *id, filter))
                .collect(),
            other => self.set_now(ctx, other),
        }
    }

    /// A shuffled library's order is unknown again (CR 701.24a): nobody
    /// knows where its cards are.
    pub(crate) fn forget_library(&mut self, p: PlayerId) {
        if self.known_in_library.is_empty() {
            return;
        }
        let objects = &self.objects;
        self.known_in_library.retain(|(id, _)| {
            objects
                .get(*id)
                .is_some_and(|o| o.zone != ZoneId::Library(p))
        });
    }

    /// Whether `viewer` knows library card `id` and its place (M13 13.2).
    pub(crate) fn knows_in_library(&self, viewer: PlayerId, id: ObjectId) -> bool {
        self.known_in_library
            .iter()
            .any(|(x, who)| *x == id && who.is_none_or(|p| p == viewer))
    }

    pub(crate) fn untap(&mut self, id: ObjectId) {
        if self.stunned(id) {
            return;
        }
        if let Some(o) = self.objects.get_mut(id)
            && o.tapped
        {
            o.tapped = false;
            self.bump_state_statics();
            self.log(Event::Untapped { object: id });
        }
    }

    /// CR 122.1d: "If a permanent with a stun counter on it would become
    /// untapped, instead remove a stun counter from it." True if it did.
    pub(crate) fn stunned(&mut self, id: ObjectId) -> bool {
        if self.obj(id).is_some_and(|o| o.tapped)
            && self.counters_on(id, kiln_cards::ir::CounterKind::Stun) > 0
        {
            self.remove_counters(id, kiln_cards::ir::CounterKind::Stun, 1);
            return true;
        }
        false
    }

    /// Draws `n` cards for `p`, handing a draw to the task stack when a
    /// replacement effect would change it (M4 plan R2).
    fn draws(&mut self, t: &mut EffectTask, p: PlayerId, n: u32) -> Flow {
        for i in 0..n {
            if !self.draw_replacements(p, &t.ctx.applied).is_empty()
                || self.draw_question(p).is_some()
            {
                let left = n - i - 1;
                if left > 0 {
                    t.frames.push(Frame::Draws { who: p, left });
                }
                return Flow::Yield(Box::new(Task::Draw(crate::replacement::DrawTask {
                    player: p,
                    applied: t.ctx.applied.clone(),
                })));
            }
            self.draw(p);
        }
        Flow::Continue
    }

    /// CR 707.12: a copy of a card, in the same zone, owned and controlled by
    /// `controller`; it ceases to exist outside the stack and battlefield
    /// (CR 704.5e).
    fn copy_card(&mut self, id: ObjectId, controller: PlayerId) -> Option<ObjectId> {
        let o = *self.obj(id)?;
        let timestamp = self.next_timestamp();
        let copy = self.objects.alloc(crate::state::GameObject {
            def: o.def,
            owner: controller,
            controller,
            zone: o.zone,
            tapped: false,
            damage: 0,
            deathtouch_damage: false,
            control_since: self.turn.number,
            timestamp,
        });
        if o.zone != ZoneId::Stack {
            self.zone_vec_mut(o.zone).push(copy);
        }
        self.copies.push(copy);
        self.log(Event::CopyCreated {
            object: copy,
            of: id,
        });
        Some(copy)
    }

    /// The copiable values of `id` plus a copy effect's exceptions (CR 707.9);
    /// granted abilities come from the granting definition.
    /// Whether copiable values `cv` include the card type named `word`.
    /// Whether a definition has vanishing (CR 702.63).
    fn has_vanishing(&self, d: DefId) -> bool {
        self.def(d).abilities.iter().any(|a| {
            matches!(
                a,
                kiln_cards::ir::Ability::Keyword(kiln_cards::ir::Keyword::Vanishing(_))
            )
        })
    }

    fn copy_has_type(&self, cv: &crate::layers::CopyValues, word: &str) -> bool {
        kiln_types::CardType::ALL
            .iter()
            .find(|t| t.word().eq_ignore_ascii_case(word))
            .is_some_and(|t| cv.types.contains(t) || self.def(cv.def).is(*t))
    }

    /// [`Game::copy_values_with`] for a card no longer anywhere: its
    /// definition's values.
    fn printed_copy_values(
        &self,
        def: DefId,
        except: &kiln_cards::ir::CopyExcept,
        granter: DefId,
    ) -> Option<crate::layers::CopyValues> {
        let cv = crate::layers::CopyValues {
            def,
            types: SmallVec::new(),
            subtypes: SmallVec::new(),
            abilities: SmallVec::new(),
            not_legendary: false,
            only_types: false,
            extra: crate::layers::CopyExtra::default(),
        };
        self.apply_copy_except(cv, except, granter)
    }

    /// The least damage from `source` that leaves none in excess for
    /// permanent `id` (CR 120.4a, 120.10): lethal damage for a creature (1
    /// from a deathtouch source, CR 702.2c), its loyalty for a planeswalker,
    /// its defense for a battle; the least of these when it has several
    /// types, since the excess is the greatest. `None` if it's none of them.
    fn excess_threshold(&self, source: ObjectId, id: ObjectId) -> Option<u32> {
        use kiln_cards::ir::CounterKind;
        let c = self.chars(id)?;
        let mut least: Option<u32> = None;
        let mut take = |n: u32| least = Some(least.map_or(n, |l| l.min(n)));
        if c.is(kiln_types::CardType::Creature) {
            let marked = self.obj(id).map_or(0, |o| o.damage);
            let room =
                u32::try_from(i64::from(self.toughness(id)) - i64::from(marked)).unwrap_or(0);
            let deathtouch = self.keywords(source).has(crate::card::Keywords::DEATHTOUCH);
            take(if deathtouch { room.min(1) } else { room });
        }
        if c.is(kiln_types::CardType::Planeswalker) {
            take(self.counters_on(id, CounterKind::Loyalty));
        }
        if c.is(kiln_types::CardType::Battle) {
            take(self.counters_on(id, CounterKind::Defense));
        }
        least
    }

    fn copy_values_with(
        &self,
        id: ObjectId,
        except: &kiln_cards::ir::CopyExcept,
        granter: DefId,
    ) -> Option<crate::layers::CopyValues> {
        let cv = self.copiable_values(id)?;
        self.apply_copy_except(cv, except, granter)
    }

    /// A copy's values with "except …" applied (CR 707.9a).
    fn apply_copy_except(
        &self,
        mut cv: crate::layers::CopyValues,
        except: &kiln_cards::ir::CopyExcept,
        granter: DefId,
    ) -> Option<crate::layers::CopyValues> {
        for w in &except.types {
            if let Some(t) = kiln_types::CardType::ALL
                .iter()
                .find(|t| t.word().eq_ignore_ascii_case(w))
                && !cv.types.contains(t)
            {
                cv.types.push(*t);
            }
        }
        for w in &except.subtypes {
            let st = kiln_types::Subtype(w.clone());
            if !cv.subtypes.contains(&st) {
                cv.subtypes.push(st);
            }
        }
        let def = self.def(granter);
        let skip = except.unless_vanishing && self.has_vanishing(cv.def);
        for a in except.abilities.iter().filter(|_| !skip) {
            if let Some(ability) = def.granted_index(a) {
                cv.abilities.push(AbilityRef {
                    def: granter,
                    ability,
                });
            }
        }
        cv.not_legendary |= except.not_legendary;
        if let Some([p, t]) = except.base_pt {
            cv.extra.base_pt = Some((p, t));
        }
        if let Some(letters) = &except.add_colors {
            let mut add = kiln_types::Colors::COLORLESS;
            for c in letters.chars().filter_map(Color::from_letter) {
                add.insert(c);
            }
            cv.extra.add_colors = Some(add);
        }
        if let Some(letters) = &except.colors {
            let mut set = kiln_types::Colors::COLORLESS;
            for c in letters.chars().filter_map(Color::from_letter) {
                set.insert(c);
            }
            cv.extra.set_colors = Some(set);
        }
        cv.extra.no_mana_cost |= except.no_mana_cost;
        cv.extra.set_creature_types |= except.set_creature_types;
        if except.keep_name {
            cv.extra.name = Some(granter);
        }
        if except.only_types {
            cv.only_types = true;
            cv.types = except
                .types
                .iter()
                .filter_map(|w| {
                    kiln_types::CardType::ALL
                        .iter()
                        .find(|t| t.word().eq_ignore_ascii_case(w))
                        .copied()
                })
                .collect();
        }
        Some(cv)
    }

    /// CR 111.10, 707.2: a token that's a copy, under `controller`'s control.
    /// Myriad's token copy of the source, tapped and attacking `p` or a
    /// planeswalker `p` controls (CR 702.116a, 508.4), remembered as "myriad".
    fn myriad_token(&mut self, t: &mut EffectTask, p: PlayerId) {
        let (src, granter) = (t.ctx.source, t.ctx.ability.def);
        let except = kiln_cards::ir::CopyExcept::default();
        let cv = if self.obj(src).is_some() {
            self.copy_values_with(src, &except, granter)
        } else {
            self.printed_copy_values(granter, &except, granter)
        };
        let Some(token) = cv.and_then(|cv| self.create_token_copy(cv, t.ctx.controller)) else {
            return;
        };
        if let Some(o) = self.objects.get_mut(token) {
            o.tapped = true;
        }
        match t.ctx.remembered.iter_mut().find(|(k, _)| k == "myriad") {
            Some((_, v)) => v.push(token),
            None => t
                .ctx
                .remembered
                .push(("myriad".into(), std::iter::once(token).collect())),
        }
        t.frames.push(Frame::EnterAttacking {
            creature: token,
            only: Some(p),
        });
    }

    fn create_token_copy(
        &mut self,
        cv: crate::layers::CopyValues,
        controller: PlayerId,
    ) -> Option<ObjectId> {
        let def = self.pool.copy_token()?;
        self.bump_layers();
        let timestamp = self.next_timestamp();
        let id = self.objects.alloc(crate::state::GameObject {
            def,
            owner: controller,
            controller,
            zone: ZoneId::Battlefield,
            tapped: false,
            damage: 0,
            deathtouch_damage: false,
            control_since: self.turn.number,
            timestamp,
        });
        self.battlefield.push(id);
        // The copy effect exists as the token is created, so its "enters"
        // abilities trigger (CR 603.6a).
        self.add_copy_effect(id, cv);
        self.log(Event::TokenCreated {
            player: controller,
            object: id,
            def,
        });
        Some(id)
    }

    /// CR 707.10: a copy of a spell, put on the stack above it (not cast),
    /// controlled by `controller`, with the same modes, targets and X.
    fn copy_spell(&mut self, spell: ObjectId, controller: PlayerId) -> Option<ObjectId> {
        let o = *self.obj(spell)?;
        if o.zone != ZoneId::Stack {
            return None;
        }
        let item = self
            .stack
            .iter()
            .rev()
            .find(|s| s.is_spell() && s.object == spell)?
            .clone();
        let timestamp = self.next_timestamp();
        let copy = self.objects.alloc(crate::state::GameObject {
            def: o.def,
            owner: controller,
            controller,
            zone: ZoneId::Stack,
            tapped: false,
            damage: 0,
            deathtouch_damage: false,
            control_since: self.turn.number,
            timestamp,
        });
        self.copies.push(copy);
        // CR 707.10: a copy copies the division of its damage.
        if let Some(d) = self
            .divisions
            .iter()
            .find(|(s, _)| *s == spell)
            .map(|(_, v)| v.clone())
        {
            self.divisions.push((copy, d));
        }
        self.stack.push(crate::state::StackItem {
            object: copy,
            controller,
            trigger: None,
            delayed: None,
            ..item
        });
        self.bump_layers();
        self.log(Event::CopyCreated {
            object: copy,
            of: spell,
        });
        Some(copy)
    }

    /// CR 707.10: copies the highest instance of `source`'s activated ability
    /// `ability` on the stack, for `controller` (Rings of Brighthearth). The
    /// one that triggered is the highest: nothing else can be activated
    /// before its trigger goes on the stack.
    fn copy_ability(
        &mut self,
        source: ObjectId,
        ability: u8,
        controller: PlayerId,
    ) -> Option<Target> {
        let same = |s: &crate::state::StackItem| s.object == source && s.ability == Some(ability);
        let item = self
            .stack
            .iter()
            .rev()
            .find(|s| same(s) && s.trigger.is_none() && s.delayed.is_none())?
            .clone();
        self.stack
            .push(crate::state::StackItem { controller, ..item });
        self.log(Event::AbilityCopied {
            source,
            ability,
            controller,
        });
        let nth = self
            .stack
            .iter()
            .filter(|s| same(s))
            .count()
            .saturating_sub(1);
        Some(Target::StackAbility {
            source,
            ability,
            nth: u8::try_from(nth).unwrap_or(u8::MAX),
        })
    }

    /// CR 707.10: copy the activated or triggered ability on the stack that
    /// `target` names, under `controller`; the copy goes on top.
    fn copy_stack_ability(&mut self, target: Target, controller: PlayerId) -> Option<Target> {
        let Target::StackAbility {
            source, ability, ..
        } = target
        else {
            return None;
        };
        let pos = self.stack_position(target)?;
        let item = self.stack.get(pos)?.clone();
        self.stack
            .push(crate::state::StackItem { controller, ..item });
        self.log(Event::AbilityCopied {
            source,
            ability,
            controller,
        });
        let nth = self
            .stack
            .iter()
            .filter(|s| s.object == source && s.ability == Some(ability))
            .count()
            .saturating_sub(1);
        Some(Target::StackAbility {
            source,
            ability,
            nth: u8::try_from(nth).unwrap_or(u8::MAX),
        })
    }

    /// CR 707.10c: for each target of a copied spell, keep it or choose a
    /// new legal one.
    /// The target positions of stack item `item` that `to` could legally
    /// replace (CR 115.7d), judged from the item's controller's view.
    fn retarget_slots(&self, item: Target, to: ObjectId) -> Vec<u8> {
        let Some(pos) = self.stack_position(item) else {
            return Vec::new();
        };
        let it = &self.stack[pos];
        let def = self.def(it.source_def);
        let new = Target::Object(to);
        (0..it.targets.len())
            .filter(|&i| {
                it.targets[i] != new
                    && it.object != to
                    && self.item_slot_kind(it, i).is_some_and(|k| {
                        self.legal_targets(&k, it.controller, Some(it.object), Some(def))
                            .contains(&new)
                    })
            })
            .filter_map(|i| u8::try_from(i).ok())
            .collect()
    }

    /// The target requirement of target position `index` of a stack item.
    fn item_slot_kind(
        &self,
        item: &crate::state::StackItem,
        index: usize,
    ) -> Option<kiln_cards::ir::TargetKind> {
        let def = self.def(item.source_def);
        let slot = usize::from(*item.slots.get(index)?);
        match item.ability.map(|i| def.abilities.get(usize::from(i))) {
            None => def.spell().and_then(|s| s.targets.get(slot)),
            Some(Some(Ability::Activated(x))) => x.targets.get(slot),
            Some(Some(Ability::Triggered(tr))) => tr.targets.get(slot),
            Some(_) => None,
        }
        .map(|s| s.what.clone())
    }

    fn set_item_target(&mut self, item: Target, index: u8, new: Target) {
        if let Some(pos) = self.stack_position(item)
            && let Some(t) = self.stack[pos].targets.get_mut(usize::from(index))
        {
            *t = new;
        }
    }

    fn change_targets_step(
        &mut self,
        t: &mut EffectTask,
        target: Target,
        index: u8,
        chooser: PlayerId,
        must: bool,
    ) -> Flow {
        let Some(item) = self
            .stack_position(target)
            .map(|pos| self.stack[pos].clone())
        else {
            return Flow::Continue;
        };
        let Some(&current) = item.targets.get(usize::from(index)) else {
            return Flow::Continue;
        };
        let def = self.def(item.source_def);
        let slot = usize::from(item.slots[usize::from(index)]);
        // Its target requirements, from its controller's point of view.
        let spec = match item.ability.map(|i| def.abilities.get(usize::from(i))) {
            None => def.spell().and_then(|s| s.targets.get(slot)),
            Some(Some(Ability::Activated(x))) => x.targets.get(slot),
            Some(Some(Ability::Triggered(tr))) => tr.targets.get(slot),
            Some(_) => None,
        }
        .map(|s| s.what.clone());
        let options: Vec<Target> = spec
            .map(|what| {
                self.legal_targets(&what, item.controller, Some(item.object), Some(def))
                    .into_iter()
                    .filter(|x| *x != current && *x != target)
                    .collect()
            })
            .unwrap_or_default();
        let frame = |index| {
            if must {
                Frame::ChangeTargetsMust {
                    item: target,
                    index,
                    chooser,
                }
            } else {
                Frame::ChangeTargets {
                    item: target,
                    index,
                    chooser,
                }
            }
        };
        t.frames.push(frame(index + 1));
        // CR 115.7a: with no other legal target, it stays unchanged.
        if options.is_empty() {
            return Flow::Continue;
        }
        t.frames.push(frame(index));
        Flow::Decide(
            chooser,
            DecisionKind::ChangeTarget {
                spell: item.object,
                index,
                current,
                options,
                must,
            },
            if must { "115.7a" } else { "115.7d" },
        )
    }

    /// The mana requirement of a mana cost part.
    pub(crate) fn part_req(&self, ctx: &EffectCtx, part: &CostPart) -> CostReq {
        match part {
            CostPart::Mana(s) => mana_req(s),
            CostPart::ManaRepeated { mana, times } => {
                let one = mana_req(mana);
                let n = self.amount(ctx, times);
                CostReq {
                    colored: one.colored.map(|c| c * n),
                    colorless: one.colorless * n,
                    generic: one.generic * n,
                }
            }
            _ => CostReq::default(),
        }
    }

    /// Adds mana from an effect; a mana ability that taps its source reports
    /// the permanent as "tapped for mana" (Kinnan, CR 605.1b).
    fn mana_added(&mut self, ctx: &EffectCtx, who: PlayerId, bag: &ManaBag) {
        self.add_mana_bag(who, bag, ctx.source);
        // Birgi: this mana stays in the pool as steps end this turn.
        let mut keep = false;
        if let Some(e) = root(&self.pool, ctx.ability) {
            e.walk(&mut |x| {
                keep |= matches!(
                    x,
                    Effect::AddMana {
                        keep_until_end_of_turn: true,
                        ..
                    }
                );
            });
        }
        if keep {
            let i = match self.kept_mana.iter().position(|(q, _)| *q == who) {
                Some(i) => i,
                None => {
                    self.kept_mana.push((who, [0; 6]));
                    self.kept_mana.len() - 1
                }
            };
            for (k, n) in self.kept_mana[i].1.iter_mut().zip(bag.iter()) {
                *k = k.saturating_add(u32::from(*n));
            }
        }
        // "if you haven't added mana with this ability this turn": now it has.
        if bag.iter().any(|n| *n > 0)
            && matches!(
                self.def(ctx.ability.def).abilities.get(usize::from(ctx.ability.ability)),
                Some(Ability::Triggered(t)) if t.condition == Some(Condition::UnusedThisTurn)
            )
        {
            self.activated_this_turn
                .push((ctx.source, ctx.ability.ability));
        }
        // CR 106.6: "Spend this mana only to ..." marks the units it made.
        let mut restricted = None;
        if let Some(e) = root(&self.pool, ctx.ability) {
            e.walk(&mut |x| {
                if let Effect::AddMana {
                    spend_only_on: Some(_),
                    uncounterable,
                    ..
                } = x
                {
                    restricted = Some(*uncounterable);
                }
                // A rider without a restriction is tracked the same way.
                if matches!(x, Effect::HasteIfSpentOnCreature { .. }) && restricted.is_none() {
                    restricted = Some(false);
                }
            });
        }
        if let Some(uncounterable) = restricted {
            for t in ManaType::ALL {
                let n = u32::from(bag[t.index()]);
                if n == 0 {
                    continue;
                }
                let key = (who, t, ctx.ability, uncounterable, Some(ctx.source));
                match self.restricted.iter_mut().find(|r| r.key() == key) {
                    Some(r) => r.amount = r.amount.saturating_add(n),
                    None => self.restricted.push(crate::state::RestrictedMana {
                        player: who,
                        mana: t,
                        ability: ctx.ability,
                        uncounterable,
                        source: Some(ctx.source),
                        amount: n,
                    }),
                }
            }
        }
        if ctx.tapped_for_mana && self.pool.has_triggers() {
            self.log(Event::TappedForMana {
                player: who,
                source: ctx.source,
                produced: *bag,
            });
        }
    }

    /// CR 701.47a: N +1/+1 counters on the Army; if it isn't the subtype, it
    /// becomes that subtype in addition (layer 4, for as long as it exists).
    fn amass_onto(&mut self, army: ObjectId, n: u32, subtype: &str) {
        self.add_counters(army, kiln_cards::ir::CounterKind::PlusOne, n);
        let has = self
            .chars(army)
            .is_some_and(|c| c.type_line().has_subtype(subtype));
        if !has {
            self.add_effect(
                SmallVec::from_elem(army, 1),
                crate::layers::LayerEffect::AddSubtype(subtype.to_owned()),
                crate::layers::Duration::Permanent,
            );
        }
    }

    /// CR 701.47a: amass.
    /// What happens to tokens just created: remembered, tapped, or put onto
    /// the battlefield attacking.
    /// Create `n` tokens of `def` for `p`, letting `p` order the token
    /// replacement effects when it matters (CR 616.1).
    #[allow(clippy::too_many_arguments)]
    fn make_tokens(
        &mut self,
        t: &mut EffectTask,
        def: DefId,
        p: PlayerId,
        n: u32,
        remember: Option<String>,
        tapped: bool,
        attacking: bool,
    ) {
        let left = if n > 0 && self.pool.has_rule_statics() {
            self.token_replacements(def, p)
        } else {
            Vec::new()
        };
        if left.iter().any(|r| r.4) && left.iter().any(|r| !r.4) {
            t.frames.push(Frame::TokenOrder {
                def,
                player: p,
                n,
                extra: Vec::new(),
                left,
                remember,
                tapped,
                attacking,
            });
            return;
        }
        let made = self.create_tokens(def, p, n);
        self.after_tokens(t, &made, remember.as_ref(), tapped, attacking);
    }

    fn after_tokens(
        &mut self,
        t: &mut EffectTask,
        made: &[ObjectId],
        remember: Option<&String>,
        tapped: bool,
        attacking: bool,
    ) {
        if let Some(name) = remember {
            t.ctx.remembered.retain(|(k, _)| k != name);
            t.ctx
                .remembered
                .push((name.clone(), made.iter().copied().collect()));
        }
        if tapped && !attacking {
            for &id in made {
                if let Some(o) = self.objects.get_mut(id) {
                    o.tapped = true;
                }
            }
        }
        if attacking {
            // "Tapped and attacking": it enters tapped (not "becomes
            // tapped"), then its controller chooses what it attacks.
            for &id in made.iter().rev() {
                if let Some(o) = self.objects.get_mut(id) {
                    o.tapped = true;
                }
                t.frames.push(Frame::EnterAttacking {
                    creature: id,
                    only: None,
                });
            }
        }
        // "Other tapped creatures you control have …" (Saryth) now applies
        // to them.
        if tapped || attacking {
            self.bump_state_statics();
        }
    }

    fn amass(&mut self, t: &mut EffectTask, subtype: &str, amount: &Quantity) -> Flow {
        let who = t.ctx.controller;
        let n = self.amount(&t.ctx, amount);
        let army = ObjectFilter {
            types: vec!["creature".into()],
            subtypes: vec!["Army".into()],
            ..ObjectFilter::default()
        };
        let mut armies = self.own_permanents(&t.ctx, who, &army);
        if armies.is_empty() {
            if let Some(def) = self.pool.token(&crate::card::amass_token(subtype)) {
                self.create_tokens(def, who, 1);
            }
            armies = self.own_permanents(&t.ctx, who, &army);
        }
        match armies.as_slice() {
            [] => {}
            [one] => self.amass_onto(*one, n, subtype),
            _ => t.frames.push(Frame::Pick(exact_pick(
                who,
                CardPurpose::PutCounters,
                armies,
                1,
                AfterPick::Amass {
                    n,
                    subtype: subtype.to_owned(),
                },
            ))),
        }
        Flow::Continue
    }

    pub(crate) fn add_mana_bag(&mut self, p: PlayerId, bag: &ManaBag, source: ObjectId) {
        // Shadow the Hedgehog: remember which mana came from an artifact.
        if self.pool.tracks_artifact_mana()
            && self
                .chars(source)
                .is_some_and(|c| c.is(kiln_types::CardType::Artifact))
        {
            let i = match self.artifact_mana.iter().position(|x| x.0 == p) {
                Some(i) => i,
                None => {
                    self.artifact_mana.push((p, [0; 6]));
                    self.artifact_mana.len() - 1
                }
            };
            for t in ManaType::ALL {
                self.artifact_mana[i].1[t.index()] += u32::from(bag[t.index()]);
            }
        }
        for t in ManaType::ALL {
            for _ in 0..bag[t.index()] {
                self.player_mut(p).pool.add(t, 1);
                self.log(Event::ManaAdded {
                    player: p,
                    mana: t,
                    source,
                });
            }
        }
    }

    /// Reveal from the top until a match (Demonic Consultation's shape).
    fn reveal_until(
        &mut self,
        t: &mut EffectTask,
        p: PlayerId,
        filter: &ObjectFilter,
        found_to: Destination,
        rest_to: Destination,
    ) {
        let mut revealed = Vec::new();
        let mut found = None;
        for id in self.player(p).library.iter().rev().copied() {
            revealed.push(id);
            if self.matches_card(&t.ctx, id, filter) {
                found = Some(id);
                break;
            }
        }
        self.log(Event::Revealed {
            player: p,
            objects: revealed.clone(),
        });
        let mut rest: Vec<ObjectId> = revealed
            .into_iter()
            .filter(|id| Some(*id) != found)
            .collect();
        if let Some(f) = found {
            self.place_or_defer(t, f, found_to, p);
        }
        if rest_to == Destination::BottomOfLibrary {
            // The rest go to the bottom in a random order.
            self.rng.shuffle(&mut rest);
        }
        for id in rest {
            self.place_or_defer(t, id, rest_to, p);
        }
    }

    fn win_by_effect(&mut self, p: PlayerId) {
        // CR 104.2b: an effect states that a player wins; the game ends,
        // unless something says that player can't win.
        if !self.can_win(p) {
            return;
        }
        self.log(Event::WonByEffect { player: p });
        self.player_mut(p).status = crate::state::PlayerStatus::Won;
        let turn = self.turn.number;
        self.end_game(crate::engine::GameResult::Win { player: p, turn });
    }

    // ---- picks ---------------------------------------------------------------

    fn pick_step(&mut self, t: &mut EffectTask, mut p: Pick) -> Flow {
        p.candidates.retain(|id| self.obj(*id).is_some());
        // "total mana value N or less": only cards that still fit.
        if let AfterPick::PlaceWithinBudget { budget, .. } = p.then {
            let used: u32 = p.picked.iter().map(|id| self.mana_value_of(*id)).sum();
            let left = budget.saturating_sub(used);
            p.candidates.retain(|id| self.mana_value_of(*id) <= left);
        }
        // Crew: stopping is allowed once the total power is enough.
        if let AfterPick::TapPower { need } = p.then {
            let total: i64 = p.picked.iter().map(|id| self.crew_power(*id)).sum();
            p.max = u32::try_from(p.candidates.len()).unwrap_or(u32::MAX);
            p.min = u32::from(total < need);
        }
        let left = u32::try_from(p.candidates.len()).unwrap_or(u32::MAX);
        p.max = p.max.min(left);
        p.min = p.min.min(p.max);
        if p.max == 0 {
            self.finish_pick(t, p);
            return Flow::Continue;
        }
        let ordered = matches!(
            p.then,
            AfterPick::Place(_) | AfterPick::PlaceCounted(..) | AfterPick::ScryBottom
        )
            // Taking every candidate could break "different names".
            || matches!(
                p.then,
                AfterPick::Search {
                    different_names: true,
                    ..
                }
            );
        // No choice exists when every remaining candidate must be taken and
        // their order doesn't matter, or only one card is left to place.
        if p.min == left && (!ordered || left == 1) {
            let all = std::mem::take(&mut p.candidates);
            for id in all {
                match &p.then {
                    AfterPick::Place(to) => {
                        let to = *to;
                        // CR 702.49c: what a returned attacker attacked.
                        if p.purpose == CardPurpose::ReturnToHand
                            && let Some(a) = self.combat.as_ref().and_then(|c| c.attacker(id))
                        {
                            let entry = (t.ctx.source, a.defending, a.planeswalker);
                            self.returned_attackers.retain(|x| x.0 != t.ctx.source);
                            self.returned_attackers.push(entry);
                        }
                        if p.purpose == CardPurpose::ReturnToHand {
                            remember_more(&mut t.ctx, "returned", id);
                        }
                        if matches!(
                            to,
                            Destination::Battlefield
                                | Destination::BattlefieldTapped
                                | Destination::BattlefieldAttacking
                        ) {
                            remember_more(&mut t.ctx, "put_onto_battlefield", id);
                        }
                        self.place_or_defer(t, id, to, p.who);
                    }
                    _ => p.picked.push(id),
                }
            }
            p.max = 0;
            p.min = 0;
            self.finish_pick(t, p);
            return Flow::Continue;
        }
        let mut cards: Vec<Option<ObjectId>> = Vec::with_capacity(p.candidates.len() + 1);
        if p.min == 0 {
            cards.push(None);
        }
        cards.extend(p.candidates.iter().copied().map(Some));
        let who = p.who;
        let purpose = p.purpose;
        let cr = match purpose {
            CardPurpose::Search => "701.23a",
            CardPurpose::Discard => "701.9a",
            CardPurpose::Sacrifice => "701.21a",
            CardPurpose::Tap => "701.26a",
            CardPurpose::PutOnBottom if matches!(p.then, AfterPick::ScryBottom) => "701.22a",
            _ => "608.2d",
        };
        let source = t.ctx.source;
        t.frames.push(Frame::Pick(p));
        Flow::Decide(
            who,
            DecisionKind::ChooseCard {
                source,
                purpose,
                cards,
            },
            cr,
        )
    }

    fn finish_pick(&mut self, t: &mut EffectTask, p: Pick) {
        // The picked cards move as one event (CR 603.2c).
        self.begin_moving();
        self.finish_pick_moves(t, p);
        self.end_moving();
    }

    fn finish_pick_moves(&mut self, t: &mut EffectTask, p: Pick) {
        let Pick {
            who,
            candidates,
            picked,
            then,
            ..
        } = p;
        match then {
            AfterPick::Place(_) | AfterPick::PlaceCounted(..) => {}
            AfterPick::Split {
                to,
                rest_to,
                owner,
                all,
            } => {
                for id in all {
                    let dest = if picked.contains(&id) { to } else { rest_to };
                    self.place_or_defer(t, id, dest, owner);
                }
            }
            AfterPick::ScryBottom | AfterPick::SurveilGraveyard => {
                // The rest go on top in any order (CR 701.22a, 701.25a).
                let n = u32::try_from(candidates.len()).unwrap_or(0);
                t.frames.push(Frame::Pick(Pick {
                    who,
                    purpose: CardPurpose::PutOnTop,
                    candidates,
                    picked: Vec::new(),
                    max: n,
                    min: n,
                    then: AfterPick::Place(Destination::TopOfLibrary),
                }));
            }
            AfterPick::Discard => self.discard_all(&mut t.ctx, who, &picked),
            AfterPick::DiscardFrom(owner) => self.discard_all(&mut t.ctx, owner, &picked),
            AfterPick::Reveal => {
                if !picked.is_empty() {
                    self.log(Event::Revealed {
                        player: who,
                        objects: picked.to_vec(),
                    });
                }
            }
            AfterPick::Remember(name) => {
                t.ctx.remembered.retain(|(k, _)| *k != name);
                t.ctx
                    .remembered
                    .push((name, picked.iter().copied().collect()));
            }
            AfterPick::RememberMore(name) => {
                match t.ctx.remembered.iter_mut().find(|(k, _)| *k == name) {
                    Some((_, ids)) => ids.extend(picked.iter().copied()),
                    None => t
                        .ctx
                        .remembered
                        .push((name, picked.iter().copied().collect())),
                }
            }
            AfterPick::RingBearer(p) => self.choose_ring_bearer(p, picked.first().copied()),
            AfterPick::Doomsday { pool } => {
                let rest: Vec<ObjectId> =
                    pool.into_iter().filter(|id| !picked.contains(id)).collect();
                // The rest are exiled now; then the picks are put on top in
                // the order chosen (the pushed frame runs next).
                let n = u32::try_from(picked.len()).unwrap_or(0);
                t.frames.push(Frame::Pick(Pick {
                    who,
                    purpose: CardPurpose::PutOnTop,
                    candidates: picked,
                    picked: Vec::new(),
                    max: n,
                    min: n,
                    then: AfterPick::Place(Destination::TopOfLibrary),
                }));
                self.exile_all(&mut t.ctx, &rest, None, false);
            }
            AfterPick::Sylvan => {
                for card in picked.into_iter().rev() {
                    t.frames.push(Frame::SylvanCard { card });
                }
            }
            AfterPick::Sacrifice | AfterPick::SacrificeDistinct => {
                self.sacrifice_all(&mut t.ctx, &picked);
            }
            AfterPick::PlaceWithinBudget { to, .. } => {
                let who = t.ctx.controller;
                for id in picked {
                    self.place_or_defer(t, id, to, who);
                }
            }
            AfterPick::DamageOrPlayer { player, amount } => {
                let target = picked
                    .first()
                    .map_or(Target::Player(player), |id| Target::Object(*id));
                let source = t.ctx.source;
                self.deal_damage(source, target, amount, false);
            }
            AfterPick::ExileSetX => {
                if let Some(&card) = picked.first() {
                    let mv = self.mana_value_of(card);
                    self.exile_all(&mut t.ctx, &picked, None, false);
                    let spell = t.ctx.source;
                    if let Some(item) = self
                        .stack
                        .iter_mut()
                        .find(|s| s.is_spell() && s.object == spell)
                    {
                        item.x = mv;
                    }
                }
            }
            AfterPick::Tap => {
                // "the tapped creature's power" when the ability resolves
                // (station, CR 702.184a).
                if t.ctx.paying
                    && self.stack.last().is_some_and(|i| {
                        !i.is_spell() && i.trigger.is_none() && i.object == t.ctx.source
                    })
                {
                    self.note_craft_paid("tapped", &t.ctx, &picked);
                }
                for id in picked {
                    self.tap(id);
                }
            }
            AfterPick::TapPower { .. } => {
                for id in picked {
                    self.tap(id);
                }
            }
            AfterPick::Untap => {
                for id in picked {
                    self.untap(id);
                }
            }
            AfterPick::PutCountersOfKind(counter, n) => {
                for &id in &picked {
                    self.add_counters(id, counter, n);
                }
            }
            AfterPick::Blight(n) => {
                for &id in &picked {
                    self.add_counters(id, kiln_cards::ir::CounterKind::MinusOne, n);
                }
                t.ctx.remembered.retain(|(k, _)| k != "blighted");
                t.ctx
                    .remembered
                    .push(("blighted".into(), picked.iter().copied().collect()));
            }
            AfterPick::Amass { n, subtype } => {
                for id in picked {
                    self.amass_onto(id, n, &subtype);
                }
            }
            // CR 701.34a: one more counter of each kind already there.
            AfterPick::Proliferate => {
                for id in picked {
                    for (k, _) in self.counters_of(id) {
                        self.add_counters(id, k, 1);
                    }
                }
            }
            AfterPick::PutCounters(n) => {
                for id in picked {
                    self.add_counters(id, kiln_cards::ir::CounterKind::PlusOne, n);
                }
            }
            AfterPick::EnterAsCopy { node: at } => {
                let pool = Arc::clone(&self.pool);
                let (except, until_eot, tapped) = match node(&pool, t.ctx.ability, &at) {
                    Some(Effect::EnterAsCopy {
                        except,
                        until_end_of_turn,
                        tapped,
                        ..
                    }) => (except.clone(), *until_end_of_turn, *tapped),
                    _ => (kiln_cards::ir::CopyExcept::default(), false, false),
                };
                let tapped = tapped && !picked.is_empty();
                let granter = t.ctx.ability.def;
                let cv = picked
                    .first()
                    .and_then(|id| self.copy_values_with(*id, &except, granter));
                // Spark Double: counters by the copy's card type (CR 707.9, 614.1c).
                let extra: Vec<(kiln_cards::ir::CounterKind, u32)> = cv
                    .as_ref()
                    .filter(|cv| !(except.unless_vanishing && self.has_vanishing(cv.def)))
                    .map(|cv| {
                        except
                            .counters
                            .iter()
                            .filter(|c| self.copy_has_type(cv, &c.if_type))
                            .map(|c| (c.counter, c.amount))
                            .collect()
                    })
                    .unwrap_or_default();
                let this = t.ctx.source;
                let controller = t.ctx.controller;
                self.move_object_with(this, ZoneId::Battlefield, true, |g, new| {
                    if let Some(o) = g.objects.get_mut(new) {
                        o.controller = controller;
                        // CR 614.1c: "enter tapped as a copy".
                        if tapped {
                            o.tapped = true;
                        }
                    }
                    match cv {
                        // Cursed Mirror: a copy until end of turn (CR 514.2).
                        Some(cv) if until_eot => g.add_effect(
                            SmallVec::from_elem(new, 1),
                            crate::layers::LayerEffect::Copy(Box::new(cv)),
                            crate::layers::Duration::EndOfTurn,
                        ),
                        Some(cv) => g.add_copy_effect(new, cv),
                        None => {}
                    }
                    for (k, n) in extra {
                        g.add_counters(new, k, n);
                    }
                });
            }
            AfterPick::Exile {
                remember,
                face_down,
            } => self.exile_all(&mut t.ctx, &picked, remember, face_down),
            AfterPick::Craft => {
                let mut exiled = Vec::new();
                for id in picked {
                    if let Some(new) = self.fx_move(&mut t.ctx, id, ZoneId::Exile, true) {
                        exiled.push(new);
                    }
                }
                self.note_craft_paid("crafted", &t.ctx, &exiled);
            }
            AfterPick::Search {
                searcher,
                agent,
                to,
                rest_to,
                reveal,
                remember,
                split,
                hold,
                ..
            } => {
                let who = searcher;
                // The found cards are followed into the public zone they go
                // to (CR 400.7j; see `follow_remembered`).
                if let Some(name) = remember {
                    t.ctx.remembered.retain(|(k, _)| *k != name);
                    t.ctx
                        .remembered
                        .push((name, picked.iter().copied().collect()));
                }
                self.log(Event::Searched {
                    player: who,
                    found: u32::try_from(picked.len()).unwrap_or(0),
                });
                // Opposition Agent: the searcher exiles each card found; the
                // Agent's controller may play them (linked, CR 607.2a).
                if let Some(agent) = agent {
                    let mut exiled: SmallVec<[ObjectId; 2]> = SmallVec::new();
                    for id in picked {
                        if let Some(new) = self.fx_move(&mut t.ctx, id, ZoneId::Exile, true) {
                            exiled.push(new);
                        }
                    }
                    match self
                        .linked
                        .iter_mut()
                        .find(|(s, k, _)| *s == agent && k == "found")
                    {
                        Some((_, _, v)) => v.extend(exiled),
                        None => self.linked.push((agent, "found".into(), exiled)),
                    }
                    return;
                }
                if reveal && !picked.is_empty() {
                    self.log(Event::Revealed {
                        player: who,
                        objects: picked.clone(),
                    });
                }
                // Intuition: the chooser splits the revealed cards.
                if let Some((chooser, n, chosen_to)) = split {
                    t.frames.push(Frame::Pick(exact_pick(
                        chooser,
                        purpose_for(chosen_to),
                        picked.clone(),
                        n,
                        AfterPick::Split {
                            to: chosen_to,
                            rest_to: to,
                            owner: who,
                            all: picked,
                        },
                    )));
                    return;
                }
                if hold {
                    // Later parts of the effect move them.
                } else if to == Destination::TopOfLibrary {
                    // CR 701.24b: search, shuffle, then put the found cards on top.
                    for &id in &picked {
                        self.player_mut(who).library.retain(|x| *x != id);
                    }
                    self.shuffle_library(who);
                    for &id in &picked {
                        self.player_mut(who).library.push(id);
                    }
                } else {
                    for (i, id) in picked.into_iter().enumerate() {
                        let dest = if i == 0 { to } else { rest_to.unwrap_or(to) };
                        self.place_or_defer(t, id, dest, who);
                    }
                }
            }
            AfterPick::TakeChain {
                to,
                next,
                rest,
                order,
            } => {
                let rest: Vec<ObjectId> =
                    rest.into_iter().filter(|id| !picked.contains(id)).collect();
                for id in picked {
                    self.place_or_defer(t, id, to, who);
                }
                self.take_next(t, who, next, rest, order);
            }
            AfterPick::Take {
                to,
                rest,
                order,
                remember,
            } => {
                let rest: Vec<ObjectId> =
                    rest.into_iter().filter(|id| !picked.contains(id)).collect();
                // CR 400.7j: the taken cards are found where they go.
                if let Some(name) = remember {
                    t.ctx.remembered.retain(|(k, _)| *k != name);
                    t.ctx
                        .remembered
                        .push((name, picked.iter().copied().collect()));
                }
                if to == Destination::TopOfLibrary {
                    // The rest are dealt with first (possibly through ordering
                    // decisions), so the taken cards end up on top.
                    t.frames.push(Frame::Place {
                        ids: picked,
                        to,
                        who,
                    });
                    self.order_rest(t, who, rest, order);
                } else {
                    for id in picked {
                        self.place_or_defer(t, id, to, who);
                    }
                    self.order_rest(t, who, rest, order);
                }
            }
        }
    }

    /// The next take of a [`Effect::LookAtTopEach`] (CR 608.2c, in printed
    /// order), or the rest put away once none is left.
    fn take_next(
        &mut self,
        t: &mut EffectTask,
        p: PlayerId,
        mut takes: Vec<kiln_cards::ir::TakeSpec>,
        looked: Vec<ObjectId>,
        order: RestOrder,
    ) {
        if takes.is_empty() {
            self.order_rest(t, p, looked, order);
            return;
        }
        let take = takes.remove(0);
        let candidates: Vec<ObjectId> = looked
            .iter()
            .copied()
            .filter(|id| self.matches_card(&t.ctx, *id, &take.filter))
            .collect();
        let max = take
            .up_to
            .min(u32::try_from(candidates.len()).unwrap_or(u32::MAX));
        t.frames.push(Frame::Pick(Pick {
            who: p,
            purpose: CardPurpose::Take,
            candidates,
            picked: Vec::new(),
            max,
            min: if take.exactly { max } else { 0 },
            then: AfterPick::TakeChain {
                to: take.to,
                next: takes,
                rest: looked,
                order,
            },
        }));
    }

    /// Puts looked-at cards back per `order`.
    fn order_rest(
        &mut self,
        t: &mut EffectTask,
        who: PlayerId,
        rest: Vec<ObjectId>,
        order: RestOrder,
    ) {
        let n = u32::try_from(rest.len()).unwrap_or(0);
        match order {
            RestOrder::TopAnyOrder | RestOrder::BottomAnyOrder => {
                let (purpose, to) = if order == RestOrder::TopAnyOrder {
                    (CardPurpose::PutOnTop, Destination::TopOfLibrary)
                } else {
                    (CardPurpose::PutOnBottom, Destination::BottomOfLibrary)
                };
                t.frames.push(Frame::Pick(Pick {
                    who,
                    purpose,
                    candidates: rest,
                    picked: Vec::new(),
                    max: n,
                    min: n,
                    then: AfterPick::Place(to),
                }));
            }
            RestOrder::BottomRandom => {
                let mut rest = rest;
                self.rng.shuffle(&mut rest);
                for id in rest {
                    self.place(&mut t.ctx, id, Destination::BottomOfLibrary, who);
                }
            }
            // One move to the graveyard; its order isn't modelled (Q64).
            RestOrder::Graveyard => {
                for id in rest {
                    self.place(&mut t.ctx, id, Destination::Graveyard, who);
                }
            }
            RestOrder::Exile => {
                for id in rest {
                    self.place(&mut t.ctx, id, Destination::Exile, who);
                }
            }
            RestOrder::Shuffle => self.shuffle_library(who),
        }
    }

    // ---- costs paid during resolution ------------------------------------

    /// Whether `who` could take an "if they do" action now.
    /// Whether the effect after `path` in its sequence shuffles a library
    /// ("shuffle [cards] into your library"), so the order they're put
    /// there in doesn't matter.
    fn shuffled_next(&self, ctx: &EffectCtx, path: &Path) -> bool {
        let Some((&i, parent)) = path.split_last() else {
            return false;
        };
        matches!(node(&self.pool, ctx.ability, parent), Some(Effect::Seq(v))
            if matches!(v.get(usize::from(i) + 1), Some(Effect::Shuffle(_))))
    }

    fn can_do(&self, ctx: &EffectCtx, who: PlayerId, action: &Effect) -> bool {
        match action {
            Effect::Pay { cost, .. } => self.can_pay(ctx, who, cost),
            // CR 702.35a: only if the madness cast is legal and payable.
            Effect::CastForMadness => {
                self.obj(ctx.source)
                    .is_some_and(|o| o.zone == ZoneId::Exile)
                    && self.can_cast_resolving(who, ctx.source, crate::decision::CastCost::Madness)
            }
            Effect::Discard { what, .. } => match what {
                DiscardSpec::Chosen { count, filter } => {
                    let n = self.amount(ctx, count) as usize;
                    self.player(who)
                        .hand
                        .iter()
                        .filter(|id| self.matches_card(ctx, **id, filter))
                        .count()
                        >= n
                }
                // "may discard their hand" can be done with an empty hand
                // (then "draw five" still follows; Will of the Jeskai).
                DiscardSpec::Hand | DiscardSpec::YouChoose { .. } => true,
                DiscardSpec::Random(_) => !self.player(who).hand.is_empty(),
            },
            Effect::Sacrifice { what, .. } => match what {
                ObjectSet::ChosenFrom { filter, count, .. } => {
                    self.own_sacrificeable(ctx, who, filter).len()
                        >= self.amount(ctx, count) as usize
                }
                other => self
                    .set_now(ctx, other)
                    .iter()
                    .any(|id| !self.cant_sacrifice.contains(id)),
            },
            // Counters can be put only on a permanent still on the
            // battlefield (CR 122.1; endure, CR 701.63a).
            Effect::PutCounters {
                what: ObjectSet::One(r),
                ..
            } => self
                .object_refs(ctx, r)
                .iter()
                .any(|id| self.battlefield.contains(id)),
            Effect::Reveal(ObjectSet::ChosenFrom {
                zone: ZoneName::Hand,
                filter,
                count,
                ..
            }) => {
                self.player(who)
                    .hand
                    .iter()
                    .filter(|id| self.matches_card(ctx, **id, filter))
                    .count()
                    >= self.amount(ctx, count) as usize
            }
            _ => true,
        }
    }

    /// Whether `who` can pay every part of a cost (mana is checked against
    /// pool and untapped sources; mana is paid first, CR 601.2g–h).
    /// Untapped permanents `who` controls matching `f` that can be tapped for a
    /// cost; not the source if the cost also taps it.
    /// Other untapped creatures `who` controls (crew, CR 702.122a); not a
    /// {T} cost, so summoning sickness doesn't matter (CR 302.6).
    /// The power a creature tapped for crew counts with: "as though its
    /// power were N greater" (CR 702.122a) is added to its power, and the
    /// total counts as no less than 0.
    fn crew_power(&self, id: ObjectId) -> i64 {
        let bonus: i64 = if self.pool.has_rule_statics() {
            self.active_rule_statics()
                .iter()
                .filter_map(|(s, _, e)| match e {
                    kiln_cards::ir::StaticEffect::Rule(
                        kiln_cards::ir::RuleMod::CrewPowerBonus { n, .. },
                    ) if *s == id => Some(i64::from(*n)),
                    _ => None,
                })
                .sum()
        } else {
            0
        };
        (i64::from(self.power(id)) + bonus).max(0)
    }

    fn crew_candidates(&self, ctx: &EffectCtx, who: PlayerId) -> Vec<ObjectId> {
        let f = ObjectFilter {
            types: vec!["creature".into()],
            ..ObjectFilter::default()
        };
        self.untapped_for_cost(ctx, who, &f, Some(ctx.source))
    }

    fn untapped_for_cost(
        &self,
        ctx: &EffectCtx,
        who: PlayerId,
        f: &ObjectFilter,
        except: Option<ObjectId>,
    ) -> Vec<ObjectId> {
        self.own_permanents(ctx, who, f)
            .into_iter()
            .filter(|id| Some(*id) != except && self.obj(*id).is_some_and(|o| !o.tapped))
            .collect()
    }

    pub(crate) fn can_pay(&self, ctx: &EffectCtx, who: PlayerId, cost: &[CostPart]) -> bool {
        let except = taps_source(cost).then_some(ctx.source);
        cost.iter().all(|part| match part {
            // Hybrid and Phyrexian symbols: some way to pay them works.
            CostPart::Mana(s) if !open_symbols(s).is_empty() => {
                symbol_combos(s).iter().any(|(m, life)| {
                    payable(
                        &mana_req(m),
                        &self.usable_pool(who, None),
                        &self.mana_sources(who, except),
                    ) && (*life == 0
                        || self.can_pay(ctx, who, &[CostPart::PayLife(Quantity::Fixed(*life))]))
                })
            }
            CostPart::Mana(_) | CostPart::ManaRepeated { .. } => payable(
                &self.part_req(ctx, part),
                &self.usable_pool(who, None),
                &self.mana_sources(who, except),
            ),
            // CR 119.4: life can be paid only if the life total is at least the amount.
            // CR 119.4b: paying 0 life is always possible; otherwise not if
            // the life total can't change.
            CostPart::PayLife(q) => {
                let n = self.quantity(ctx, q);
                n <= 0
                    || (self.player(who).life >= n
                        && !self
                            .has_player_rule(who, kiln_cards::ir::PlayerRuleKind::LifeCantChange))
            }
            CostPart::Tap => self.obj(ctx.source).is_some_and(|o| !o.tapped),
            CostPart::Untap => self.obj(ctx.source).is_some_and(|o| o.tapped),
            CostPart::TapAttached => matches!(
                self.attached_to(ctx.source),
                Some(Target::Object(h)) if self.obj(h).is_some_and(|o| !o.tapped)
            ),
            // CR 701.43a: a permanent can always be exerted.
            CostPart::Exert => self
                .obj(ctx.source)
                .is_some_and(|o| o.zone == ZoneId::Battlefield),
            CostPart::Loyalty(n) => {
                *n >= 0
                    || i64::from(self.counters_on(ctx.source, kiln_cards::ir::CounterKind::Loyalty))
                        >= i64::from(n.unsigned_abs())
            }
            // CR 201.2a: enough different names among the candidates.
            CostPart::SacrificeDifferentNames { what, count } => {
                let names: std::collections::BTreeSet<&str> = self
                    .own_sacrificeable(ctx, who, what)
                    .into_iter()
                    .filter_map(|id| self.object_name(id))
                    .collect();
                names.len() >= *count as usize
            }
            CostPart::Sacrifice(set) => match set {
                ObjectSet::ChosenFrom { filter, count, .. } => {
                    self.own_sacrificeable(ctx, who, filter).len()
                        >= self.amount(ctx, count) as usize
                }
                other => self
                    .set_now(ctx, other)
                    .iter()
                    .any(|id| self.on_battlefield_now(*id) && !self.cant_sacrifice.contains(id)),
            },
            // A spell can't discard itself for its own cost: it's on the stack
            // by then (CR 601.2a); "discard this card" (channel) names it.
            CostPart::Discard(spec) => match spec {
                DiscardSpec::Chosen { count, filter } => {
                    self.player(who)
                        .hand
                        .iter()
                        .filter(|id| {
                            (filter.this || **id != ctx.source)
                                && self.matches_card(ctx, **id, filter)
                        })
                        .count()
                        >= self.amount(ctx, count) as usize
                }
                // Not a cost (it's another player's choice).
                DiscardSpec::YouChoose { .. } => false,
                DiscardSpec::Hand => true,
                DiscardSpec::Random(q) => {
                    self.player(who)
                        .hand
                        .iter()
                        .filter(|id| **id != ctx.source)
                        .count()
                        >= self.amount(ctx, q) as usize
                }
            },
            // "another card" unless the filter is "this card" (Spirit Guides).
            CostPart::ExileFromHand(f) | CostPart::ExileFromHandForX(f) => self
                .player(who)
                .hand
                .iter()
                .any(|id| (f.this || *id != ctx.source) && self.matches_card(ctx, *id, f)),
            CostPart::ExileCardsFromHand { what, count } => {
                self.player(who)
                    .hand
                    .iter()
                    .filter(|id| **id != ctx.source && self.matches_card(ctx, **id, what))
                    .count()
                    >= *count as usize
            }
            CostPart::ExileFromGraveyard {
                count,
                other,
                filter,
            } => {
                self.player(who)
                    .graveyard
                    .iter()
                    .filter(|id| !*other || **id != ctx.source)
                    .filter(|id| {
                        filter
                            .as_ref()
                            .is_none_or(|f| self.matches_card(ctx, **id, f))
                    })
                    .count()
                    >= *count as usize
            }
            CostPart::Exile { what, .. } => !self.own_permanents(ctx, who, what).is_empty(),
            // CR 702.167a: this permanent and enough materials.
            CostPart::Craft { materials, min, .. } => {
                self.on_battlefield(ctx.source)
                    && u32::try_from(self.craft_candidates(ctx, who, materials).len())
                        .unwrap_or(u32::MAX)
                        >= *min
            }
            CostPart::ExileSelf => self
                .obj(ctx.source)
                .is_some_and(|o| o.zone == ZoneId::Graveyard(who)),
            CostPart::ReturnToHand { what, count } => {
                self.own_permanents(ctx, who, what).len() >= *count as usize
            }
            CostPart::RemoveCounters { counter, amount } => {
                self.counters_on(ctx.source, *counter) >= *amount
            }
            // CR 107.3a, 118.3: X can't exceed the counters it has.
            CostPart::RemoveXCounters { counter, .. } => {
                self.counters_on(ctx.source, *counter) >= ctx.x
            }
            CostPart::RemoveCountersAmong { filter, amount } => {
                let mine = self.own_permanents(ctx, who, filter);
                self.counters
                    .iter()
                    .filter(|(o, _, _)| mine.contains(o))
                    .map(|x| u64::from(x.2))
                    .sum::<u64>()
                    >= u64::from(*amount)
            }
            // CR 701.68b.
            CostPart::Blight(_) => !self.own_permanents(ctx, who, &creature_filter()).is_empty(),
            // CR 606.4: X can't exceed the loyalty it has.
            CostPart::LoyaltyX => {
                i64::from(self.counters_on(ctx.source, kiln_cards::ir::CounterKind::Loyalty))
                    >= i64::from(ctx.x)
            }
            // CR 118.3: putting counters on itself can always be done.
            CostPart::PutCounters { .. } => true,
            CostPart::PayEnergy(q) => {
                i64::from(self.energy_of(who)) >= self.quantity(ctx, q).max(0)
            }
            CostPart::OthersGainLife(_) => true,
            CostPart::TapUntapped { what, count } => {
                self.untapped_for_cost(ctx, who, what, except).len() >= *count as usize
            }
            CostPart::TapPower(n) => {
                self.crew_candidates(ctx, who)
                    .iter()
                    .map(|id| self.crew_power(*id))
                    .sum::<i64>()
                    >= i64::from(*n)
            }
        })
    }

    fn pay_step(
        &mut self,
        t: &mut EffectTask,
        who: PlayerId,
        parts: Vec<CostPart>,
        next: u8,
    ) -> Flow {
        let Some(part) = parts.get(usize::from(next)).cloned() else {
            return Flow::Continue;
        };
        let except = taps_source(&parts).then_some(t.ctx.source);
        t.frames.push(Frame::Pay {
            who,
            parts,
            next: next + 1,
        });
        match part {
            // CR 107.4e-f: the payer chooses how to pay each hybrid or
            // Phyrexian symbol (as when casting, CR 601.2b), then pays the rest.
            CostPart::Mana(s) if !open_symbols(&s).is_empty() => {
                let Some(Frame::Pay { parts, .. }) = t.frames.pop() else {
                    return Flow::Continue;
                };
                let i = usize::from(next);
                let symbol = open_symbols(&s).remove(0);
                let options: Vec<SymbolPay> = crate::cast::symbol_options(&symbol)
                    .into_iter()
                    .filter(|o| {
                        let mut p = parts.clone();
                        pay_first_symbol(&mut p, i, *o);
                        self.can_pay(&t.ctx, who, &p[i..])
                    })
                    .collect();
                match options.as_slice() {
                    [] => Flow::Continue,
                    [only] => {
                        let mut p = parts;
                        pay_first_symbol(&mut p, i, *only);
                        t.frames.push(Frame::Pay {
                            who,
                            parts: p,
                            next,
                        });
                        Flow::Continue
                    }
                    _ => {
                        t.frames.push(Frame::Pay {
                            who,
                            parts,
                            next: next + 1,
                        });
                        Flow::Decide(
                            who,
                            DecisionKind::ChooseSymbolPay {
                                spell: t.ctx.source,
                                symbol,
                                options,
                            },
                            "601.2b",
                        )
                    }
                }
            }
            CostPart::Mana(_) | CostPart::ManaRepeated { .. } => {
                let req = self.part_req(&t.ctx, &part);
                if req.is_paid() {
                    return Flow::Continue;
                }
                let plans = enumerate_plans(
                    &req,
                    &self.usable_pool(who, None),
                    &self.mana_sources(who, except),
                );
                let spell = t.ctx.source;
                Flow::Decide(who, DecisionKind::PayMana { spell, plans }, "601.2h")
            }
            CostPart::PayLife(q) => {
                let n = self.amount(&t.ctx, &q);
                self.lose_life(who, n);
                Flow::Continue
            }
            CostPart::Tap => {
                self.tap(t.ctx.source);
                Flow::Continue
            }
            CostPart::Untap => {
                self.untap(t.ctx.source);
                Flow::Continue
            }
            CostPart::TapAttached => {
                if let Some(Target::Object(h)) = self.attached_to(t.ctx.source) {
                    self.tap(h);
                }
                Flow::Continue
            }
            // CR 701.43a: it won't untap during its controller's next untap step.
            CostPart::Exert => {
                if !self.skip_untap.contains(&t.ctx.source) {
                    self.skip_untap.push(t.ctx.source);
                }
                Flow::Continue
            }
            CostPart::Loyalty(n) => {
                let k = n.unsigned_abs();
                if n >= 0 {
                    self.add_counters_raw(t.ctx.source, kiln_cards::ir::CounterKind::Loyalty, k);
                } else {
                    self.remove_counters(t.ctx.source, kiln_cards::ir::CounterKind::Loyalty, k);
                }
                Flow::Continue
            }
            CostPart::SacrificeDifferentNames { what, count } => {
                // Nameless objects can't satisfy "different names" (CR 201.2a).
                let candidates = self
                    .own_sacrificeable(&t.ctx, who, &what)
                    .into_iter()
                    .filter(|id| self.object_name(*id).is_some())
                    .collect();
                t.frames.push(Frame::Pick(exact_pick(
                    who,
                    CardPurpose::Sacrifice,
                    candidates,
                    count,
                    AfterPick::SacrificeDistinct,
                )));
                Flow::Continue
            }
            CostPart::Sacrifice(set) => {
                if let ObjectSet::ChosenFrom { filter, count, .. } = &set {
                    let count = self.amount(&t.ctx, count);
                    let candidates = self.own_sacrificeable(&t.ctx, who, filter);
                    t.frames.push(Frame::Pick(exact_pick(
                        who,
                        CardPurpose::Sacrifice,
                        candidates,
                        count,
                        AfterPick::Sacrifice,
                    )));
                } else {
                    let ids = self.set_now(&t.ctx, &set);
                    self.sacrifice_all(&mut t.ctx, &ids);
                }
                Flow::Continue
            }
            CostPart::Discard(spec) => {
                self.discard(t, who, &spec);
                Flow::Continue
            }
            CostPart::ReturnToHand { what, count } => {
                let candidates = self.own_permanents(&t.ctx, who, &what);
                t.frames.push(Frame::Pick(exact_pick(
                    who,
                    CardPurpose::ReturnToHand,
                    candidates,
                    count,
                    AfterPick::Place(Destination::Hand),
                )));
                Flow::Continue
            }
            CostPart::TapUntapped { what, count } => {
                let candidates = self.untapped_for_cost(&t.ctx, who, &what, except);
                t.frames.push(Frame::Pick(exact_pick(
                    who,
                    CardPurpose::Tap,
                    candidates,
                    count,
                    AfterPick::Tap,
                )));
                Flow::Continue
            }
            CostPart::ExileFromHandForX(f) => {
                let candidates: Vec<ObjectId> = self
                    .player(who)
                    .hand
                    .iter()
                    .copied()
                    .filter(|id| *id != t.ctx.source && self.matches_card(&t.ctx, *id, &f))
                    .collect();
                t.frames.push(Frame::Pick(exact_pick(
                    who,
                    CardPurpose::Exile,
                    candidates,
                    1,
                    AfterPick::ExileSetX,
                )));
                Flow::Continue
            }
            CostPart::TapPower(n) => {
                let candidates = self.crew_candidates(&t.ctx, who);
                let max = u32::try_from(candidates.len()).unwrap_or(u32::MAX);
                t.frames.push(Frame::Pick(Pick {
                    who,
                    purpose: CardPurpose::Tap,
                    candidates,
                    picked: Vec::new(),
                    max,
                    min: 1,
                    then: AfterPick::TapPower { need: i64::from(n) },
                }));
                Flow::Continue
            }
            CostPart::ExileFromHand(f) => {
                let candidates: Vec<ObjectId> = self
                    .player(who)
                    .hand
                    .iter()
                    .copied()
                    .filter(|id| {
                        (f.this || *id != t.ctx.source) && self.matches_card(&t.ctx, *id, &f)
                    })
                    .collect();
                t.frames.push(Frame::Pick(exact_pick(
                    who,
                    CardPurpose::Exile,
                    candidates,
                    1,
                    AfterPick::Exile {
                        remember: None,
                        face_down: false,
                    },
                )));
                Flow::Continue
            }
            CostPart::ExileCardsFromHand { what, count } => {
                let candidates: Vec<ObjectId> = self
                    .player(who)
                    .hand
                    .iter()
                    .copied()
                    .filter(|id| *id != t.ctx.source && self.matches_card(&t.ctx, *id, &what))
                    .collect();
                t.frames.push(Frame::Pick(exact_pick(
                    who,
                    CardPurpose::Exile,
                    candidates,
                    count,
                    AfterPick::Exile {
                        remember: None,
                        face_down: false,
                    },
                )));
                Flow::Continue
            }
            CostPart::ExileFromGraveyard {
                count,
                other,
                filter,
            } => {
                let source = t.ctx.source;
                let candidates: Vec<ObjectId> = self
                    .player(who)
                    .graveyard
                    .iter()
                    .copied()
                    .filter(|id| !other || *id != source)
                    .filter(|id| {
                        filter
                            .as_ref()
                            .is_none_or(|f| self.matches_card(&t.ctx, *id, f))
                    })
                    .collect();
                t.frames.push(Frame::Pick(exact_pick(
                    who,
                    CardPurpose::Exile,
                    candidates,
                    count,
                    AfterPick::Exile {
                        remember: None,
                        face_down: false,
                    },
                )));
                Flow::Continue
            }
            CostPart::RemoveCounters { counter, amount } => {
                self.remove_counters(t.ctx.source, counter, amount);
                Flow::Continue
            }
            CostPart::RemoveXCounters { counter, .. } => {
                let x = t.ctx.x;
                self.remove_counters(t.ctx.source, counter, x);
                Flow::Continue
            }
            CostPart::RemoveCountersAmong { filter, amount } => {
                t.frames.push(Frame::RemoveCountersAmong {
                    who,
                    filter: Box::new(filter),
                    left: amount,
                });
                Flow::Continue
            }
            CostPart::Blight(n) => {
                let candidates = self.own_permanents(&t.ctx, who, &creature_filter());
                t.frames.push(Frame::Pick(exact_pick(
                    who,
                    CardPurpose::PutCounters,
                    candidates,
                    1,
                    AfterPick::Blight(n),
                )));
                Flow::Continue
            }
            CostPart::LoyaltyX => {
                let x = t.ctx.x;
                self.remove_counters(t.ctx.source, kiln_cards::ir::CounterKind::Loyalty, x);
                Flow::Continue
            }
            CostPart::PutCounters { counter, amount } => {
                self.add_counters(t.ctx.source, counter, amount);
                Flow::Continue
            }
            CostPart::PayEnergy(q) => {
                let n = self.quantity(&t.ctx, &q).max(0);
                self.add_energy(who, -n);
                Flow::Continue
            }
            CostPart::OthersGainLife(q) => {
                let n = u32::try_from(self.quantity(&t.ctx, &q).max(0)).unwrap_or(0);
                for p in self.turn_order_from(who).to_vec() {
                    if p != who && self.in_game(p) {
                        self.gain_life(p, n);
                    }
                }
                Flow::Continue
            }
            CostPart::ExileSelf => {
                let candidates: Vec<ObjectId> = self
                    .obj(t.ctx.source)
                    .filter(|o| o.zone == ZoneId::Graveyard(who))
                    .map(|_| t.ctx.source)
                    .into_iter()
                    .collect();
                t.frames.push(Frame::Pick(exact_pick(
                    who,
                    CardPurpose::Exile,
                    candidates,
                    1,
                    AfterPick::Exile {
                        remember: None,
                        face_down: false,
                    },
                )));
                Flow::Continue
            }
            CostPart::Craft {
                materials,
                min,
                max,
            } => {
                // CR 702.167a: exile this permanent, then the materials; both
                // are recorded on the ability for its resolution.
                let candidates = self.craft_candidates(&t.ctx, who, &materials);
                let source = t.ctx.source;
                if let Some(new) = self.fx_move(&mut t.ctx, source, ZoneId::Exile, true) {
                    self.note_craft_paid("craft_self", &t.ctx, &[new]);
                }
                let n = u32::try_from(candidates.len()).unwrap_or(u32::MAX);
                t.frames.push(Frame::Pick(Pick {
                    who,
                    purpose: CardPurpose::Exile,
                    candidates,
                    picked: Vec::new(),
                    max: max.unwrap_or(n).min(n),
                    min: min.min(n),
                    then: AfterPick::Craft,
                }));
                Flow::Continue
            }
            CostPart::Exile { what, remember } => {
                let candidates = self.own_permanents(&t.ctx, who, &what);
                t.frames.push(Frame::Pick(exact_pick(
                    who,
                    CardPurpose::Exile,
                    candidates,
                    1,
                    AfterPick::Exile {
                        remember: Some(remember),
                        face_down: false,
                    },
                )));
                Flow::Continue
            }
        }
    }
}

fn node_or_unreachable<'p>(pool: &'p CardPool, a: AbilityRef, path: &[u8]) -> &'p Effect {
    node(pool, a, path).unwrap_or_else(|| unreachable!("frame path {path:?} is valid"))
}

fn set_var(ctx: &mut EffectCtx, store: String, v: i64) {
    ctx.vars.retain(|(k, _)| *k != store);
    ctx.vars.push((store, v));
}

/// A cost-payment frame, mana parts first (CR 601.2g: mana abilities are
/// activated before costs are paid; paying mana first keeps every other part payable).
/// Whether a cost includes {T} or {Q} of its source (CR 107.5–6), which keeps
/// the source out of the mana that pays the rest.
fn taps_source(cost: &[CostPart]) -> bool {
    cost.iter()
        .any(|c| matches!(c, CostPart::Tap | CostPart::Untap))
}

fn pay_frame(who: PlayerId, cost: &[CostPart]) -> Frame {
    let is_mana = |p: &&CostPart| matches!(p, CostPart::Mana(_) | CostPart::ManaRepeated { .. });
    let mut parts: Vec<CostPart> = cost.iter().filter(is_mana).cloned().collect();
    parts.extend(cost.iter().filter(|p| !is_mana(p)).cloned());
    Frame::Pay {
        who,
        parts,
        next: 0,
    }
}

/// A pick of exactly `count` cards (or all of them, if fewer).
/// "a creature you control" for blight (CR 701.68a).
fn creature_filter() -> ObjectFilter {
    ObjectFilter {
        types: vec!["creature".into()],
        ..ObjectFilter::default()
    }
}

fn exact_pick(
    who: PlayerId,
    purpose: CardPurpose,
    candidates: Vec<ObjectId>,
    count: u32,
    then: AfterPick,
) -> Pick {
    let n = count.min(u32::try_from(candidates.len()).unwrap_or(u32::MAX));
    Pick {
        who,
        purpose,
        candidates,
        picked: Vec::new(),
        max: n,
        min: n,
        then,
    }
}

fn purpose_for(to: Destination) -> CardPurpose {
    match to {
        Destination::Hand => CardPurpose::ReturnToHand,
        Destination::Battlefield
        | Destination::BattlefieldTapped
        | Destination::BattlefieldAttacking => CardPurpose::PutOntoBattlefield,
        Destination::TopOfLibrary | Destination::SecondFromTop => CardPurpose::PutOnTop,
        Destination::BottomOfLibrary => CardPurpose::PutOnBottom,
        Destination::Graveyard => CardPurpose::PutIntoGraveyard,
        Destination::Exile | Destination::ExileFaceDown => CardPurpose::Exile,
        Destination::CommandZone => CardPurpose::Choose,
    }
}

fn zone_matches(z: ZoneName, actual: ZoneId) -> bool {
    matches!(
        (z, actual),
        (ZoneName::Hand, ZoneId::Hand(_))
            | (ZoneName::Library, ZoneId::Library(_))
            | (ZoneName::Graveyard, ZoneId::Graveyard(_))
            | (ZoneName::Battlefield, ZoneId::Battlefield)
            | (ZoneName::Exile, ZoneId::Exile)
            | (ZoneName::Stack, ZoneId::Stack)
            | (ZoneName::Command, ZoneId::Command)
    )
}

/// Adds `id` to the objects remembered under `name` ("returned this way").
fn remember_more(ctx: &mut EffectCtx, name: &str, id: ObjectId) {
    match ctx.remembered.iter_mut().find(|(k, _)| k == name) {
        Some((_, ids)) => ids.push(id),
        None => ctx
            .remembered
            .push((name.into(), std::iter::once(id).collect())),
    }
}

impl Game {
    /// The number of creatures in `p`'s party (CR 700.8): up to one each of
    /// Cleric, Rogue, Warrior and Wizard, each creature filling one role,
    /// counted the way that gives the most (CR 700.8b).
    pub(crate) fn party_size(&self, p: PlayerId) -> u32 {
        const ROLES: [&str; 4] = ["Cleric", "Rogue", "Warrior", "Wizard"];
        // For each role, up to four candidates: with at most three other
        // roles taking one each, a fourth is always free.
        let candidates: Vec<Vec<ObjectId>> = ROLES
            .iter()
            .map(|r| {
                self.battlefield
                    .iter()
                    .copied()
                    .filter(|id| {
                        self.chars(*id).is_some_and(|c| {
                            c.controller() == p && c.is(kiln_types::CardType::Creature)
                        }) && self.has_subtype(*id, r)
                    })
                    .take(4)
                    .collect()
            })
            .collect();
        fn best(c: &[Vec<ObjectId>], used: &mut Vec<ObjectId>) -> u32 {
            let Some((first, rest)) = c.split_first() else {
                return 0;
            };
            let mut top = best(rest, used);
            for id in first {
                if !used.contains(id) {
                    used.push(*id);
                    top = top.max(1 + best(rest, used));
                    used.pop();
                }
            }
            top
        }
        best(&candidates, &mut Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mana_bag_outcomes() {
        assert_eq!(
            mana_bags(&ManaSpec::Fixed("{B}{B}{B}".into())),
            vec![[0, 0, 3, 0, 0, 0]]
        );
        assert_eq!(mana_bags(&ManaSpec::AnyColor(Quantity::Fixed(1))).len(), 5);
        // Two mana in any combination of colors: 15 multisets of 5 colors.
        assert_eq!(mana_bags(&ManaSpec::AnyColor(Quantity::Fixed(2))).len(), 15);
        assert_eq!(
            mana_bags(&ManaSpec::AnyOneColor(Quantity::Fixed(3))).len(),
            5
        );
        assert_eq!(
            mana_bags(&ManaSpec::OneOf(vec!["{G}".into(), "{U}".into()])).len(),
            2
        );
    }
}
