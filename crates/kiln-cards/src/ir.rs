//! Card IR v1 draft (M3 spike, step A1; `docs/05 Card Definitions/Card Definition Spike Plan.md`).
//!
//! One typed representation of what a card does. Every front-end (Oracle
//! parser, YAML definitions, Rust escapes) produces it, and the engine will
//! interpret it (Phase B). The YAML form of these types *is* the DSL candidate
//! measured by the spike.
//!
//! Design rules:
//! - **Compositional:** effects, filters, quantities and costs combine freely,
//!   because 89% of distinct Oracle lines are unique (Oracle Text Corpus Analysis).
//! - **Rules procedures stay in the engine.** The IR says *what* (target a
//!   creature, counter a spell), never *how* priority or casting work.
//! - **Finite named rule modifications** ([`RuleMod`]) for statics that change
//!   game rules rather than objects (Grand Abolisher, Opposition Agent).
//! - **Explicit escape hatch** ([`Effect::Escape`], [`Ability::Escape`]) with
//!   a function name, so unexpressed behaviour is visible, never silent.

use serde::{Deserialize, Serialize};

/// A card's behaviour: one entry per face.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardIr {
    pub faces: Vec<FaceIr>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FaceIr {
    #[serde(default)]
    pub abilities: Vec<Ability>,
}

/// An ability (CR 113) or the effect of an instant/sorcery (CR 113.3a).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Ability {
    /// A keyword ability (CR 702).
    Keyword(Keyword),
    /// The spell ability of an instant or sorcery (CR 113.3a).
    Spell(SpellAbility),
    /// CR 602. Mana abilities (CR 605.1a) are activated abilities whose effect adds mana.
    Activated(ActivatedAbility),
    /// CR 603.
    Triggered(TriggeredAbility),
    /// CR 604.
    Static(StaticAbility),
    /// CR 614, 615.
    Replacement(ReplacementAbility),
    /// Behaviour implemented by a named Rust function (the escape hatch).
    Escape(Escape),
    /// "If this card is in your opening hand, you may [effect]" (CR 103.6:
    /// Leyline of the Void, Gemstone Caverns).
    OpeningHand(OpeningHand),
    /// "As this enters, choose [a color / a number]" (CR 614.12): the choice
    /// is kept with the permanent under `store`.
    AsEnters { choose: ChoiceSpec, store: String },
}

/// An opening-hand action (CR 103.6).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpeningHand {
    /// "and you're not the starting player".
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_starting_player: bool,
    pub effect: Effect,
}

/// A named Rust implementation, with the Oracle text it covers.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Escape {
    pub function: String,
    pub text: String,
}

/// Keyword abilities (CR 702) the IR names directly.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Keyword {
    Deathtouch,
    Defender,
    DoubleStrike,
    FirstStrike,
    Flash,
    Flying,
    Haste,
    Hexproof,
    Indestructible,
    Lifelink,
    Menace,
    Reach,
    Shroud,
    Trample,
    Vigilance,
    /// CR 702.21
    Ward(Vec<CostPart>),
    /// CR 702.24
    CumulativeUpkeep(Vec<CostPart>),
    /// CR 702.40: "When you cast this spell, copy it for each other spell
    /// that was cast before it this turn".
    Storm,
    /// CR 702.61: while it's on the stack, players can't cast spells or
    /// activate abilities that aren't mana abilities.
    SplitSecond,
    /// CR 702.33: an optional additional cost.
    Kicker(Vec<CostPart>),
    /// CR 702.27a: an optional additional cost; if paid, the spell returns
    /// to its owner's hand as it resolves.
    Buyback(Vec<CostPart>),
    /// "Splice onto [subtype] [cost]" (CR 702.47a): as you cast a spell of
    /// that subtype, you may reveal this card from your hand and pay `cost`
    /// to add its effects to that spell.
    Splice {
        onto: String,
        cost: Vec<CostPart>,
    },
    /// "As an additional cost to cast this spell, you may sacrifice an
    /// artifact, enchantment, or token" (CR 702.166a).
    Bargain,
    /// "You may promise an opponent a gift as you cast this spell" (CR
    /// 702.174a); what the gift does is in the spell's effect, under
    /// `gift_promised`, for `gift_recipient`.
    Gift,
    /// CR 702.11d: "hexproof from [colors]".
    HexproofFrom(kiln_types::Colors),
    /// CR 702.109: an alternative cost; the permanent gains haste and
    /// returns to its owner's hand at the beginning of the next end step.
    Dash(Vec<CostPart>),
    /// More Than Meets the Eye [cost] (CR 702.162a): you may cast this card
    /// converted (back face up) by paying [cost] rather than its mana cost.
    MoreThanMeetsTheEye(Vec<CostPart>),
    /// Disturb [cost] (CR 702.146a): you may cast this card transformed
    /// (back face up) from your graveyard by paying [cost] rather than its
    /// mana cost.
    Disturb(Vec<CostPart>),
    /// Living metal (CR 702.161a): during your turn, this permanent is an
    /// artifact creature in addition to its other types.
    LivingMetal,
    /// Warp [cost] (CR 702.185a): an alternative cost from its owner's
    /// hand; the permanent is exiled at the beginning of the next end step,
    /// and its owner may cast it from exile after that turn.
    Warp(Vec<CostPart>),
    /// Blitz [cost] (CR 702.152a): an alternative cost; while its blitz cost
    /// was paid, the permanent has haste and "When this permanent is put
    /// into a graveyard from the battlefield, draw a card", and it's
    /// sacrificed at the beginning of the next end step.
    Blitz(Vec<CostPart>),
    /// CR 702.124h
    Partner,
    /// CR 702.124j
    PartnerWith(String),
    /// Phasing (CR 702.26a): it phases in or out in its controller's untap step.
    Phasing,
    /// "This creature enters prepared" (CR 722.3a).
    EntersPrepared,
    /// Morph [cost] (CR 702.37a): cast it face down as a 2/2 for {3}; turn it
    /// face up for [cost] any time you have priority (a special action).
    Morph(Vec<CostPart>),
    /// Megamorph [cost] (CR 702.37b): morph, and a +1/+1 counter as it's
    /// turned face up for its megamorph cost.
    Megamorph(Vec<CostPart>),
    /// Disguise [cost] (CR 702.168a): morph whose face-down 2/2 has ward {2}.
    Disguise(Vec<CostPart>),
    /// Jump-start (CR 702.133a): cast from your graveyard by discarding a
    /// card in addition to its other costs; exiled instead of going anywhere else.
    JumpStart,
    /// Surge [cost] (CR 702.117a): an alternative cost if you've cast
    /// another spell this turn.
    Surge(Vec<CostPart>),
    /// Scavenge [cost] (CR 702.97a): "[Cost], Exile this card from your
    /// graveyard: Put a number of +1/+1 counters equal to the power of the
    /// card you exiled on target creature. Activate only as a sorcery."
    Scavenge(Vec<CostPart>),
    /// A deck-construction rule with no effect during the game: "Choose a
    /// Background", "Doctor's companion", "Friends forever", "Partner—[text]"
    /// (CR 702.124a), "[this] can be your commander" (CR 903.3a). The deck
    /// validator reads them from the Oracle text; the text is kept here.
    Deckbuilding(String),
    /// CR 702.16
    Protection(ObjectFilter),
    /// "Enchant [object or player]" (CR 702.5): what an Aura can be attached to.
    Enchant(TargetKind),
    /// "Equip [cost]" (CR 702.6): attach to target creature you control, as a sorcery.
    Equip(Vec<CostPart>),
    /// "Equip [cost]. Activate only once each turn." (Leather Armor;
    /// CR 702.6a, 602.5b).
    EquipOncePerTurn(Vec<CostPart>),
    /// "Equip worthy [cost]": equip that targets only a worthy creature you
    /// control: legendary, not a Villain, red and/or white (CR 702.6c, 700.16).
    EquipWorthy(Vec<CostPart>),
    /// "Equip legendary creature [cost]" (Blackblade Reforged; CR 702.6c):
    /// equip that targets only a legendary creature you control.
    EquipLegendary(Vec<CostPart>),
    /// "Prowess" (CR 702.108a): whenever you cast a noncreature spell, this
    /// creature gets +1/+1 until end of turn.
    Prowess,
    /// "Cycling [cost]" (CR 702.29a): [cost], discard this card: draw a card.
    Cycling(Vec<CostPart>),
    /// "Soulbond" (CR 702.95a): two triggered abilities that may pair this
    /// creature with another unpaired creature its controller controls.
    Soulbond,
    /// "Cipher" (CR 702.99a): as it finishes resolving, the card may be
    /// exiled encoded on a creature its controller controls; whenever that
    /// creature deals combat damage to a player, its controller may cast a
    /// copy of it without paying its mana cost.
    Cipher,
    /// "Vanishing [N]" (CR 702.63a). Not run yet: copy exceptions spell its
    /// abilities out (Flesh Duplicate) and only check for the keyword.
    Vanishing(Option<u32>),
    /// "Reconfigure [cost]" (CR 702.151a): attach to another target creature
    /// you control, or unattach, as a sorcery; while attached it isn't a
    /// creature (CR 702.151b).
    Reconfigure(Vec<CostPart>),
    /// "Flashback [cost]" (CR 702.34a): cast from your graveyard for this
    /// cost rather than its mana cost; then it's exiled when it leaves the stack.
    Flashback(Vec<CostPart>),
    /// "Harmonize [cost]" (CR 702.180a): cast from your graveyard for this
    /// cost, tapping up to one untapped creature you control to reduce it by
    /// that creature's power in generic mana; then exiled as it leaves the stack.
    Harmonize(Vec<CostPart>),
    /// "Emerge [cost]" (CR 702.119a): cast it for this cost and by
    /// sacrificing a creature, the cost reduced by that creature's mana
    /// value.
    Emerge(Vec<CostPart>),
    /// "Spectacle [cost]" (CR 702.137a): cast it for this cost instead if an
    /// opponent lost life this turn.
    Spectacle(Vec<CostPart>),
    /// "[This] can't be blocked": not a keyword ability, but an evasion
    /// restriction tracked like one (CR 509.1b).
    CantBeBlocked,
    /// "Convoke" (CR 702.51a): creatures you tap help pay for this spell.
    Convoke,
    /// "Devoid" (CR 702.114a): this object is colorless, everywhere.
    Devoid,
    /// "Improvise" (CR 702.126a): each artifact you tap pays for {1}.
    Improvise,
    /// Cascade (CR 702.85a).
    Cascade,
    /// Typecycling (CR 702.29e): "[Cost], Discard this card: Search your
    /// library for a [type] card, reveal it, put it into your hand, then
    /// shuffle" (basic landcycling, forestcycling …).
    Typecycling {
        cost: Vec<CostPart>,
        filter: ObjectFilter,
    },
    /// Bushido N (CR 702.45a).
    Bushido(u32),
    /// Frenzy N (CR 702.68a): "whenever this creature attacks and isn't
    /// blocked, it gets +N/+0 until end of turn".
    Frenzy(u32),
    /// Graft N (CR 702.58a).
    Graft(u32),
    /// Dredge N (CR 702.52a), from the graveyard.
    Dredge(u32),
    /// Rampage N (CR 702.23a).
    Rampage(u32),
    /// Backup N (CR 702.165a).
    Backup(u32),
    /// For Mirrodin! (CR 702.163a).
    ForMirrodin,
    /// "Reinforce N—[cost]" (CR 702.77a): [cost], discard this card: put N
    /// +1/+1 counters on target creature, from the hand.
    Reinforce {
        n: u32,
        cost: Vec<CostPart>,
    },
    /// Myriad (CR 702.116a).
    Myriad,
    /// Fuse (CR 702.102a), on both halves of a split card.
    Fuse,
    /// Aftermath (CR 702.127a), on a split card's second half.
    Aftermath,
    /// Ingest (CR 702.115a).
    Ingest,
    /// Sunburst (CR 702.44a): enters with a counter for each color of mana
    /// spent to cast it.
    Sunburst,
    /// Unearth [cost] (CR 702.84a): from the graveyard, as a sorcery.
    Unearth(Vec<CostPart>),
    /// Afterlife N (CR 702.135a): dying makes N 1/1 white and black Spirits with flying.
    Afterlife(u32),
    /// Encore [cost] (CR 702.141a): from the graveyard, a hasty token copy
    /// attacking each opponent, sacrificed at the next end step.
    Encore(Vec<CostPart>),
    /// Embalm [cost] (CR 702.128a): from the graveyard, as a sorcery, exile
    /// it for a token copy that's white, a Zombie and has no mana cost.
    Embalm(Vec<CostPart>),
    /// Transfigure [cost] (CR 702.71a): as a sorcery, [cost] and sacrifice
    /// it to search for a creature card with the same mana value and put it
    /// onto the battlefield.
    Transfigure(Vec<CostPart>),
    /// Eternalize [cost] (CR 702.129a): as embalm, but the copy is black
    /// and 4/4.
    Eternalize(Vec<CostPart>),
    /// Mobilize N (CR 702.181a): attacking makes N tapped and attacking 1/1
    /// red Warriors, sacrificed at the next end step.
    Mobilize(u32),
    /// Fading N (CR 702.32a): enters with N fade counters; at your upkeep,
    /// remove one, or sacrifice it if you can't.
    Fading(u32),
    /// Afflict N (CR 702.130a): becoming blocked makes the defending player
    /// lose N life.
    Afflict(u32),
    /// Exploit (CR 702.110a): "When this creature enters, you may sacrifice
    /// a creature."
    Exploit,
    /// Melee (CR 702.121a): attacking, it gets +1/+1 for each opponent you
    /// attacked with a creature this combat.
    Melee,
    /// Enlist (CR 702.154a): as it attacks, you may tap a nonattacking
    /// creature you control that has haste or has been under your control
    /// since your turn began; when you do, it gets +X/+0 until end of turn,
    /// X the tapped creature's power.
    Enlist,
    /// Training (CR 702.149a): attacking with a creature of greater power
    /// puts a +1/+1 counter on it.
    Training,
    /// Renown N (CR 702.112a): combat damage to a player, if not renowned,
    /// puts N +1/+1 counters on it and it becomes renowned.
    Renown(u32),
    /// Daybound (CR 702.145b): a front face that transforms as it becomes
    /// night (and enters transformed at night).
    Daybound,
    /// Nightbound (CR 702.145e): a back face that transforms as it becomes day.
    Nightbound,
    /// Evolve (CR 702.100a): a bigger creature entering under your control
    /// puts a +1/+1 counter on this.
    Evolve,
    /// Mentor (CR 702.134a): attacking puts a +1/+1 counter on a smaller
    /// attacking creature.
    Mentor,
    /// Fabricate N (CR 702.123a): N +1/+1 counters, or N 1/1 Servos.
    Fabricate(u32),
    /// Living weapon (CR 702.92a): a 0/0 Germ to carry this Equipment.
    LivingWeapon,
    /// Job select (CR 702.182a): a 1/1 colorless Hero to carry this
    /// Equipment.
    JobSelect,
    /// Rebound (CR 702.88a): cast from the hand, it's exiled as it resolves
    /// and may be cast free at its controller's next upkeep.
    Rebound,
    /// "You may cast this card as though it had flash" (Necromancy): a
    /// permission of the card itself, not the flash keyword (CR 601.3b).
    MayCastAsThoughFlash,
    /// "You may cast this spell as though it had flash if you pay {2} more
    /// to cast it" (Rout): the extra cost applies only when no other
    /// permission lets it be cast then (CR 601.2f, 601.3b).
    FlashSurcharge(Vec<CostPart>),
    /// Transmute [cost] (CR 702.53a): "[Cost], Discard this card: Search
    /// your library for a card with the same mana value as the discarded
    /// card, reveal it, put it into your hand, then shuffle. Activate only
    /// as a sorcery."
    Transmute(Vec<CostPart>),
    /// "Escape—[cost]" (CR 702.138a): "You may cast this card from your
    /// graveyard by paying [cost] rather than paying its mana cost."
    Escape(Vec<CostPart>),
    /// Echo [cost] (CR 702.30a).
    Echo(Vec<CostPart>),
    /// Delve (CR 702.66a): exiling a card from your graveyard pays {1}.
    Delve,
    /// Soulshift N (CR 702.46a): dying, it may return a Spirit card with
    /// mana value N or less from your graveyard to your hand.
    Soulshift(u32),
    /// Suspend N—[cost] (CR 702.62a).
    Suspend {
        time: u32,
        cost: Vec<CostPart>,
    },
    /// Madness [cost] (CR 702.35a).
    Madness(Vec<CostPart>),
    /// Modular N (CR 702.43a).
    Modular(u32),
    /// Retrace (CR 702.81a): cast from your graveyard, discarding a land card
    /// as an additional cost.
    Retrace,
    /// Foretell [cost] (CR 702.143a).
    Foretell(Vec<CostPart>),
    /// Plot [cost] (CR 702.170a): a special action at sorcery timing exiles
    /// it from the hand; cast without paying its mana cost on a later turn.
    Plot(Vec<CostPart>),
    /// Ninjutsu [cost] (CR 702.49a).
    Ninjutsu(Vec<CostPart>),
    /// Outlast [cost] (CR 702.107a): "[cost], {T}: put a +1/+1 counter on
    /// this creature. Activate only as a sorcery."
    Outlast(Vec<CostPart>),
    /// Offspring [cost] (CR 702.175a): an optional additional cost; paid, the
    /// permanent makes a 1/1 token copy of itself as it enters.
    Offspring(Vec<CostPart>),
    /// Squad [cost] (CR 702.157a): an additional cost paid any number of
    /// times; the permanent makes a token copy of itself for each payment.
    Squad(Vec<CostPart>),
    /// Multikicker [cost] (CR 702.33c): a kicker cost paid any number of times.
    Multikicker(Vec<CostPart>),
    /// Replicate [cost] (CR 702.56a): an additional cost paid any number of
    /// times; when you cast the spell, copy it for each time it was paid.
    Replicate(Vec<CostPart>),
    /// Escalate [cost] (CR 702.120a): paid for each mode chosen beyond the
    /// first.
    Escalate(Vec<CostPart>),
    /// Entwine [cost] (CR 702.42a): all modes for this additional cost.
    Entwine(Vec<CostPart>),
    /// Sneak [cost] (CR 702.190a): during your declare blockers step, cast
    /// for [cost] and returning an unblocked creature you control to hand.
    Sneak(Vec<CostPart>),
    /// Flanking (CR 702.25a).
    Flanking,
    /// Infect (CR 702.90): damage to players is poison, to creatures -1/-1 counters.
    Infect,
    /// Wither (CR 702.80): damage to creatures is -1/-1 counters.
    Wither,
    /// Toxic N (CR 702.164): combat damage to a player also gives N poison counters.
    Toxic(u32),
    /// Ascend on a permanent (CR 702.131b): any time its controller controls
    /// ten or more permanents, they get the city's blessing for the rest of
    /// the game.
    Ascend,
    /// Start your engines! (CR 702.179a): a player who controls a permanent
    /// with it and has no speed gets a speed of 1.
    StartYourEngines,
    /// Casualty N (CR 702.153a): as an additional cost, you may sacrifice a
    /// creature with power N or greater; when you do, copy the spell.
    Casualty(u32),
    /// Conspire (CR 702.78a): as an additional cost, you may tap two
    /// untapped creatures you control that each share a color with the
    /// spell; when you do, copy it.
    Conspire,
    /// Undaunted (CR 702.125a): this spell costs {1} less to cast for each
    /// opponent you have.
    Undaunted,
    /// Dethrone (CR 702.105a): whenever this creature attacks the player
    /// with the most life or tied for most life, put a +1/+1 counter on it.
    Dethrone,
    /// Increment (CR 702.191a): whenever you cast a spell, if this is a
    /// creature and the mana spent to cast that spell is greater than its
    /// power or its toughness, put a +1/+1 counter on it.
    Increment,
    /// Provoke (CR 702.39a): whenever this creature attacks, you may have
    /// target creature defending player controls block it this combat if
    /// able; if you do, untap that creature.
    Provoke,
    /// Undying (CR 702.93a): "When this permanent is put into a graveyard from
    /// the battlefield, if it had no +1/+1 counters on it, return it to the
    /// battlefield under its owner's control with a +1/+1 counter on it."
    Undying,
    /// Persist (CR 702.79a): the same with -1/-1 counters.
    Persist,
    /// Changeling (CR 702.73a): "This object is every creature type", a
    /// characteristic-defining ability that works everywhere.
    Changeling,
    /// Exalted (CR 702.83a): "Whenever a creature you control attacks
    /// alone, that creature gets +1/+1 until end of turn."
    Exalted,
    /// Bloodthirst N (CR 702.54a): "If an opponent was dealt damage this
    /// turn, this permanent enters with N +1/+1 counters on it."
    Bloodthirst(u32),
    /// Annihilator N (CR 702.86a): "Whenever this creature attacks,
    /// defending player sacrifices N permanents."
    Annihilator(u32),
    /// Battle cry (CR 702.91a): "Whenever this creature attacks, each other
    /// attacking creature gets +1/+0 until end of turn."
    BattleCry,
    /// Extort (CR 702.101a): "Whenever you cast a spell, you may pay {W/B}.
    /// If you do, each opponent loses 1 life and you gain life equal to the
    /// total life lost this way."
    Extort,
    /// Fear (CR 702.36b): blocked only by artifact and/or black creatures.
    Fear,
    /// Intimidate (CR 702.13b): blocked only by artifact creatures and/or
    /// creatures that share a color with it.
    Intimidate,
    /// Shadow (CR 702.28b): blocks and is blocked only by creatures with shadow.
    Shadow,
    /// Horsemanship (CR 702.31b): blocked only by creatures with horsemanship.
    Horsemanship,
    /// Skulk (CR 702.118b): not blocked by creatures with greater power.
    Skulk,
    /// Landwalk of a basic land type ("swampwalk", CR 702.14c).
    Landwalk(String),
    /// "This creature can't block" (a blocking restriction, CR 509.1a).
    CantBlock,
    /// "This creature can't attack" (an attacking restriction, CR 508.1a).
    CantAttack,
    /// "This creature can block only creatures with flying" (CR 509.1a).
    CanBlockOnlyFlying,
    /// "This creature can block an additional creature each combat" (CR
    /// 509.1a: it may block two attackers).
    CanBlockAdditional,
    /// "This creature can block any number of creatures" (CR 509.1a).
    CanBlockAnyNumber,
    /// "Attacks each combat if able", granted by another permanent (an
    /// attacking requirement, CR 508.1d; Furor of the Bitten).
    AttacksEachCombat,
    /// Riot (CR 702.136a): it may enter with an additional +1/+1 counter;
    /// if it doesn't, it gains haste.
    Riot,
    /// Unleash (CR 702.98a): it may enter with an additional +1/+1 counter,
    /// and it can't block as long as it has a +1/+1 counter on it.
    Unleash,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpellAbility {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<TargetSpec>,
    pub effect: Effect,
    /// "rather than pay this spell's mana cost" (CR 118.9).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alternative_costs: Vec<AltCost>,
    /// Additional costs (CR 601.2b).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additional_costs: Vec<CostPart>,
    /// "You may cast this spell as though it had flash if it targets
    /// [filter]" (Flash Photography): at instant speed, its first target
    /// must match (CR 601.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flash_if_targets: Option<ObjectFilter>,
    /// "As an additional cost to cast this spell, [A] or [B]": the caster
    /// chooses one as they cast it (CR 601.2b; Redirect Lightning).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additional_cost_options: Vec<Vec<CostPart>>,
    /// Strive: "costs [this] more to cast for each target beyond the first"
    /// (CR 601.2f).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub per_extra_target: Vec<CostPart>,
    /// "This spell costs {1} less to cast for each [quantity]" (Blasphemous
    /// Act; CR 601.2f): generic mana only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_reduction: Option<Quantity>,
    /// "Cast this spell only [condition]" (Seedtime: during your turn;
    /// CR 601.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cast_condition: Option<Condition>,
}

/// An alternative cost (CR 118.9), optionally conditional.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AltCost {
    /// Empty = "without paying its mana cost".
    #[serde(default)]
    pub cost: Vec<CostPart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<Condition>,
    /// Overload (CR 702.96): cast this way, the spell has no targets and
    /// this effect replaces its text ("target" becomes "each").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<Effect>,
    /// Evoke (CR 702.74a): a permanent cast this way is "evoked"; its
    /// "if its evoke cost was paid" trigger checks [`Condition::Evoked`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub evoke: bool,
    /// Bestow (CR 702.103a): cast this way, it's an Aura spell with
    /// enchant creature, targeting the creature it will enchant.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bestow: bool,
    /// Awaken (CR 702.113a): cast this way, the spell's
    /// [`Condition::Awakened`] rider and target apply.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub awaken: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActivatedAbility {
    pub cost: Vec<CostPart>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<TargetSpec>,
    pub effect: Effect,
    /// CR 602.5d: "Activate only as a sorcery".
    #[serde(default, skip_serializing_if = "is_default")]
    pub timing: Timing,
    /// "Activate only once each turn" (CR 602.5b).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub once_per_turn: bool,
    /// "Activate no more than twice each turn" (CR 602.5b): at most this
    /// many activations each turn; 0 means no such limit.
    #[serde(default, skip_serializing_if = "is_default")]
    pub max_per_turn: u8,
    /// "Power-up" (CR 702.193a): activate only once; if the permanent
    /// entered this turn, the cost is reduced by its mana cost.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub power_up: bool,
    /// "Activate only if [condition]" (CR 602.5b; Mox Opal's metalcraft).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<Condition>,
    /// The zone the ability works from, if not the battlefield (CR 113.6b,
    /// 113.6j, 113.6m): `hand` for channel and the Spirit Guides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone: Option<ZoneName>,
    /// "This ability costs {1} less to activate for each [quantity]": generic
    /// mana only (CR 601.2f via 602.2b).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_reduction: Option<Quantity>,
    /// "X can't be 0": the least X that may be announced (CR 107.3a).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x_min: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Timing {
    #[default]
    Any,
    Sorcery,
    /// "Activate only as an instant" (redundant for most abilities, but printed).
    Instant,
    /// A special action (CR 116.2): any time its player has priority; it
    /// doesn't use the stack (suspend of an instant or a card with flash).
    SpecialAction,
    /// A special action only when its player could cast a sorcery (suspend,
    /// CR 702.62a, 116.2f).
    SpecialActionSorcery,
}

impl ActivatedAbility {
    /// How many times each turn it can be activated, if that is limited
    /// (CR 602.5b).
    pub fn per_turn_limit(&self) -> Option<usize> {
        if self.once_per_turn {
            Some(1)
        } else {
            (self.max_per_turn > 0).then_some(usize::from(self.max_per_turn))
        }
    }
}

fn is_default<T: Default + PartialEq>(t: &T) -> bool {
    *t == T::default()
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TriggeredAbility {
    pub trigger: Trigger,
    /// Intervening "if" clause (CR 603.4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<Condition>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<TargetSpec>,
    pub effect: Effect,
    /// "This ability still resolves if its target becomes illegal" (an
    /// exception to CR 608.2b; Gilded Drake).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resolves_anyway: bool,
    /// "This ability triggers only once each turn" (Tataru Taru): after it
    /// triggers, its source's later matching events that turn are ignored.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub once_each_turn: bool,
    /// "Whenever one or more [objects] die / attack": once for each event,
    /// however many objects it involves (CR 603.2c).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub one_or_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StaticAbility {
    pub effect: StaticEffect,
    /// "During your turn, …", "As long as …".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<Condition>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplacementAbility {
    pub event: ReplaceEvent,
    /// What happens instead (CR 614.1a).
    pub instead: Effect,
    /// "If you would draw a card while your library has no cards in it".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<Condition>,
}

/// Events a replacement effect watches (CR 614.1).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ReplaceEvent {
    /// "If [object] would enter" / "As [object] enters" (CR 614.1c, 614.12).
    WouldEnter(ObjectFilter),
    /// "If [player] would draw a card" (CR 614.11).
    WouldDraw {
        by: PlayerRel,
        /// "except the first one they draw in each of their draw steps".
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        except_first_in_draw_step: bool,
        /// Dredge: it functions only while its card is in its owner's
        /// graveyard, for that player's draws (CR 702.52a).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        from_graveyard: bool,
    },
    /// "If [object] would be put into a graveyard from anywhere".
    WouldGoToGraveyard(ObjectFilter),
    /// A player would find cards while searching (Opposition Agent).
    WouldFindWhileSearching(PlayerRel),
}

// ---- triggers ----------------------------------------------------------------

/// Trigger events (CR 603.2).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Trigger {
    /// "When/Whenever [object] enters" (CR 603.6a).
    Enters(ObjectFilter),
    /// "dies" = put into a graveyard from the battlefield (CR 700.4).
    Dies(ObjectFilter),
    LeavesBattlefield(ObjectFilter),
    /// "When [object] is put into exile from the battlefield" (earthbend,
    /// CR 701.66a).
    Exiled(ObjectFilter),
    /// "Whenever [a permanent] is dealt damage" (CR 120.3): the triggering
    /// object is the permanent, the amount is how much.
    DealtDamage(ObjectFilter),
    /// "When the last [kind] counter is removed from this" (vanishing,
    /// CR 702.63a; suspend, CR 702.62a).
    LastCounterRemoved(CounterKind),
    /// "When this Class becomes level N" (CR 716.2a): its level became N.
    BecomesClassLevel(u32),
    /// "When ~ becomes monstrous" (CR 701.37a).
    BecomesMonstrous,
    /// "When ~ exploits a creature" (CR 702.110b).
    Exploits,
    /// "Whenever [object] deals damage" (combat or not, to anything; CR
    /// 120.3); "that much" is the amount.
    DealsDamage(ObjectFilter),
    /// "Whenever this creature transforms into [this face]" (CR 701.27):
    /// the permanent transformed and now shows this ability's face.
    TransformsIntoThis,
    /// "Whenever [player] casts [spell]".
    Cast {
        by: PlayerRel,
        spell: ObjectFilter,
        /// "their first [spell] each turn".
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        first_each_turn: bool,
        /// "their second spell each turn" (Kraum).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        second_each_turn: bool,
        /// "cast or copy" (magecraft): a copy of a spell put on the stack
        /// triggers it too (CR 707.10).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        or_copy: bool,
    },
    /// "Whenever [player] draws a card".
    Draws {
        by: PlayerRel,
        /// "except the first one they draw in each of their draw steps".
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        except_first_in_draw_step: bool,
        /// "their second card each turn" (Faerie Mastermind).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        second_each_turn: bool,
    },
    /// "Whenever [player] discards a card".
    Discards {
        by: PlayerRel,
    },
    /// "Whenever [object] becomes the target of a spell or ability [player]
    /// controls" (ward, CR 702.21a).
    BecomesTarget {
        by: PlayerRel,
        what: ObjectFilter,
        /// "becomes the target of a spell" (Labyrinth Guardian): not of an
        /// ability (CR 115.1).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        spell_only: bool,
    },
    /// "Whenever [player] gains life" (CR 119.9).
    GainsLife {
        by: PlayerRel,
    },
    /// A delayed trigger with the stated duration "this turn" ("until end of
    /// turn, whenever …"): it triggers each time until the turn ends
    /// (CR 603.7b).
    ThisTurn(Box<Trigger>),
    /// "When you next [event] this turn" (Doublecast): a delayed trigger
    /// that triggers only once (CR 603.7c) and ends with the turn if it
    /// hasn't (CR 603.7b).
    NextThisTurn(Box<Trigger>),
    /// "Whenever [player] wins a coin flip" (Tavern Scoundrel; CR 705.2).
    WinsCoinFlip {
        by: PlayerRel,
    },
    /// "Whenever [player] commits a crime" (Magda, the Hoardmaster; CR
    /// 700.13): a spell or ability they control targets an opponent, or
    /// something an opponent controls, or a card in an opponent's graveyard.
    CommitsCrime {
        by: PlayerRel,
    },
    /// "Whenever [player] creates a token" (Rosie Cotton of South Lane):
    /// once for each token created (CR 111.1, 603.2).
    CreatesToken {
        by: PlayerRel,
    },
    /// "Whenever one or more [kind] counters are put on ~" (Basking
    /// Broodscale): once per placement (CR 122.6, 603.2).
    CountersPutOnThis(CounterKind),
    /// "Whenever [player] loses life" (CR 119.3). With `exactly` (and the
    /// ability's `one_or_more`): "whenever one or more opponents each lose
    /// exactly 1 life" (Ob Nixilis, Captive Kingpin), once for each batch of
    /// simultaneous life loss in which every such player lost exactly that
    /// much (CR 603.2c).
    LosesLife {
        by: PlayerRel,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exactly: Option<u32>,
    },
    /// "Whenever [player] taps [object] for mana" (CR 605.1b).
    TapsForMana {
        by: PlayerRel,
        what: ObjectFilter,
    },
    /// "At the beginning of [step]" (e.g. upkeep, CR 503.1a; end step, CR 513.1a).
    BeginningOf {
        step: StepName,
        whose: PlayerRel,
    },
    Attacks(ObjectFilter),
    /// "Whenever [a creature] attacks alone" (exalted, CR 702.83a, 506.5).
    AttacksAlone(ObjectFilter),
    /// "Whenever [creature] blocks" (once per creature it blocks, CR 509.1h).
    Blocks(ObjectFilter),
    /// "Whenever [creature] becomes blocked": once, however many block it
    /// (CR 509.1h).
    BecomesBlocked(ObjectFilter),
    /// "Whenever this creature becomes blocked by a creature [filter]": once
    /// per such blocker, which is the triggering object (flanking, CR 702.25a).
    BecomesBlockedBy(ObjectFilter),
    /// "Whenever [attacker] becomes blocked by a [blocker]": once per such
    /// blocker, which is the triggering object (The Ring, CR 701.54c).
    AttackerBlockedBy {
        attacker: ObjectFilter,
        blocker: ObjectFilter,
    },
    /// "Whenever the Ring tempts you" (CR 701.54d).
    RingTemptsYou,
    /// "Whenever enchanted player is attacked" (Curse of Opulence): once
    /// each combat they're attacked; the triggering player is the attacker.
    EnchantedPlayerAttacked,
    /// "Whenever you attack" (CR 508.3d): once each combat in which one or
    /// more creatures [player] controls are declared as attackers.
    PlayerAttacks(PlayerRel),
    /// "Whenever ~ and at least N other creatures attack" (battalion; CR
    /// 508.1, 508.3a): ~ is among the declared attackers and at least N
    /// others were declared with it.
    AttacksWithOthers(u32),
    /// "Whenever you attack with N or more [creatures]" (CR 508.3c-d):
    /// once each combat, if at least N declared attackers match.
    PlayerAttacksWith {
        by: PlayerRel,
        with: ObjectFilter,
        at_least: u32,
    },
    /// "Whenever you attack a player" (CR 508.3b): once for each player
    /// attacked; "that player" is the defending player.
    AttacksAPlayer(PlayerRel),
    /// "Whenever [player] sacrifices [a permanent]" (CR 701.21a; Mayhem Devil).
    Sacrifices {
        by: PlayerRel,
        what: ObjectFilter,
    },
    /// "Whenever [object] becomes tapped" (CR 110.5; City of Brass).
    BecomesTapped(ObjectFilter),
    /// "Whenever a creature you control explores" (CR 701.44b).
    Explores(ObjectFilter),
    /// "When you do" after "you may exert ~ as it attacks": this object was
    /// exerted as it attacked (CR 701.43d, 607.2h).
    Exerted,
    /// Enlist's linked "when you do" (CR 702.154a, 607.2h): this object
    /// enlisted a creature, the triggering object.
    Enlisted,
    /// "When [this] is turned face up" (CR 708.8).
    TurnedFaceUp(ObjectFilter),
    /// "When you cycle this card": when it's discarded to pay its cycling
    /// cost (CR 702.29c); it triggers from the graveyard.
    Cycled,
    /// "Whenever a source [player] controls deals noncombat damage to an
    /// opponent" (Niv-Mizzet, Visionary); "that many" is the damage.
    NoncombatDamageToOpponent {
        by: PlayerRel,
    },
    /// "Whenever [player] searches their library" (CR 701.23; Archivist of Oghma).
    Searches {
        by: PlayerRel,
    },
    /// "Whenever [source] deals combat damage to a player".
    DealsCombatDamageToPlayer(ObjectFilter),
    /// "Whenever [creature] attacks and isn't blocked": it triggers in the
    /// declare blockers step if no creatures were declared as blockers for
    /// it (CR 508.3f, 509.3g).
    AttacksUnblocked(ObjectFilter),
    /// "Whenever a [filter] card is put into [whose] graveyard from anywhere"
    /// (`owner` in the filter names whose; a token isn't a card).
    PutIntoGraveyardFromAnywhere(ObjectFilter),
    /// "Whenever [source] deals combat damage to a player or planeswalker"
    /// (Psychic Frog): "that player" is the planeswalker's controller.
    DealsCombatDamageToPlayerOrPlaneswalker(ObjectFilter),
    /// "Whenever [source] deals combat damage to a creature" (Kashi-Tribe
    /// Warriors; CR 510.2): the triggering object ("that creature") is the
    /// creature dealt damage, the amount is how much.
    DealsCombatDamageToCreature(ObjectFilter),
    /// "Whenever [object] deals combat damage to [player]" with the player
    /// named ("Whenever a creature deals combat damage to you", The Cabbage
    /// Merchant; CR 510.2).
    CombatDamageToPlayer {
        /// "one or more [creatures]": once for each player dealt combat
        /// damage by them in a combat damage step (CR 510.2).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        one_or_more: bool,
        /// "deal damage" rather than combat damage: with `one_or_more`, a
        /// noncombat damage event from a matching source counts as well.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        any_damage: bool,
        what: ObjectFilter,
        to: PlayerRel,
    },
    /// "Whenever [player] activates an ability that isn't a mana ability"
    /// (CR 602.2b; mana abilities don't use the stack, CR 605.3a).
    Activates {
        by: PlayerRel,
        /// "activates a loyalty ability" (CR 606.4; Gideon the Oathless).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        loyalty: bool,
    },
    /// "When/Whenever [player] plays [another] land" (CR 305.1: playing a
    /// land is a special action, not casting; City of Traitors).
    PlaysLand {
        by: PlayerRel,
        /// "another land": not this object.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        other: bool,
    },
    /// "Whenever [player] plays a card from exile" (Prosper), "plays a land
    /// or casts a spell from anywhere other than their hand" (Shadow of the
    /// Goblin), "casts a spell from anywhere other than their hand"
    /// (Unstable Amulet): playing a card is playing a land or casting a
    /// spell (CR 305.1, 601.2i).
    Plays {
        by: PlayerRel,
        lands: bool,
        spells: bool,
        from: PlayedFrom,
    },
    /// A Saga's chapter N (CR 714.2b): "When one or more lore counters are
    /// put onto this Saga, if the number of lore counters on it was less
    /// than N and became at least N".
    Chapter(u32),
    /// Several trigger conditions for one ability ("When ~ enters and whenever …").
    AnyOf(Vec<Trigger>),
    /// A state trigger, "when [condition]" (CR 603.8): it triggers whenever
    /// the condition holds and it isn't already waiting to go on the stack
    /// or on the stack ("when you control no Islands").
    State(Condition),
}

/// Where a played card came from, for [`Trigger::Plays`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum PlayedFrom {
    /// "from exile".
    Exile,
    /// "from anywhere other than [their] hand".
    NotHand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum StepName {
    Upkeep,
    Draw,
    PrecombatMain,
    PostcombatMain,
    /// Either main phase ("your next main phase").
    Main,
    BeginningOfCombat,
    /// "At end of combat": as the end of combat step begins (CR 511.2).
    EndOfCombat,
    End,
    /// "At the beginning of the next cleanup step" (CR 514.3a).
    Cleanup,
}

// ---- static effects ----------------------------------------------------------

/// Continuous effects from static abilities (CR 604, 611.3).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum StaticEffect {
    /// Layer 7c: "[objects] get +N/+M".
    Pump {
        affected: ObjectFilter,
        power: i32,
        toughness: i32,
    },
    /// Layer 6: "[objects] have [keyword]".
    Grant {
        affected: ObjectFilter,
        keyword: Keyword,
    },
    /// Layer 6: "[objects] lose [keyword]" (Colossus Hammer; CR 613.1f).
    LoseKeyword {
        affected: ObjectFilter,
        keyword: Keyword,
    },
    /// Layer 6: "[objects] have \"[ability]\"" (Cryptolith Rite; CR 613.1f).
    GrantAbility {
        affected: ObjectFilter,
        ability: Box<Ability>,
    },
    /// Layer 6 for cards in a zone: "[cards] in your graveyard have
    /// retrace" (Six; CR 702.81a).
    GrantRetrace { affected: ObjectFilter },
    /// Layer 6 for cards in a zone: Underworld Breach's escape.
    GrantEscape {
        affected: ObjectFilter,
        extra_cost: Vec<CostPart>,
    },
    /// "Dinosaur spells you cast have prowl {2}{R}" (Hunting Velociraptor;
    /// CR 702.76a): the alternative cost for matching spells its controller
    /// casts.
    GrantProwl {
        affected: ObjectFilter,
        cost: Vec<CostPart>,
    },
    /// Layer 4: "[objects] are [types] in addition to their other types"
    /// (Opalescence; amass's type change).
    AddTypes {
        affected: ObjectFilter,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        types: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        subtypes: Vec<String>,
        /// "The same is true for [spells] you control and [cards] you own
        /// that aren't on the battlefield" (Encroaching Mycosynth, Maskwood
        /// Nexus): it also applies to those objects (CR 611.3a).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        outside: bool,
    },
    /// Layer 4: "[objects] are basic" (Rootpath Purifier; CR 205.4a, 613.1d).
    /// With `outside_zone`, it also applies to the matching cards in that
    /// zone ("and land cards in your library", CR 611.3a); their owner is
    /// their controller there.
    AddSupertype {
        affected: ObjectFilter,
        supertype: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outside_zone: Option<ZoneName>,
    },
    /// Layer 4: "~ is the chosen type in addition to its other types"
    /// (Adaptive Automaton: `chosen` names the stored creature type) or
    /// "[objects are] all creature types" (Stalactite Dagger: `None`, every
    /// creature type in the game as changeling; CR 205.3m, 702.73a).
    AddCreatureTypes {
        affected: ObjectFilter,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chosen: Option<String>,
        /// "The same is true for [spells] you control and [cards] you own
        /// that aren't on the battlefield" (Encroaching Mycosynth, Maskwood
        /// Nexus): it also applies to those objects (CR 611.3a).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        outside: bool,
    },
    /// Layer 4: "[objects] aren't [types]" (Heliod: "isn't a creature").
    RemoveTypes {
        affected: ObjectFilter,
        types: Vec<String>,
    },
    /// Layer 6: "[objects] lose all abilities" (Humility, Dress Down).
    LoseAllAbilities { affected: ObjectFilter },
    /// "[objects] have all activated abilities of all [cards] exiled with
    /// this" (Hazel's Brewmaster; layer 6, CR 613.1f, 607.2a).
    GrantLinkedAbilities {
        affected: ObjectFilter,
        /// The linked ability's `remember` name.
        linked: String,
        /// Which exiled cards' abilities ("creature cards").
        cards: ObjectFilter,
    },
    /// Layer 6: "[objects] have all activated abilities of [from]" (Marvin,
    /// Murderous Mimic: "of creatures you control that don't have the same
    /// name as this creature"; CR 613.1f).
    GrantActivatedAbilitiesOf {
        affected: ObjectFilter,
        from: ObjectFilter,
    },
    /// Layer 7c: "[objects] get +1/+1 for each [per]" (Urza's Saga's
    /// Construct: "for each artifact you control"; CR 613.4c).
    PumpPer {
        affected: ObjectFilter,
        per: ObjectFilter,
        /// "+1/+0 for each" (Storm-Kiln Artist).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        power_only: bool,
        /// "for each color among [per]" (Sisay, Weatherlight Captain): the
        /// number of colors among those objects, not the number of objects.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        colors: bool,
        /// "for each basic land type among lands you control" (domain,
        /// Kavu Scout; CR 207.2c): the number of basic land types among
        /// `per`, not the number of objects.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        domain: bool,
        /// "~ gets -x/-x, where x is your life total" (Death's Shadow; CR
        /// 107.1b): the controller's life total, not a count of `per`; a
        /// negative total counts as negative.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        life: bool,
        /// The change per object when it isn't +1/+1 or +1/+0: "gets -1/-1
        /// for each card in your hand" (Dread Slag), "+2/+2 for each Aura
        /// attached to it" (Kor Spiritdancer). Overrides `power_only`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        each: Option<[i32; 2]>,
    },
    /// Layer 7b: "[objects] have base power and toughness N/M" (CR 613.4b).
    SetBasePt {
        affected: ObjectFilter,
        power: BasePt,
        toughness: BasePt,
    },
    /// One ability whose effect applies in several layers; once it starts
    /// applying it keeps applying to the same objects (CR 613.6).
    Multi(Vec<StaticEffect>),
    /// Layer 4: set (or add) a land type. Blood Moon: replace = true.
    LandType {
        affected: ObjectFilter,
        land_type: String,
        replace: bool,
    },
    /// "[who] can't cast [spells]" (Grand Abolisher, Silence).
    CantCast {
        who: PlayerRel,
        spells: ObjectFilter,
    },
    /// "[who] can't activate abilities of [sources]".
    CantActivate {
        who: PlayerRel,
        sources: ObjectFilter,
        /// "... unless they're mana abilities" (Disruptor Flute; CR 605).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        except_mana: bool,
    },
    /// "~ has flying as long as an exiled card used to craft it has flying.
    /// The same is true for first strike, …" (Wretched Bonemass; CR
    /// 702.167c): each named keyword a card linked under `name` has.
    KeywordsFromLinked {
        affected: ObjectFilter,
        name: String,
        keywords: Vec<String>,
    },
    /// "This doesn't untap during your untap step" (CR 502.3).
    DoesntUntap(ObjectFilter),
    /// "Skip your [step]" (CR 614.1b).
    SkipStep { who: PlayerRel, step: StepName },
    /// A rule about players: "You can't lose the game" (Platinum Angel).
    PlayerRule {
        who: PlayerRel,
        rule: PlayerRuleKind,
    },
    /// "[spells] cost {N} more to cast" (Thalia; CR 601.2f).
    CostIncrease {
        spells: ObjectFilter,
        amount: u32,
        /// "… cast from graveyards or from exile" (Aven Interrupter).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        from_graveyard_or_exile: bool,
    },
    /// "[spells] cost {N} less to cast" (Grand Arbiter Augustin IV;
    /// CR 601.2f): generic mana only.
    CostReduction { spells: ObjectFilter, amount: u32 },
    /// "[spells] can't be countered" (Allosaurus Shepherd; CR 101.2).
    SpellsCantBeCountered { spells: ObjectFilter },
    /// "Activated abilities of [objects] cost {N} less to activate. This
    /// effect can't reduce the mana in that cost to less than one mana"
    /// (Power Artifact; CR 601.2f, 602.2b).
    ActivationCostReduction {
        affected: ObjectFilter,
        amount: u32,
        /// "Abilities you activate that aren't mana abilities" (Zirda, the
        /// Dawnwaker): only abilities the static's controller activates, of
        /// any source.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        by_you: bool,
        /// Without "this effect can't reduce the mana in that cost to less
        /// than one mana" (Blossoming Tortoise): the cost can reach zero.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        to_zero: bool,
    },
    /// Named rule modifications.
    Rule(RuleMod),
}

/// The event that caused a trigger, for "if [event] causes a triggered
/// ability ... to trigger" (CR 603.2d).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum TriggerCause {
    /// "[a permanent] entering [the battlefield]".
    Entering(ObjectFilter),
    /// "a creature dying" (CR 700.4).
    Dying(ObjectFilter),
    /// "a creature [you control] attacking" (CR 508.1).
    Attacking(ObjectFilter),
}

/// Statics that modify game rules rather than objects. A closed set the engine
/// implements one by one; adding a variant is a reviewed engine change.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum RuleMod {
    /// "You control your opponents while they're searching their libraries" (CR 723).
    ControlOpponentsWhileSearching,
    /// "You may play those cards … spend mana as though any color" (linked to exiled cards).
    MayPlayExiledWithThis { any_color_mana: bool },
    /// "You may cast [creature] spells from among cards you own exiled with
    /// ~ by [extra cost] in addition to paying their other costs" (Dawnhand
    /// Dissident; CR 601.2f, 607.2a). `filter.remembered` names the link.
    MayCastLinkedExiles {
        filter: ObjectFilter,
        extra: Vec<CostPart>,
    },
    /// "You may cast this card from exile" (Eternal Scourge; it works in
    /// exile, CR 113.6f).
    MayCastFromExile,
    /// "Mana abilities of ~ cost an additional N life to activate" (Thran
    /// Portal; CR 118.8, 605.3).
    ManaAbilitiesCostLife(u32),
    /// "You may cast this card from your graveyard" (CR 601.3: a permission
    /// that works in the graveyard, CR 113.6).
    MayCastFromGraveyard,
    /// "You may cast this card from your graveyard or from exile" (Squee).
    MayCastFromGraveyardOrExile,
    /// "This spell can't be countered" (a static ability that functions on the stack, CR 101.2).
    CantBeCountered,
    /// "Creatures entering don't cause abilities to trigger" (Torpor Orb).
    CreaturesEnteringDontTrigger,
    /// "Each player can't cast more than one spell each turn" (Rule of Law).
    OneSpellEachTurn,
    /// "Each player can't draw more than one card each turn" (Spirit of the
    /// Labyrinth; CR 121.1, 101.2): further draws don't happen.
    OneDrawEachTurn,
    /// "Each opponent can't draw more than one card each turn" (Narset,
    /// Parter of Veils; CR 101.2).
    OpponentsOneDrawEachTurn,
    /// "Each player can't cast more than one noncreature spell each turn"
    /// (Deafening Silence).
    OneNoncreatureSpellEachTurn,
    /// "Instant and sorcery spells you control have split second" (Samut,
    /// Tyrant of Naktamun; CR 702.61a).
    InstantsSorceriesSplitSecond,
    /// "Each opponent can cast spells only any time they could cast a
    /// sorcery" (Teferi, Time Raveler; CR 307.1).
    OpponentsSorceryTiming,
    /// "[This creature] attacks each combat if able" (CR 508.1d).
    AttacksEachCombat,
    /// "Enchanted creature … is goaded" (Impetus Auras; CR 701.15b): the
    /// creature this is attached to is goaded by this permanent's
    /// controller for as long as it's attached.
    GoadsEnchanted,
    /// "[This creature] blocks each combat if able" (CR 509.1c).
    BlocksEachCombat,
    /// "[This creature] must be blocked if able" (CR 509.1c).
    MustBeBlocked,
    /// "All creatures able to block [this creature] do so" (CR 509.1c).
    AllAbleBlockIt,
    /// "[This creature] can't attack alone", "… can't block alone", "…
    /// can't attack or block alone" (CR 506.5, 508.1c, 509.1b).
    Alone { attack: bool, block: bool },
    /// "Creatures can't attack you [or planeswalkers you control] unless
    /// their controller pays {N} for each creature they control that's
    /// attacking you" (Propaganda, Ghostly Prison; CR 508.1d, 508.1h): a
    /// cost to attack this permanent's controller with each `attackers`
    /// creature.
    AttackTax {
        generic: u32,
        attackers: ObjectFilter,
        planeswalkers: bool,
    },
    /// "Prevent all damage that would be dealt to [this]" (CR 615.1a).
    PreventAllDamageToThis,
    /// "If damage would be dealt to ~, prevent that damage. Remove a +1/+1
    /// counter from ~" (Phantom Centaur; CR 615.1a): the damage is prevented
    /// even with no counter left; damage dealt at the same time (several
    /// blockers, CR 510.2) removes only one counter.
    PreventDamageToThisRemovingCounter(CounterKind),
    /// "Prevent all combat damage that would be dealt to [this]" (Diamond
    /// Weapon; CR 615.1a, 510.2).
    PreventAllCombatDamageToThis,
    /// "Prevent all combat damage that would be dealt by [this]", granted
    /// until end of turn by "prevent all combat damage that would be dealt
    /// by target attacking creature this turn" (Restrain; CR 615.1a, 510.2).
    PreventAllCombatDamageByThis,
    /// An Aura's "prevent all [combat] damage that would be dealt [to and]
    /// by enchanted creature" (Muzzle, Sandskin; CR 615.1a): damage dealt
    /// to (`to`) or by (`by`) what this is attached to.
    PreventDamageAttached { to: bool, by: bool, combat: bool },
    /// "Prevent all [combat | noncombat] damage that would be dealt to
    /// [creatures you control]" (Inner Sanctum, Crystal Barricade; CR
    /// 615.1a): a prevention effect of this permanent, not an ability of
    /// the creatures. `combat`: combat damage only; `noncombat`:
    /// noncombat damage only; neither: all damage.
    PreventDamageTo {
        what: ObjectFilter,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        combat: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        noncombat: bool,
    },
    /// "~ [saddles Mounts and] crews Vehicles as though its power were N
    /// greater" (CR 702.122a, 702.171a): its power counts N more toward
    /// those costs.
    CrewPowerBonus { n: i32, saddles: bool },
    /// "You may exert ~ as it attacks" (CR 701.43d): an optional cost to
    /// attack (CR 508.1g); `once_per_turn`: "if ~ hasn't been exerted this
    /// turn" (Combat Celebrant). Its "when you do" ability is a triggered
    /// ability on [`Trigger::Exerted`] (linked, CR 607.2h).
    MayExertAsAttacks { once_per_turn: bool },
    /// "Any player may cast spells as though they had flash" (Tidal
    /// Barracuda; CR 601.3b).
    AllPlayersCastAsThoughFlash,
    /// "[This] can't be blocked by creatures with greater power" (Locke).
    CantBeBlockedByGreaterPower,
    /// "[This] can't be blocked by creatures with power N or less" (CR 509.1b).
    CantBeBlockedByPowerAtMost(i32),
    /// "~ can't be blocked by creatures with power N or greater" (CR 509.1b).
    CantBeBlockedByPowerAtLeast(i32),
    /// "~ can't block creatures with power N or greater" (Goblin Mutant;
    /// CR 509.1b): a restriction on this creature as a blocker.
    CantBlockPowerAtLeast(i32),
    /// "~ can't block creatures with power N or less" (CR 509.1b).
    CantBlockPowerAtMost(i32),
    /// "creatures with power less than ~'s power can't block it" (CR 509.1b).
    CantBeBlockedByLesserPower,
    /// "~ can't be blocked except by N or more creatures" (CR 509.1b).
    CantBeBlockedExceptByNOrMore(u32),
    /// "~ can't be blocked except by creatures with flying or reach" (Signal
    /// Pest; CR 509.1b): only blockers matching the filter.
    CantBeBlockedExceptBy(ObjectFilter),
    /// "[This] can't be blocked by more than one creature" (CR 509.1b).
    CantBeBlockedByMoreThanOne,
    /// "[This] can't be blocked by [creatures of that color]" (Skrelv; CR
    /// 509.1b): no blocker matching the filter.
    CantBeBlockedBy(ObjectFilter),
    /// "If a triggered ability of a [permanent] you control triggers, that
    /// ability triggers an additional time" (CR 603.2d): the filter names
    /// the trigger's source.
    TriggersAdditionalTime(ObjectFilter),
    /// "You may cast [creature / Aura and Equipment] spells as though they
    /// had flash" (Prophet of Kruphix, Sigarda's Aid; CR 601.3b): the filter
    /// names the spells.
    CastAsThoughFlash(ObjectFilter),
    /// "Untap all [permanents] you control during each other player's untap
    /// step" (Seedborn Muse, Unwinding Clock, Prophet of Kruphix; CR 502.3):
    /// the filter names what untaps (`this` for "untap ~").
    UntapDuringOthersUntap(ObjectFilter),
    /// "If [an artifact or creature] entering causes a triggered ability of
    /// [a permanent you control] to trigger, that ability triggers an
    /// additional time" (Panharmonicon, Teysa Karlov, Isshin; CR 603.2d).
    CausedTriggersAdditionalTime {
        cause: TriggerCause,
        source: ObjectFilter,
    },
    /// "You may choose not to untap [this] during your untap step" (CR 502.3).
    MayChooseNotToUntap,
    /// "You may spend blue mana as though it were mana of any color to pay
    /// the activation costs of [this]'s abilities" (Quicksilver Elemental).
    BlueAsAnyColorForOwnAbilities,
    /// "If an effect would create one or more tokens under your control, it
    /// creates twice that many of those tokens instead" (CR 614.1a): token
    /// counts are multiplied by `0` (Doubling Season, Parallel Lives).
    TokensMultiplied(u32),
    /// "If you would create one or more [subtype] tokens, instead create
    /// those tokens plus an additional [subtype] token" (Xorn; CR 614.1a).
    /// With a multiplier too, the creating player orders them (CR 616.1).
    TokensAdded { subtype: String, extra: u32 },
    /// "If one or more tokens would be created under your control, those
    /// tokens plus an additional Food token are created instead" (Peregrin
    /// Took; CR 614.1a): one predefined token of this name more.
    ExtraTokenCreated(String),
    /// "If you would create a Clue, Food, or Treasure token, instead create
    /// one of each" (Academy Manufactor; CR 614.1a): the tokens of these
    /// kinds being created become that many of each kind.
    OneOfEach(Vec<String>),
    /// "Lands you control enter untapped" (Spelunking, Horizon Explorer;
    /// CR 614.1c): even one an effect puts onto the battlefield tapped.
    LandsEnterUntapped,
    /// "Each spell that would cost less than [N] mana to cast costs [N]
    /// mana to cast" (Trinisphere): applied to the total cost after
    /// increases and reductions (CR 601.2f); the extra is generic.
    SpellsCostAtLeast(u32),
    /// "If an effect would put one or more [counter] counters on a [filter]
    /// you control, it puts twice that many … instead" (Doubling Season,
    /// Branching Evolution). `counter` is any kind when absent.
    CountersMultiplied {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        counter: Option<CounterKind>,
        on: ObjectFilter,
        factor: u32,
    },
    /// "If one or more [counter] counters would be put on a [filter],
    /// that many plus one … are put on it instead" (Hardened Scales, Kami
    /// of Whispered Hopes; CR 614.1a). `counter` is any kind when absent.
    CountersAdded {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        counter: Option<CounterKind>,
        on: ObjectFilter,
        extra: u32,
    },
    /// "If you would gain life, you gain twice that much life instead"
    /// (Boon Reflection).
    LifeGainMultiplied(u32),
    /// "If a source [you control] would deal damage to [an opponent or a
    /// permanent an opponent controls], it deals double that damage instead"
    /// (Twinflame Tyrant, Fiery Emancipation, Furnace of Rath).
    DamageMultiplied {
        any_source: bool,
        to_opponents: bool,
        factor: u32,
    },
    /// "Double all damage equipped creature would deal" (Mjölnir; CR
    /// 614.1a): damage from the creature this is attached to, times N.
    AttachedDamageMultiplied(u32),
    /// "[This] can't attack unless defending player controls a [filter]"
    /// (CR 508.1c).
    CantAttackUnlessDefenderControls(ObjectFilter),
    /// "[This] can't attack if defending player controls a [filter]" (CR
    /// 508.1c).
    CantAttackIfDefenderControls(ObjectFilter),
    /// "[This] can't be blocked as long as defending player controls a
    /// [filter]" (CR 509.1b; the defending player is the blocker's
    /// controller, CR 506.2).
    CantBeBlockedIfDefenderControls(ObjectFilter),
    /// "You control enchanted [permanent]" (an Aura; layer 2, CR 613.1b):
    /// control lasts while the Aura stays attached to it.
    ControlEnchanted,
    /// "Hexproof from activated and triggered abilities": this permanent
    /// can't be the target of abilities its controller's opponents control
    /// (CR 702.11d; Volatile Stormdrake).
    HexproofFromAbilities,
    /// "Creature cards you own that aren't on the battlefield have flash"
    /// (Teferi, Mage of Zhalfir; CR 702.8a).
    OwnCreatureCardsHaveFlash,
    /// "Each player who has cast a nonartifact spell this turn can't cast
    /// additional nonartifact spells" (Ethersworn Canonist).
    OneNonartifactSpellEachTurn,
    /// "Your opponents can't cast spells from anywhere other than their
    /// hands" (Drannith Magistrate).
    OpponentsCastOnlyFromHand,
    /// "You may spend mana as though it were mana of any color to activate
    /// abilities of creatures you control" (Agatha's Soul Cauldron).
    AnyColorForCreatureAbilities,
    /// "You may spend mana as though it were mana of any color" (Chromatic
    /// Orrery): for every cost its controller pays (CR 609.4b).
    SpendManaAsAnyColor,
    /// "Each opponent can't cast noncreature spells with mana value greater
    /// than the number of lands that player controls" (Lavinia, Azorius
    /// Renegade). X counts at its chosen value (CR 202.3e), so the engine
    /// caps the X an affected player may choose.
    OpponentsNoncreatureManaValueAtMostLands,
    /// "Creature cards in graveyards and libraries can't enter the
    /// battlefield. Players can't cast spells from graveyards or libraries."
    /// (Grafdigger's Cage).
    GraveyardLibraryLock,
    /// "Permanent cards in graveyards can't enter the battlefield" (Soulless
    /// Jailer).
    GraveyardPermanentsCantEnter,
    /// "Spells you cast from exile have convoke" (Hoarding Broodlord;
    /// CR 702.51a).
    SpellsCastFromExileHaveConvoke,
    /// "Noncreature spells you cast from exile have convoke" (Party
    /// Thrasher; CR 702.51a).
    NoncreatureSpellsCastFromExileHaveConvoke,
    /// "If a land is tapped for two or more mana, it produces {C} instead of
    /// any other type and amount" (Damping Sphere; CR 106.12b, 614.1a).
    LandsTappedForTwoMakeOneColorless,
    /// "Each spell a player casts costs {1} more to cast for each other spell
    /// that player has cast this turn" (Damping Sphere; CR 601.2f).
    CostMorePerOtherSpellThisTurn,
    /// "Players can't cast noncreature spells from graveyards or exile"
    /// (Soulless Jailer).
    NoNoncreatureFromGraveyardOrExile,
    /// "If an opponent would search a library, that player searches the top
    /// four cards of that library instead" (Aven Mindcensor).
    OpponentsSearchTopFour,
    /// "You may look at the top card of your library any time. You may play
    /// lands and cast spells from the top of your library. If you cast a
    /// spell this way, pay life equal to its mana value rather than pay its
    /// mana cost." (Bolas's Citadel).
    PlayFromTopPayingLife,
    /// "You may play lands and cast spells [with mana value N or greater]
    /// from the top of your library" (Glarb, The Reality Chip; CR 601.3,
    /// 305.1), paying their costs as usual.
    PlayFromTop {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        spells_min_mana_value: Option<u32>,
        /// "You may play lands from the top of your library" (Oracle of Mul
        /// Daya): no spells.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        lands_only: bool,
        /// "You may cast creature spells from the top of your library"
        /// (Elven Chorus): only spells with one of these card types; any
        /// spell when empty.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        spell_types: Vec<String>,
        /// "… cast … spells from the top of your library" with no "play
        /// lands": lands can't be played from there (Elven Chorus).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        no_lands: bool,
    },
    /// "Play with the top card of your library revealed" (Oracle of Mul
    /// Daya; CR 400.2): every player may see it.
    TopRevealed,
    /// "You may look at the top card of your library any time" (Glarb).
    LookAtTop,
    /// "Each spell you cast has split second if mana from an artifact was
    /// spent to cast it" (Shadow the Hedgehog; CR 702.61a, 106.3).
    SplitSecondIfArtifactMana,
    /// "If a source you control would deal noncombat damage to an opponent or
    /// a permanent an opponent controls, it deals that much damage plus N
    /// instead" (Artist's Talent; CR 614.1a).
    NoncombatDamageToOpponentsPlus(u32),
    /// "For each non-Human creature you control, you may have that creature
    /// assign its combat damage as though it weren't blocked" (Zilortha;
    /// CR 510.1c).
    NonHumansAssignAsThoughUnblocked,
    /// "You may have this creature assign its combat damage as though it
    /// weren't blocked" (Deathcoil Wurm; CR 510.1c).
    AssignAsThoughUnblocked,
    /// "The 'legend rule' doesn't apply" (Mirror Gallery; CR 704.5j).
    NoLegendRule,
    /// "You may activate abilities of creatures you control as though those
    /// creatures had haste" (Thousand-Year Elixir; CR 302.6).
    AbilitiesAsThoughHaste,
}

/// The exceptions to a copy effect (CR 707.9). They become part of the
/// copy's copiable values.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopyExcept {
    /// Card types added ("except it's an artifact in addition").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<String>,
    /// Subtypes added ("except it's an Illusion in addition", CR 707.9b).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtypes: Vec<String>,
    /// Abilities the copy gains (CR 707.9a), e.g. haste.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub abilities: Vec<Ability>,
    /// "except it isn't legendary".
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_legendary: bool,
    /// "... if that creature doesn't have vanishing" (Flesh Duplicate): the
    /// abilities and counters apply only to a copy of something without it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unless_vanishing: bool,
    /// "and it loses all other card types": its card types are exactly
    /// `types` (CR 205.1a), and it keeps only subtypes of those types.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub only_types: bool,
    /// "it enters with an additional [counter] on it if it's a [type]"
    /// (Spark Double). Not a copiable value (CR 707.9).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub counters: Vec<TypedCounter>,
    /// "except their power is half that creature's power and their
    /// toughness is half that creature's toughness. Round up each time"
    /// (Saw in Half; CR 707.9b): from the creature as it last existed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub half_pt: bool,
    /// "except it's 1/1" (The Jolly Balloon Man; CR 707.9b).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_pt: Option<[i32; 2]>,
    /// "… red … in addition to its other colors" (color letters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub add_colors: Option<String>,
    /// "except it's black" (color letters): the copy's colors are exactly
    /// these (CR 707.9b; embalm, eternalize).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colors: Option<String>,
    /// "it has no mana cost" (CR 707.9b; its mana value is 0, CR 202.3a).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_mana_cost: bool,
    /// "except its name is ~" (CR 707.9b): the copy keeps the name of the
    /// card whose ability makes it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_name: bool,
    /// "except it's a 4/4 black Zombie" (no "in addition"): `subtypes`
    /// replace its creature types (CR 205.1a).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub set_creature_types: bool,
}

fn is_default_except(e: &CopyExcept) -> bool {
    *e == CopyExcept::default()
}

/// A player choosing among the cards a search found (Intuition).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchSplit {
    pub chooser: PlayerRef,
    pub count: Quantity,
    pub chosen_to: Destination,
}

/// A choice players can vote for, and what each vote for it does.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoteChoice {
    pub name: String,
    pub per_vote: Effect,
}

/// A counter a copy enters with if it has a card type.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypedCounter {
    pub if_type: String,
    pub counter: CounterKind,
    /// How many (one if omitted).
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub amount: u32,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_one(n: &u32) -> bool {
    *n == 1
}

/// Player-affecting rules an effect can create (CR 613.10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum PlayerRuleKind {
    /// "your life total can't change".
    LifeCantChange,
    /// "For each {B} in a cost, you may pay 2 life rather than pay that
    /// mana" (K'rrik, Son of Yawgmoth): each {B} pays like {B/P}.
    BlackManaAsTwoLife,
    /// "You may play [N] additional land[s] on each of your turns" (CR 305.2).
    AdditionalLands(u32),
    /// "you gain protection from everything" (CR 702.16j).
    ProtectionFromEverything,
    /// "You can't lose the game" (CR 104.3a: conceding still works).
    CantLose,
    /// "Your opponents can't win the game" (CR 104.2a still applies).
    OpponentsCantWin,
    /// "Spells you control can't be countered" (Veil of Summer).
    SpellsCantBeCountered,
    /// "You have hexproof from [colors]" (CR 702.11d).
    HexproofFrom(kiln_types::Colors),
    /// "You have hexproof" (CR 702.11c): opponents' spells and abilities
    /// can't target you.
    Hexproof,
    /// "You have shroud" (CR 702.18a): no spell or ability can target you.
    Shroud,
    /// "Spells you control can't be countered by [colors] spells" (Autumn's
    /// Veil; CR 101.2).
    SpellsCantBeCounteredBy(kiln_types::Colors),
    /// "Creatures you control can't be the targets of [colors] spells"
    /// (Autumn's Veil; CR 115.4).
    CreaturesUntargetableBySpells(kiln_types::Colors),
    /// "[player] can't cast spells" (Silence, Orim's Chant).
    CantCastSpells,
    /// "[player] can't play lands this turn" (Solfatara; CR 305.2b): no
    /// land plays at all.
    CantPlayLands,
    /// "[player] can't activate planeswalkers' loyalty abilities" (Revel in
    /// Silence; CR 606.3).
    CantActivateLoyalty,
    /// "[player] can't cast noncreature spells" (Ranger-Captain of Eos).
    CantCastNoncreatureSpells,
    /// "Damage that would reduce your life total to less than 1 reduces it
    /// to 1 instead" (Angel's Grace).
    DamageCantReduceBelowOne,
    /// "Creatures [player] controls can't attack" (Orim's Chant kicked:
    /// "creatures can't attack this turn" applies to every player).
    CreaturesCantAttack,
    /// "Creatures without flying [player] controls can't block" (Sundering
    /// Eruption: every player, this turn; CR 509.1a).
    CreaturesWithoutFlyingCantBlock,
    /// "You have no maximum hand size" (Reliquary Tower; CR 402.2, 514.1).
    NoMaximumHandSize,
    /// "Your maximum hand size is reduced by two" (Locust Miser), "…
    /// increased by two": added to the maximum hand size (CR 402.2).
    MaxHandSizeChange(i32),
    /// "Players can't gain life" (Erebos, Sulfuric Vortex; CR 119.7).
    CantGainLife,
    /// "Untap all permanents you control during each other player's untap
    /// step" (Seedborn Muse; CR 502.3).
    UntapDuringOthersUntapSteps,
    /// "You draw a card during each opponent's draw step" (Teferi, Who
    /// Slows the Sunset's emblem): right after that player's draw (CR 504.1).
    DrawDuringOpponentsDrawSteps,
    /// "You may play lands and cast spells from your graveyard" (Yawgmoth's Will).
    PlayFromGraveyard,
    /// "You may play lands from your graveyard" (Crucible of Worlds; CR 305.1).
    PlayLandsFromGraveyard,
    /// "If a card would be put into your graveyard from anywhere, exile that
    /// card instead" (Yawgmoth's Will; CR 614.1a).
    GraveyardExileInstead,
    /// "You may cast spells [this turn] as though they had flash"
    /// (Borne Upon a Wind, Emergence Zone; CR 601.3b, 702.8a).
    CastAsThoughFlash,
    /// "You may cast noncreature spells as though they had flash" (Valley
    /// Floodcaller; CR 601.3b).
    CastNoncreatureAsThoughFlash,
    /// "You may cast sorcery spells as though they had flash" (Teferi, Time
    /// Raveler; CR 601.3b).
    CastSorceriesAsThoughFlash,
    /// "You may cast colorless spells and artifact spells as though they
    /// had flash" (Liberator, Urza's Battlethopter; CR 601.3b).
    CastColorlessOrArtifactAsThoughFlash,
    /// "You may cast artifact spells as though they had flash" (Shimmer
    /// Myr; CR 601.3b).
    CastArtifactsAsThoughFlash,
}

/// A base power or toughness set by a static ability (CR 613.4b).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum BasePt {
    Fixed(i32),
    /// The affected object's mana value (Opalescence).
    ManaValue,
    /// "equal to the number of [permanents]" (a characteristic-defining
    /// ability, CR 604.3, 613.4a).
    Count(ObjectFilter),
    /// "equal to the number of cards in your hand / graveyard" (Psychosis
    /// Crawler; CR 604.3): the source's controller's zone.
    CardsInYour(ZoneName),
    /// The printed value: "~'s power is equal to …" leaves the toughness.
    Printed,
    /// The number of cards linked to it under this name that are still in
    /// exile ("the number of cards exiled with it", CR 607.2a; Unlicensed
    /// Hearse).
    CountLinked(String),
    /// The total power of the cards linked to it under this name ("the
    /// exiled cards used to craft it", CR 702.167c; Wretched Bonemass).
    TotalPowerOfLinked(String),
    /// "the number of basic land types among lands you control" (domain;
    /// CR 207.2c, 604.3).
    Domain,
    /// "… each equal to your life total" (Serra Avatar; CR 604.3).
    YourLife,
}

// ---- effects -----------------------------------------------------------------

/// One-shot effects, executed in written order (CR 608.2c).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Effect {
    /// Several effects in order ("…, then …").
    Seq(Vec<Effect>),
    /// "Choose one —" (CR 700.2).
    Modal {
        min: u32,
        max: u32,
        modes: Vec<Effect>,
        /// "If you control a commander as you cast this spell, you may choose
        /// both instead" (Jeska's Will): a higher maximum under a condition.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_if: Option<Box<MaxIf>>,
        /// Spree (CR 702.172a): each chosen mode's additional cost, by mode.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        mode_costs: Vec<Vec<CostPart>>,
        /// "You may choose the same mode more than once" (CR 700.2d).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        repeat: bool,
    },
    /// "You may [effect]" (the controller chooses at resolution, CR 608.2d).
    May(Box<Effect>),
    /// "[who] may [action]. If [they] do, [then]. If [they] don't, [otherwise]."
    IfDoes {
        who: PlayerRef,
        action: Box<Effect>,
        then: Box<Effect>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        otherwise: Option<Box<Effect>>,
    },
    /// "If [condition], [then]."
    If {
        condition: Condition,
        then: Box<Effect>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        otherwise: Option<Box<Effect>>,
    },
    /// "[effect] unless [payer] pays [cost]" (CR 118.12).
    Unless {
        payer: PlayerRef,
        cost: Vec<CostPart>,
        effect: Box<Effect>,
    },
    /// "Return it to the battlefield under its owner's control with a flying
    /// counter on it" (Luminous Broodmoth): it enters with the counters
    /// (CR 122.6). Devour's three times the number sacrificed (CR 702.82a).
    MoveWithCounters {
        what: ObjectSet,
        to: Destination,
        under_owners: bool,
        counter: CounterKind,
        amount: Quantity,
    },
    /// "Each player …": the effect runs for each player in APNAP order (CR 101.4), binding `each`.
    ForEachPlayer {
        players: PlayerRel,
        effect: Box<Effect>,
    },
    /// "Each [permanent] connives" (CR 701.50c): `effect` once for each
    /// object, which it knows as `Remembered("each_object")`; the controller
    /// chooses the order.
    ForEachObject {
        what: ObjectSet,
        effect: Box<Effect>,
    },
    /// Pay a cost as part of an effect.
    Pay {
        who: PlayerRef,
        cost: Vec<CostPart>,
    },
    DealDamage {
        to: Recipient,
        amount: Quantity,
    },
    Destroy(ObjectSet),
    /// "Destroy [objects]. They can't be regenerated" (CR 701.19c).
    DestroyNoRegen(ObjectSet),
    Exile {
        what: ObjectSet,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        face_down: bool,
        /// Name the exiled objects for later reference (CR 607 linked abilities).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remember: Option<String>,
    },
    /// Put objects into a zone ("Put that card into your hand", "Return … to its owner's hand").
    Move {
        what: ObjectSet,
        to: Destination,
        /// "under their owners' control" (otherwise the effect's controller
        /// puts permanents onto the battlefield under their own, CR 110.2).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        under_owners: bool,
    },
    /// "[objects] get +N/+M until end of turn" (a layer 7c effect with a duration, CR 611.2).
    Pump {
        what: ObjectSet,
        power: Quantity,
        toughness: Quantity,
    },
    /// "[object] enters tapped", as a replacement's modification (CR 614.1c).
    EntersTapped,
    /// "This enters with N [kind] counters on it" (CR 614.1c, 122.6); X is
    /// the spell's X (0 if it wasn't cast).
    EntersWithCounters {
        counter: CounterKind,
        amount: Quantity,
    },
    /// "Reveal [objects]" (CR 701.20a), e.g. the top card of a library.
    Reveal(ObjectSet),
    /// "Reveal cards from the top of [who]'s library until you reveal a card
    /// matching [filter]. Put that card into [found_to] and the rest into [rest_to]."
    RevealUntil {
        who: PlayerRef,
        filter: ObjectFilter,
        found_to: Destination,
        rest_to: Destination,
    },
    Sacrifice {
        who: PlayerRef,
        what: ObjectSet,
    },
    /// CR 701.6
    Counter(ObjectSet),
    /// "Counter ... If that spell is countered this way, exile it instead of
    /// putting it into its owner's graveyard" (Force of Negation).
    CounterAndExile(ObjectSet),
    /// "Counter target spell. If that spell is countered this way, put it on
    /// top of its owner's library instead of into that player's graveyard"
    /// (Memory Lapse; CR 701.6a, 614.1a).
    CounterToTopOfLibrary(ObjectSet),
    /// "Counter [spell]. If it's countered this way, exile it with N time
    /// counters on it instead; if it doesn't have suspend, it gains suspend"
    /// (Delay; CR 702.62).
    CounterAndSuspend {
        what: ObjectSet,
        counters: u32,
    },
    /// "Look at [player]'s hand" (Gitaxian Probe).
    LookAtHand(PlayerRef),
    /// "Each player gains control of all creatures they own" (Homeward
    /// Path; CR 613.1b): a lasting control effect for each owner.
    OwnersGainControl(ObjectFilter),
    /// "Search its owner's graveyard, hand, and library for any number of
    /// cards with the same name as that card and exile them" (Surgical
    /// Extraction; CR 701.23a, 201.2): the controller picks any of them.
    ExileSameName(ObjectRef),
    /// "Look at the top seven cards of your library", the cards staying
    /// where they are for the rest of the effect; only the controller sees
    /// them (Birthing Ritual).
    LookAtCards(ObjectSet),
    /// "Double target player's life total" (CR 701.10d): they gain or lose
    /// life to end at twice the current total.
    DoubleLifeTotal(PlayerRef),
    Draw {
        who: PlayerRef,
        amount: Quantity,
    },
    Discard {
        who: PlayerRef,
        what: DiscardSpec,
    },
    GainLife {
        who: PlayerRef,
        amount: Quantity,
    },
    LoseLife {
        who: PlayerRef,
        amount: Quantity,
    },
    /// CR 106.3
    AddMana {
        mana: ManaSpec,
        /// "Spend this mana only to cast [spells]" (CR 106.6).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        spend_only_on: Option<ObjectFilter>,
        /// `spend_only_on` names the sources of activated abilities this mana
        /// may pay for, not spells ("Spend this mana only to activate
        /// abilities of creature sources", Shang-Chi; CR 106.6).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        for_abilities: bool,
        /// Spells matching `spend_only_on` or abilities of sources matching
        /// it ("spend this mana only to cast creature spells or activate
        /// abilities of creatures", Castle Garenbrig; CR 106.6).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        also_abilities: bool,
        /// "... and that spell can't be countered" (Delighted Halfling).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        uncounterable: bool,
        /// Who gets the mana, if not the controller ("its controller adds",
        /// Wild Growth: the player who tapped the land).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<PlayerRef>,
        /// "Until end of turn, you don't lose this mana as steps and phases
        /// end" (Birgi; CR 500.5).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep_until_end_of_turn: bool,
    },
    /// CR 701.23. A search for "a card" (an empty filter) must find one if
    /// possible (701.23d); a filter states a quality, so finding nothing is
    /// allowed (701.23b). With `to: top_of_library` the library is shuffled
    /// before the found cards go on top (CR 701.24b), so no separate
    /// `shuffle` follows.
    Search {
        who: PlayerRef,
        filter: ObjectFilter,
        count: Quantity,
        to: Destination,
        reveal: bool,
        /// "with mana value X or less": an amount worked out as the search
        /// happens (Green Sun's Zenith).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_mana_value: Option<Quantity>,
        /// "Search your library and/or graveyard" (Finale of Devastation).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        graveyard: bool,
        /// "put one onto [to] and the other into [rest_to]" (Cultivate): the
        /// first card found goes to `to`, the rest here.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rest_to: Option<Destination>,
        /// Name the found cards for later parts of the effect ("untap that
        /// land"; CR 400.7j finds them in the public zone they went to).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remember: Option<String>,
        /// "up to N cards": finding fewer is allowed (CR 701.23d).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        up_to: bool,
        /// "cards with different names" (Gifts Ungiven).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        different_names: bool,
        /// "with mana value equal to [amount]": a minimum to go with
        /// `max_mana_value` (Neoform).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_mana_value: Option<Quantity>,
        /// The found cards stay in the library, remembered, for later parts
        /// of the effect to move ("If that card's mana value is ...",
        /// Transmute Artifact); `to` is unused.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        hold: bool,
        /// "[player] chooses N of them. Put the chosen cards [there] and the
        /// rest [`to`]" (Intuition, Gifts Ungiven).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        split: Option<SearchSplit>,
        /// Whose library, if not the searcher's ("Search target opponent's
        /// library", Praetor's Grasp).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        library: Option<PlayerRef>,
    },
    Shuffle(PlayerRef),
    /// CR 701.22
    Scry {
        who: PlayerRef,
        amount: Quantity,
    },
    /// "Surveil N" (CR 701.25a): look at the top N, put any number into
    /// the graveyard and the rest back on top in any order.
    Surveil {
        who: PlayerRef,
        amount: Quantity,
    },
    /// "Regenerate [objects]" (CR 701.19a): the next time this turn each
    /// would be destroyed, instead tap it, remove all damage from it and
    /// remove it from combat.
    Regenerate(ObjectSet),
    /// Look at the top N cards and redistribute them (Ponder, Thassa's Oracle, Kinnan).
    LookAtTop {
        who: PlayerRef,
        count: Quantity,
        /// Up to this many matching cards may go to `take_to`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        take: Option<TakeSpec>,
        /// Where the rest go.
        rest: RestOrder,
    },
    /// "Look at the top five cards of your library and may reveal a land
    /// card and/or an instant or sorcery card from among them" (Explore the
    /// Vastlands): one choice per take, in order, each from the cards still
    /// looked at; then the rest go per `rest`.
    LookAtTopEach {
        who: PlayerRef,
        count: Quantity,
        takes: Vec<TakeSpec>,
        rest: RestOrder,
    },
    /// Move cards a player chooses from one of their zones (Brainstorm's put-back).
    MoveCards {
        who: PlayerRef,
        from: ZoneName,
        count: Quantity,
        to: Destination,
        /// "Any number of cards" (Valakut Awakening): `count` is ignored, the
        /// player may stop at any point, and how many were moved is kept
        /// as this ctx variable ("that many").
        #[serde(default, skip_serializing_if = "Option::is_none")]
        any_number: Option<String>,
    },
    Tap(ObjectSet),
    Untap(ObjectSet),
    /// "Tap or untap [objects]": the controller chooses which as it
    /// resolves (Pestermite).
    TapOrUntap(ObjectSet),
    /// "End the turn" (CR 724.1; Sundial of the Infinite).
    EndTheTurn,
    /// "Exile [objects], then return those cards to the battlefield under
    /// their owners' control" (Displacer Kitten; new objects, CR 400.7).
    Flicker(ObjectSet),
    /// "Exile [object], then return it to the battlefield tapped under its
    /// owner's control" (Eldrazi Confluence; CR 400.7, 110.5b).
    FlickerTapped(ObjectSet),
    /// "Exile [object]. It becomes plotted." (Aven Interrupter; CR 702.170c).
    ExilePlotted(ObjectSet),
    /// "Exile [objects], then return that card / those cards to the
    /// battlefield under your control" (Cloudshift, Ghostly Flicker; CR 400.7).
    FlickerYours(ObjectSet),
    /// "After this phase, there is an additional combat phase" (CR 500.8).
    AdditionalCombatPhase,
    /// "After this main phase, there is an additional combat phase followed
    /// by an additional main phase" (Relentless Assault; CR 500.8, 505.1a).
    AdditionalCombatAndMainAfterMain,
    /// "You control [player] during that player's next turn" (Mindslaver;
    /// CR 723.1).
    ControlNextTurn(PlayerRef),
    /// "You gain control of [player] during that player's next turn. After
    /// that turn, that player takes an extra turn" (Emrakul, the Promised
    /// End; CR 723.1, 500.7).
    ControlNextTurnThenExtraTurn(PlayerRef),
    /// Voting (CR 701.38): starting with the controller, each player in turn
    /// order votes for one choice; then each choice's effect happens once
    /// per vote for it, in the listed order (Council's dilemma).
    Vote {
        choices: Vec<VoteChoice>,
        /// "While voting, you may vote an additional time" (CR 701.38d).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        extra_vote: bool,
    },
    /// "Until end of turn, [objects] have base power and toughness P/T and
    /// become [subtypes] in addition to their other types" (Allosaurus
    /// Shepherd; CR 613.4b, 613.1d, 611.2c).
    Become {
        what: ObjectSet,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base_pt: Option<[i32; 2]>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        add_subtypes: Vec<String>,
        /// Card types it becomes in addition ("becomes a 0/0 Robot artifact
        /// creature"; layer 4, CR 613.1d).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        add_types: Vec<String>,
        /// Card types it loses ("It's an enchantment (not a creature)",
        /// Enduring Vitality; layer 4, CR 613.1d).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        remove_types: Vec<String>,
        /// No "until end of turn": the effect lasts indefinitely (CR 611.2a).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        permanent: bool,
        /// The colors it becomes ("a 2/1 blue Faerie creature"; layer 5,
        /// CR 613.1e, 105.3). A one-byte set, so `Effect` stays small (the
        /// parser and interpreter recurse through it).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        colors: Option<kiln_types::Colors>,
        /// "Becomes an X/X …, where X is …": the base power and toughness
        /// are the effect's X ([`Effect::WithX`]), counted once as it
        /// resolves (CR 608.2h), not `base_pt`.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        x_pt: bool,
        /// "With all creature types" (Mutavault; CR 205.3m): every creature
        /// type in the game, as changeling (CR 702.73a).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        all_creature_types: bool,
    },
    /// "[objects] become[s] the creature type of your choice until end of
    /// turn" (Mistform Wall): the creature type chosen under `store`
    /// replaces their creature types (layer 4, CR 205.1b, 613.1d).
    BecomeChosenCreatureType {
        what: ObjectSet,
        store: String,
    },
    /// "Remove [objects] from combat" (CR 506.4): a blocked attacker stays
    /// blocked (CR 509.1h).
    RemoveFromCombat(ObjectSet),
    /// "[player] gets {E}{E}…" (energy counters, CR 107.14, 122.1).
    GainEnergy {
        who: PlayerRef,
        amount: Quantity,
    },
    /// "[player] puts all the cards from their [zone] on the bottom of their
    /// library in a random order" (Endurance).
    PutZoneOnBottom {
        who: PlayerRef,
        zone: ZoneName,
    },
    /// "Exile [objects] until this leaves the battlefield" (CR 610.3): they
    /// return under their owners' control once it has left; nothing is
    /// exiled if it already has (CR 610.3c).
    ExileUntilSourceLeaves(ObjectSet),
    /// "[this] deals N damage divided as you choose among [the targets in
    /// slot]": the division is chosen as the spell is cast, at least 1 to
    /// each target (CR 601.2d).
    DealDividedDamage {
        slot: u8,
        amount: Quantity,
        /// "among one or two targets": the printed cap on targets, when it
        /// isn't "any number of" (Fire // Ice; CR 601.2d).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        most: Option<u32>,
    },
    /// "[player] mills N cards" (CR 701.13a): the milled cards are added to
    /// `remember` (so "each player mills" collects them all).
    Mill {
        who: PlayerRef,
        count: Quantity,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remember: Option<String>,
    },
    /// "Until end of turn, you may cast a spell from among [cards]": one
    /// of them (Locke, Treasure Hunter).
    MayCastOneThisTurn(ObjectSet),
    /// "Put any number of [filter] cards [from zone] into [destination]":
    /// `who` picks zero or more of the matching cards (Vivien on the Hunt's
    /// "creature cards milled this way").
    MoveAnyNumber {
        who: PlayerRef,
        zone: ZoneName,
        filter: ObjectFilter,
        to: Destination,
    },
    /// "Return up to [count] [filter] cards with total mana value [max] or
    /// less from your graveyard to the battlefield" (Lively Dirge).
    ReturnWithTotalManaValue {
        filter: ObjectFilter,
        count: u32,
        max_total: u32,
    },
    /// "The next spell [player] casts this turn can't be countered"
    /// (Mistrise Village; CR 101.2).
    NextSpellUncounterable(PlayerRef),
    /// "The next creature spell you cast this turn can be cast as though it
    /// had flash. that spell can't be countered. that creature enters with
    /// an additional +1/+1 counter on it" (Savage Summoning; CR 601.3b,
    /// 101.2, 614.1c): a boon the controller's next matching spell uses up.
    /// "[objects] can't be blocked by creatures [player] controls this turn"
    /// (The Black Gate; CR 509.1b).
    CantBeBlockedByPlayerThisTurn {
        what: ObjectSet,
        player: PlayerRef,
    },
    /// "target creature can't block ~ this turn" (Spin Engine; CR 509.1b):
    /// each of the blockers can't block the attacker this turn.
    CantBlockThisTurn {
        blockers: ObjectSet,
        attacker: ObjectRef,
    },
    /// "target creature blocks ~ this turn if able" (Crashing Boars; CR
    /// 509.1c): a blocking requirement for each of the blockers.
    BlocksThisTurnIfAble {
        blockers: ObjectSet,
        attacker: ObjectRef,
    },
    /// "target creature blocks ~ this combat if able" (provoke; CR 702.39a,
    /// 509.1c): the requirement ends with the combat phase.
    BlocksThisCombatIfAble {
        blockers: ObjectSet,
        attacker: ObjectRef,
    },
    NextSpellBoon {
        filter: ObjectFilter,
        flash: bool,
        uncounterable: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        counter: Option<CounterKind>,
    },
    /// "Choose an opponent at random": the game's random choice, stored
    /// under this name for `PlayerRef::Chosen`.
    ChooseRandomOpponent {
        store: String,
    },
    /// "[amount] damage to [player] or a planeswalker that player controls":
    /// the effect's controller chooses which (Vial Smasher).
    DamagePlayerOrPlaneswalker {
        who: PlayerRef,
        amount: Quantity,
    },
    /// "Change the target of [spell with a single target] to [object]"
    /// (Hydroelectric Specimen; CR 115.7a): only if that's a legal target.
    ChangeTargetTo {
        what: ObjectRef,
        to: ObjectRef,
    },
    /// "Exchange [a]'s text box and [b]'s" (Deadpool, Trading Card): a
    /// text-changing effect (layer 3, CR 612.1, 613.1c) on both. With
    /// `entering`, [a] is entering (an "as enters" exchange, CR 614.12): its
    /// new "enters" abilities trigger (CR 603.6d).
    ExchangeTextBoxes {
        a: ObjectRef,
        b: ObjectRef,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        entering: bool,
    },
    /// Cascade's exile (CR 702.85a): exile cards from the top of your library
    /// until a nonland card with mana value less than this spell's; remember
    /// it as `hit` and every exiled card as `all`. With `max`, discover's
    /// (CR 701.57a): until a nonland card with mana value `max` or less.
    CascadeExile {
        hit: String,
        all: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<Quantity>,
    },
    /// "Put [cards] on the bottom of their owners' libraries in a random
    /// order" (those still in exile).
    BottomRandom(ObjectSet),
    /// "Return it to the battlefield under its owner's control with a
    /// [counter] on it" (undying, persist; the counter is on it as it
    /// enters, CR 122.6).
    ReturnWithCounter {
        what: ObjectSet,
        counter: CounterKind,
    },
    /// "When [something happens] this way, [triggered ability]": a reflexive
    /// triggered ability (CR 603.12), put on the stack the next time a player
    /// would receive priority, with its targets chosen then.
    Reflexive(Box<Ability>),
    /// "Change a target of [spell or ability] to [object]" (Spellskite;
    /// CR 115.7d): one target the object is a legal choice for; the
    /// effect's controller picks which when there are several.
    ChangeATargetTo {
        what: ObjectRef,
        to: ObjectRef,
    },
    /// "Exchange control of [spell] and [permanent]. Then the spell's
    /// controller may choose new targets for it" (Sudden Substitution;
    /// CR 701.12a-b, 115.7d).
    ExchangeSpellControl {
        spell: ObjectRef,
        permanent: ObjectRef,
    },
    /// "Activated abilities of [the permanent] can't be activated this
    /// turn" (Trickbind): the source of the ability in target slot N.
    SourceCantActivateThisTurn(u8),
    /// "Transform [permanents]" (CR 701.27a): a double-faced permanent turns
    /// over to its other face, staying the same object (CR 712.18).
    Transform(ObjectSet),
    /// "Convert [permanents]" (CR 701.28a): as transforming.
    Convert(ObjectSet),
    /// "[objects] can't be sacrificed this turn" (Slicer, Hired Muscle).
    CantBeSacrificedThisTurn(ObjectSet),
    /// "[You] get an emblem with [ability]" (CR 114.2): an emblem the
    /// effect's controller owns and controls, in the command zone.
    CreateEmblem(Box<Ability>),
    /// "[player] becomes the monarch" (CR 725.1, 725.3).
    BecomeMonarch(PlayerRef),
    /// "goad [creatures]" (CR 701.15): until the effect's controller's next
    /// turn, each attacks each combat if able and attacks another player if
    /// able.
    Goad(ObjectSet),
    /// "Copy that ability", the activated ability that triggered this one
    /// (Rings of Brighthearth; CR 707.10). Its controller may choose new
    /// targets for the copy (CR 707.10c).
    CopyTriggeringAbility {
        new_targets: bool,
    },
    CreateToken {
        token: TokenSpec,
        count: Quantity,
        controller: PlayerRef,
        /// "that's tapped and attacking" (CR 508.4).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        attacking: bool,
        /// "create a tapped [token]" (CR 111.1; Tataru Taru's Treasure).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        tapped: bool,
        /// Names the tokens for the rest of the effect ("sacrifice them at
        /// the beginning of the next end step"; mobilize, CR 702.181a).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remember: Option<String>,
    },
    /// "Create your choice of a Blood token, a Clue token, or a Food token"
    /// (Transmutation Font): one token, chosen by the controller as the
    /// effect resolves (CR 608.2d).
    CreateTokenChoice(Vec<TokenSpec>),
    /// "Until the beginning of your next upkeep, you may play [cards]"
    /// (Grinning Totem): the permission ends as its controller's next
    /// upkeep begins.
    MayPlayUntilYourUpkeep(ObjectSet),
    /// "Create a Royal Role token attached to [object]" (CR 111.10j–r,
    /// 303.7): `role` names the predefined token ("Royal Role"). With no
    /// creature to enchant, the token isn't created (CR 303.4i).
    CreateRole {
        role: String,
        on: ObjectRef,
        /// Written "that creature" (an earlier target), not a new target.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        that: bool,
    },
    /// "Put its counters on [objects]" (Star Pupil): as many of each kind
    /// of counter as `from` has, or had as it last existed on the
    /// battlefield (CR 122.1, 608.2h).
    PutItsCounters {
        from: ObjectRef,
        to: ObjectSet,
    },
    /// "Put N [kind] counters on [objects]" (CR 122.1, 122.6).
    PutCounters {
        what: ObjectSet,
        counter: CounterKind,
        amount: Quantity,
    },
    /// "Remove N [kind] counters from [objects]" (as many as there are, CR 609.3).
    RemoveCounters {
        what: ObjectSet,
        counter: CounterKind,
        amount: Quantity,
    },
    /// CR 701.47
    Amass {
        subtype: String,
        amount: Quantity,
    },
    /// Choose a value at resolution and remember it as `store`.
    Choose {
        what: ChoiceSpec,
        store: String,
    },
    /// Create a delayed triggered ability (CR 603.7).
    Delayed {
        at: Trigger,
        effect: Box<Effect>,
        /// The object the trigger's `this` refers to ("when that land
        /// dies", earthbend), if not the source.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        about: Option<ObjectRef>,
    },
    /// "[player] takes an extra turn after this one" (CR 500.7); `at_end`:
    /// "At the beginning of that turn's end step, [effect]" (Final Fortune),
    /// a delayed trigger set up as that turn begins.
    ExtraTurn {
        who: PlayerRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at_end: Option<Box<Effect>>,
        /// "Skip the untap step of that turn" (Savor the Moment; CR 614.10b).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        skip_untap: bool,
        /// "During that turn, damage can't be prevented" (Alchemist's Gambit;
        /// CR 615.12).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        unpreventable: bool,
    },
    /// "[objects] phase out" (CR 702.26).
    PhaseOut {
        what: ObjectSet,
    },
    /// "[objects] gain all activated abilities of [target] until end of turn"
    /// (Quicksilver Elemental; layer 6, CR 613.1f): the abilities it has as
    /// the effect begins (CR 611.2c).
    GainActivatedAbilitiesOf {
        what: ObjectSet,
        from: ObjectRef,
    },
    /// "Note the type of mana spent to pay this activation cost" (Jeweled
    /// Amulet): stored on the source under this name.
    NoteManaSpent(String),
    /// "[this] becomes prepared" (CR 722.3a, 722.3c).
    BecomePrepared(ObjectSet),
    /// "[effect], where X is [quantity]": X is that quantity (counted once,
    /// as this part of the effect begins) wherever `effect` says X.
    WithX {
        x: Quantity,
        effect: Box<Effect>,
    },
    /// "[effect] for as long as [this] remains tapped" (CR 611.2b): the
    /// continuous effects `effect` creates last while the source stays
    /// tapped on the battlefield (and, with `control`, under its
    /// controller's control), ending for good once that stops.
    WhileSourceTapped {
        effect: Box<Effect>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        control: bool,
        /// "For as long as you control ~" (Yuffie): only the control part;
        /// the source may untap (CR 611.2b).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        control_only: bool,
    },
    /// Turns this face-down permanent face up (CR 702.37e, 708.8); with
    /// `megamorph`, a +1/+1 counter as it turns (CR 702.37b, 708.11).
    TurnFaceUp {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        megamorph: bool,
    },
    /// "Until your next turn, [player] ..." (CR 611.2a): a rule for a player.
    PlayerRule {
        who: PlayerRef,
        rule: PlayerRuleKind,
        /// "this turn" / "until end of turn" instead of "until your next turn".
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        until_end_of_turn: bool,
        /// "for the rest of the game" (Sea Gate Restoration).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        for_rest_of_game: bool,
    },
    /// "Exchange control of [a] and [b]" (CR 701.12a-b); `otherwise` runs if
    /// no exchange happens ("If you don't or can't make an exchange, ...").
    ExchangeControl {
        a: ObjectRef,
        b: ObjectRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        otherwise: Option<Box<Effect>>,
    },
    /// "Attach this to [object]" (CR 701.3); with `what`, attach that
    /// object instead ("attach an Equipment you control to ~").
    Attach {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        what: Option<ObjectRef>,
        to: ObjectRef,
        /// The Aura may enchant only that object from now on (Necromancy's
        /// "enchant creature put onto the battlefield with Necromancy").
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        bound: bool,
    },
    /// "Return enchanted creature card to the battlefield under your control
    /// and attach this to it" (Animate Dead).
    ReturnAttached,
    /// "Put [Aura card] onto the battlefield attached to [object]" (CR
    /// 303.4f): it stays where it is if it couldn't legally enchant that
    /// object (CR 303.4g).
    PutAttached {
        what: ObjectSet,
        to: ObjectRef,
    },
    /// [`Effect::ReturnAttached`], tapped (Dance of the Dead).
    ReturnAttachedTapped,
    /// "Unattach this" (CR 701.3d; reconfigure).
    Unattach,
    /// "Pair this creature with [object]" (soulbond, CR 702.95a, 702.95c).
    Pair(ObjectSet),
    /// "This Class's level becomes N" (CR 716.2a).
    SetClassLevel(u32),
    /// "Cast it transformed without paying its mana cost" (CR 712.11a,
    /// 310.11b): its back face goes on the stack. Usually inside a `May`.
    CastTransformed(ObjectSet),
    /// "[player] chooses up to N [permanents]" on the battlefield, named
    /// `remember` for the rest of the effect (Mount Doom: "Choose up to two
    /// creatures, then destroy the rest").
    ChoosePermanents {
        who: PlayerRef,
        filter: ObjectFilter,
        up_to: u32,
        remember: String,
    },
    /// "Then choose one of them" (Party Thrasher): the controller chooses
    /// `count` of the objects remembered as `from` (all of them if there
    /// are no more), named `remember` for the rest of the effect.
    ChooseRemembered {
        from: String,
        count: u32,
        remember: String,
    },
    /// "You may cast any number of spells from among [cards] without paying
    /// their mana costs" (Etali, Primal Conqueror): one at a time, during
    /// the resolution, until its controller stops (CR 608.2g, 118.9).
    CastAnyNumberFree(ObjectSet),
    /// "Choose one [of them]": its controller chooses exactly one of these
    /// objects, named `remember` for the rest of the effect (Chandra,
    /// Flameshaper: "Exile the top three cards of your library. Choose one.
    /// You may play that card this turn"; CR 608.2d).
    ChooseOneOf {
        what: ObjectSet,
        remember: String,
    },
    /// "Flip a coin" (CR 705.1): `won` if the controller wins the flip,
    /// otherwise `lost`.
    FlipCoin {
        won: Box<Effect>,
        lost: Box<Effect>,
    },
    /// "Return [objects] to the battlefield transformed under [their
    /// owners'] control" (CR 712.14a): back face up.
    ReturnTransformed(ObjectSet),
    /// "Cast [object] without paying its mana cost. If a spell cast this way
    /// would be put into your graveyard, exile it instead" (Finale of
    /// Promise; CR 608.2g, 614.1a): the spell is remembered as `remember`.
    CastAndExile {
        what: ObjectSet,
        remember: String,
    },
    /// "[player] [does something]": the effect runs with that player as
    /// "you" ("its controller mills …. They may cast that card", Tibalt's
    /// Trickery).
    AsPlayer {
        who: PlayerRef,
        effect: Box<Effect>,
    },
    /// "Roll N [sides]-sided dice" (CR 706.1, 706.2): how many natural
    /// results were odd and how many even are stored as `odd` and `even`
    /// (Clown Car).
    RollDice {
        count: Quantity,
        sides: u32,
        odd: String,
        even: String,
    },
    /// "Choose 1, 2, or 3 at random" (CR 706): stored as `store`.
    RandomNumber {
        min: i64,
        max: i64,
        store: String,
    },
    /// "Exile cards from the top of your library until you exile a [card]"
    /// (a nonland card "with a different name than [object]"): the card
    /// found is remembered as `hit`, every exiled card as `all`.
    ExileUntil {
        until: ObjectFilter,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        named_differently_from: Option<ObjectRef>,
        hit: String,
        all: String,
    },
    /// "Return the top creature card of your graveyard to the battlefield"
    /// (Shallow Grave, Corpse Dance): the topmost matching card, remembered
    /// as `remember` for "that creature" and "it" after.
    ReturnTopOfGraveyard {
        filter: ObjectFilter,
        remember: String,
    },
    /// "[player] chooses an artifact, a creature, … from among the
    /// [nonland] permanents they control": one permanent of each card type,
    /// if they control one (a permanent of several types may be chosen for
    /// each), added to `remember` (Cataclysm, Cataclysmic Gearhulk, Ajani,
    /// Nacatl Avenger). "Then sacrifices the rest" is a `Sacrifice` after.
    KeepOneOfEach {
        who: PlayerRef,
        types: Vec<String>,
        among: ObjectFilter,
        remember: String,
    },
    /// "Until your next turn, [spells] you cast cost {N} less to cast"
    /// (Ral, Leyline Prodigy; CR 601.2f, 611.2b): generic mana only.
    CostLessUntilYourNextTurn {
        spells: ObjectFilter,
        amount: u32,
    },
    /// "[spells] you cast this turn cost {X} less to cast, where X is …"
    /// (Rowan, Scion of War; CR 601.2f): X is fixed as this resolves, and
    /// only generic mana is reduced.
    CostLessThisTurn {
        spells: ObjectFilter,
        amount: Quantity,
    },
    /// "Until your next turn, [spells] your opponents cast cost {N} more to
    /// cast" (Tax Collector; CR 601.2f, 611.2b): generic mana. The filter's
    /// controller relation is to the effect's controller.
    CostMoreUntilYourNextTurn {
        spells: ObjectFilter,
        amount: u32,
    },
    /// "Detain [objects]" (CR 701.35a): until the effect controller's next
    /// turn, they can't attack or block and their activated abilities can't
    /// be activated.
    Detain(ObjectSet),
    /// Notes the card types of [object] under `store`, for a later "that
    /// shares a card type with it" (Braids, Arisen Nightmare; CR 205.2a).
    /// Later sacrifices in the same effect don't change what was noted.
    RememberCardTypes {
        of: ObjectRef,
        store: String,
    },
    /// Records that this ability did its once-each-turn action (The
    /// Sensational She-Hulk: "Do this only once each turn").
    MarkDoneThisTurn,
    /// "Until end of turn, you don't lose unspent red mana as steps and
    /// phases end" (The Last Agni Kai; CR 500.5): mana symbols such as
    /// "{R}".
    KeepUnspentMana(String),
    /// After an `AddMana`: "if that mana is spent on a creature spell, it
    /// gains haste" (Hall of the Bandit Lord; CR 106.6), "… until end of
    /// turn" (Arena of Glory). Does nothing as it resolves; the mana carries
    /// the rider.
    HasteIfSpentOnCreature {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        until_end_of_turn: bool,
    },
    /// "Gain control of [objects]" (layer 2, CR 613.1b), until end of turn or for good.
    /// CR 701.34a: choose any number of permanents and/or players with
    /// counters; each gets one more counter of each kind it has.
    Proliferate,
    /// "Learn" (CR 701.48a): "you may discard a card. If you do, draw a
    /// card. If you didn't discard a card, you may reveal a Lesson card you
    /// own from outside the game and put it into your hand." Commander
    /// games have no sideboard (CR 903.5e), so the Lesson part finds nothing.
    Learn,
    /// "[player] gets N poison counters" (CR 122.1f).
    GetPoison {
        who: PlayerRef,
        count: Quantity,
    },
    /// "Adapt N" (CR 701.46a): N +1/+1 counters on this permanent if it has
    /// none.
    Adapt(u32),
    /// "[objects] explores" (CR 701.44a).
    Explore(ObjectSet),
    /// "Look at a card at random in [player]'s hand" (Urza's Bauble).
    LookAtRandomCard(PlayerRef),
    /// "Switch [objects]'s power and toughness until end of turn" (layer 7d,
    /// CR 613.4d).
    SwitchPt(ObjectSet),
    /// "That creature doesn't untap during its controller's next untap step"
    /// (CR 502.3).
    DoesntUntapNext(ObjectSet),
    /// "[objects] gains protection from the color of your choice until end
    /// of turn": the color chosen earlier as `store` (CR 702.16a).
    ProtectionFromChosenColor {
        what: ObjectSet,
        store: String,
        /// What the chosen color gives: protection (the default), hexproof
        /// from it, or "can't be blocked by creatures of that color" (Skrelv).
        #[serde(default, skip_serializing_if = "is_default")]
        kind: ChosenColorKind,
    },
    /// Suspend's special action: exile this card from the hand with N time
    /// counters on it (CR 702.62a).
    SuspendThis(u32),
    /// Madness's trigger: cast this exiled card by paying its madness cost
    /// (CR 702.35a).
    CastForMadness,
    /// Foretell's special action: exile this card from the hand face down
    /// (CR 702.143a).
    ForetellThis,
    /// Plot's special action: exile this card from the hand; it becomes
    /// plotted (CR 702.170a).
    PlotThis,
    /// Ninjutsu's effect: put this card onto the battlefield tapped and
    /// attacking what the returned creature attacked (CR 702.49a, 702.49c).
    Ninjutsu,
    /// "Prevent the next N damage that would be dealt to [target] this turn"
    /// (a prevention shield, CR 615.7); `amount: None` prevents all of it.
    PreventDamage {
        target: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        amount: Option<Quantity>,
    },
    /// "Prevent all combat damage that would be dealt this turn" (Fog; CR 615.1a).
    PreventAllCombatDamage,
    /// "Prevent all combat damage that would be dealt to players this turn"
    /// (Defend the Hearth; CR 615.1a): creatures still take theirs.
    PreventAllCombatDamageToPlayers,
    /// "[object] deals damage equal to [amount] to [recipient]" from another
    /// source than this one (bite: "target creature you control deals damage
    /// equal to its power to target creature you don't control"; CR 120.1).
    DealDamageFrom {
        from: ObjectRef,
        to: Recipient,
        amount: Quantity,
    },
    /// "[a] fights [b]": each deals damage equal to its power to the other
    /// (CR 701.14a).
    Fight {
        a: ObjectSet,
        b: ObjectSet,
    },
    /// The rest of unearth after the return (CR 702.84a): the source gains
    /// haste, is exiled at the beginning of the next end step, and is exiled
    /// instead if it would leave the battlefield.
    Unearthed,
    GainControl {
        what: ObjectSet,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        until_end_of_turn: bool,
        /// Who gains control, if not the effect's controller ("an opponent
        /// gains control of this artifact": a chosen opponent).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<PlayerRef>,
    },
    /// "[effect]. You may repeat this process any number of times" (Ad Nauseam).
    Repeat(Box<Effect>),
    /// "As many times as you choose, you may [effect]" (Lim-Dûl's Vault):
    /// asked before each time (none is allowed), and only while the
    /// effect's first part can be done (a life payment, CR 119.4).
    AnyNumberOfTimes(Box<Effect>),
    /// Shuffle a library except its top `keep` cards ("shuffle and put the
    /// last cards you looked at on top", Lim-Dûl's Vault; CR 701.24a).
    ShuffleBelowTop {
        who: PlayerRef,
        keep: u32,
    },
    /// "Untap up to N [permanents]" (Snap): chosen, not targeted, from every
    /// matching permanent (CR 701.26b).
    UntapUpTo {
        filter: ObjectFilter,
        count: u32,
    },
    /// "[objects] gain [keyword] until end of turn" (layer 6).
    GainKeyword {
        what: ObjectSet,
        keyword: Keyword,
    },
    /// "[objects] gain [keyword]" with no duration: for as long as each
    /// stays on the battlefield (layer 6, CR 611.2a, 613.1f).
    GainKeywordForever {
        what: ObjectSet,
        keyword: Keyword,
    },
    /// "[player] creates an X/X [token], where X is …" (Skyclave Apparition):
    /// one token whose copiable power and toughness are both `size` (CR
    /// 111.4, 707.9b); `token` gives the rest, with 0/0.
    CreateTokenSized {
        token: TokenSpec,
        size: Quantity,
        controller: PlayerRef,
    },
    /// "Sacrifice any number of [permanents]" (Scapeshift; CR 701.21a): the
    /// controller picks any number of them; remembered as `sacrificed`.
    SacrificeAnyNumber(ObjectFilter),
    /// "[objects] attack this turn if able" (CR 508.1d): any player.
    AttackThisTurnIfAble(ObjectSet),
    /// "[objects] attack this combat if able" (Howlsquad Heavy; CR 508.1d).
    AttackThisCombatIfAble(ObjectSet),
    /// "The Ring tempts you" (CR 701.54a, 701.54c): you get The Ring emblem
    /// if you have none, then choose a creature you control as your
    /// Ring-bearer.
    RingTemptsYou,
    /// "[player]'s speed increases by 1" (CR 702.179c-d): from none, it
    /// becomes 1. The inherent speed trigger uses it.
    IncreaseSpeed(PlayerRef),
    /// "[objects] attack [player] this turn if able" (CR 508.1d).
    MustAttack {
        what: ObjectSet,
        player: PlayerRef,
    },
    /// "Monstrosity N" (CR 701.37a): if this isn't monstrous, N +1/+1
    /// counters on it and it becomes monstrous.
    Monstrosity(Quantity),
    /// This permanent gains a designation (renown, CR 702.112a).
    Designate(Designation),
    /// This creature exploited a creature (CR 702.110b): its "when ~
    /// exploits a creature" abilities trigger.
    Exploited,
    /// "If that creature would die this turn, exile it instead" (a
    /// replacement effect lasting the turn, CR 614.1a).
    ExileIfDiesThisTurn(ObjectSet),
    /// "[objects] lose [keyword] until end of turn" (layer 6, CR 613.1f).
    LoseKeyword {
        what: ObjectSet,
        keyword: Keyword,
    },
    /// "[objects] loses all abilities [until end of turn]" (layer 6,
    /// CR 613.1f): `permanent` when no duration is given (CR 611.2a).
    LoseAllAbilities {
        what: ObjectSet,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        permanent: bool,
    },
    /// "[objects] gain \"[ability]\" until end of turn" (layer 6; Rain of Filth).
    GainAbility {
        what: ObjectSet,
        ability: Box<Ability>,
        /// No duration: for as long as the object stays (Urza's Saga's
        /// chapters, CR 611.2a).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        permanent: bool,
    },
    /// "You may have this enter as a copy of [object] on the battlefield,
    /// except ..." (CR 707.9, 614.1c): the instead-effect of a self-replacement.
    EnterAsCopy {
        of: ObjectFilter,
        except: CopyExcept,
        /// "with mana value less than or equal to [amount]", worked out as
        /// it enters (Mockingbird: the mana spent to cast it).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_mana_value: Option<Quantity>,
        /// "As this artifact enters, you may have it become a copy of any
        /// creature on the battlefield until end of turn" (Cursed Mirror):
        /// the copy effect ends in the cleanup step (CR 514.2).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        until_end_of_turn: bool,
        /// "you may have this land enter tapped as a copy of …" (Vesuva):
        /// a copy enters tapped; declining, it enters as itself.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        tapped: bool,
    },
    /// "[objects] become a copy of [object] until end of turn" (Mirage
    /// Mirror, Shifting Woodland; CR 707.2, 611.2a). The copied object may
    /// be a card in a graveyard (its copiable values are the card's).
    BecomeCopy {
        what: ObjectSet,
        of: ObjectSet,
        /// No "until end of turn": the copy effect lasts indefinitely (The
        /// Mycosynth Gardens; CR 611.2a).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        permanent: bool,
        /// "except …" (CR 707.9).
        #[serde(default, skip_serializing_if = "is_default_except")]
        except: CopyExcept,
    },
    /// Myriad (CR 702.116a): for each opponent other than the defending
    /// player (the triggering player), its controller may create a token
    /// copy of the source tapped and attacking that player or a
    /// planeswalker they control; the tokens are remembered as "myriad".
    Myriad,
    /// "Create a token that's a copy of [object], except ..." (CR 707.9, 111.10).
    CreateTokenCopy {
        of: ObjectSet,
        #[serde(default)]
        except: CopyExcept,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remember: Option<String>,
        /// "its controller creates …": who gets the token (default you).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        controller: Option<PlayerRef>,
        /// "create X tokens that are copies of …" (Rionya): how many of
        /// each; one if omitted.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count: Option<Quantity>,
    },
    /// "Copy [spell]. You may choose new targets for the copy" (CR 707.10, 707.10c).
    CopySpell {
        what: ObjectSet,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        new_targets: bool,
        /// How many copies (storm); one if omitted.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count: Option<Quantity>,
        /// Who controls the copies, if not the effect's controller (Chain of Vapor).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        controller: Option<PlayerRef>,
    },
    /// "Copy target instant spell, sorcery spell, activated ability, or
    /// triggered ability" (Return the Favor; CR 707.10): the targeted spell
    /// or ability on the stack (a target ref, so its slot counts as used).
    CopyTarget {
        what: ObjectRef,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        new_targets: bool,
    },
    /// "Until end of turn, you may cast that card" (Ragavan, Silas Renn).
    MayCastThisTurn(ObjectSet),
    /// "You may play those cards this turn" (Jeska's Will) and its kin:
    /// `lands` lets lands among them be played (CR 305.1); `any_mana`
    /// lets mana of any type pay (Mnemonic Betrayal); `while_exiled` keeps
    /// the permission past this turn, while the card stays exiled
    /// (Praetor's Grasp).
    MayPlay {
        what: ObjectSet,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        lands: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        any_mana: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        while_exiled: bool,
        /// "Until the end of your next turn" (Hex Magic).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        until_next_turn: bool,
        /// "Until your next end step" (Rakdos, the Muscle): it ends as the
        /// controller's next end step begins (CR 513.1).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        until_end_step: bool,
        /// "without paying their mana costs" (CR 118.9).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        free: bool,
        /// Only the cards matching ("instant and sorcery spells from among them").
        #[serde(default, skip_serializing_if = "Option::is_none")]
        only: Option<ObjectFilter>,
        /// "whenever you play a land or cast a spell this way, its owner draws
        /// a card" (Apple of Eden).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        owner_draws: bool,
        /// "You may play it until you exile another card with ~" (Unstable
        /// Amulet): it ends when the source exiles another card this way.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        until_another_exiled: bool,
        /// "you may play them if you control a Wizard" (Flameshape): the
        /// permission works only while you control such a permanent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        if_control: Option<ObjectFilter>,
    },
    /// "[cards] gain flashback until end of turn. The flashback cost is equal
    /// to its mana cost" (Snapcaster Mage, Past in Flames; CR 702.34a).
    GainFlashback(ObjectSet),
    /// "You may choose new targets for [spell or ability]" (CR 115.7d;
    /// Deflecting Swat): each target may be kept or changed to a legal one.
    ChangeTargets(ObjectRef),
    /// "Change the target of [spell or ability]" (Misdirection): each target
    /// must change to another legal one if there is one (CR 115.7a).
    ChangeTarget(ObjectRef),
    /// "Copy [object]": a copy of a card, created in the zone the card is in
    /// (CR 707.12), named `remember` for the rest of the effect.
    CopyCard {
        what: ObjectSet,
        remember: String,
    },
    /// "Cast [object] without paying its mana cost" during resolution
    /// (CR 608.2g, 118.9). Usually inside a `May`.
    Cast {
        what: ObjectSet,
        without_paying: bool,
    },
    /// "[who] wins the game" (CR 104.2b).
    WinGame(PlayerRef),
    /// "[who] loses the game" (CR 104.3e).
    LoseGame(PlayerRef),
    /// Implemented by a named Rust function.
    Escape(Escape),
}

/// A modal effect's maximum under a condition.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaxIf {
    pub condition: Condition,
    pub max: u32,
}

/// Who or what receives damage.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Recipient {
    Target(u8),
    Player(PlayerRef),
    Object(ObjectRef),
    /// "each [permanent]" (Blasphemous Act: "deals 13 damage to each creature").
    Each(ObjectFilter),
    /// Each object of a set ("each creature target player controls").
    Set(ObjectSet),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum DiscardSpec {
    /// "discards their hand".
    Hand,
    /// "discards N cards" (the player chooses), optionally "a land card".
    Chosen {
        count: Quantity,
        #[serde(default, skip_serializing_if = "is_default")]
        filter: ObjectFilter,
    },
    /// "discards N cards at random".
    Random(Quantity),
    /// "[Player] reveals their hand. You choose a nonland card from it. That
    /// player discards that card" (Thoughtseize; CR 701.9b).
    YouChoose {
        #[serde(default, skip_serializing_if = "is_default")]
        filter: ObjectFilter,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TakeSpec {
    pub filter: ObjectFilter,
    pub up_to: u32,
    pub to: Destination,
    /// The taken cards, named for the rest of the effect ("If it's a
    /// double-faced card, you may transform it").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remember: Option<String>,
    /// "Put one of them into your hand": exactly `up_to` (or every matching
    /// card, if fewer), not "up to".
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exactly: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum RestOrder {
    /// Back on top in any order.
    TopAnyOrder,
    /// On the bottom in any order.
    BottomAnyOrder,
    /// On the bottom in a random order.
    BottomRandom,
    /// "Put the rest into your graveyard" (Malevolent Rumble). Graveyard
    /// order isn't modelled (CR 404.3, Q64).
    Graveyard,
    /// "Exile the rest" (Plunge into Darkness).
    Exile,
    /// ", then shuffle" (Famished Worldsire): the rest stay in the library,
    /// which is then shuffled (CR 701.24a).
    Shuffle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ZoneName {
    Hand,
    Library,
    Graveyard,
    Battlefield,
    Exile,
    Stack,
    Command,
}

/// What [`Effect::ProtectionFromChosenColor`] gives from the chosen color.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ChosenColorKind {
    /// Protection from it (CR 702.16a).
    #[default]
    Protection,
    /// Hexproof from it (CR 702.11d).
    Hexproof,
    /// Can't be blocked by creatures of that color (CR 509.1b).
    CantBeBlockedBy,
}

/// Where moved cards go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Destination {
    Hand,
    Battlefield,
    /// "Put it onto the battlefield tapped" (CR 110.5b).
    BattlefieldTapped,
    /// "Onto the battlefield tapped and attacking" (CR 508.4): its
    /// controller chooses what it attacks; it was never declared.
    BattlefieldAttacking,
    TopOfLibrary,
    BottomOfLibrary,
    /// "Into its owner's library second from the top" (Chronostutter;
    /// CR 401.7): on top of the library, then under its top card.
    SecondFromTop,
    Graveyard,
    Exile,
    /// Exiled face down (CR 406.3; Beseech the Mirror).
    ExileFaceDown,
    /// "Return it to the command zone" (Hellkite Courser; CR 408).
    CommandZone,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum TokenSpec {
    /// A predefined token (CR 111.10): Treasure, Clue, Food…
    Predefined(String),
    /// A creature token with stated characteristics (CR 111.4: its name is
    /// its subtypes plus "Token" unless `name` says otherwise).
    Creature {
        power: i32,
        toughness: i32,
        /// WUBRG letters; empty = colorless.
        #[serde(default)]
        colors: String,
        subtypes: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        keywords: Vec<Keyword>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        /// Card types besides creature ("artifact creature", CR 111.4).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        types: Vec<String>,
        /// Other abilities the token has (Urza's Saga's Construct).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        abilities: Vec<Ability>,
    },
}

/// Kinds of counters (CR 122) the IR names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum CounterKind {
    #[serde(rename = "+1/+1")]
    PlusOne,
    #[serde(rename = "-1/-1")]
    MinusOne,
    /// Subtracts 1 from toughness only (Shield Sphere; CR 122.1a).
    #[serde(rename = "-0/-1")]
    MinusZeroOne,
    /// Adds 1 to power only (Dwarven Armorer; CR 122.1a).
    #[serde(rename = "+1/+0")]
    PlusOneZero,
    /// Adds 1 to toughness only (Dwarven Armorer; CR 122.1a).
    #[serde(rename = "+0/+1")]
    PlusZeroOne,
    #[serde(rename = "charge")]
    Charge,
    #[serde(rename = "loyalty")]
    Loyalty,
    /// A battle's defense (CR 310.4).
    #[serde(rename = "defense")]
    Defense,
    #[serde(rename = "age")]
    Age,
    #[serde(rename = "luck")]
    Luck,
    #[serde(rename = "wish")]
    Wish,
    #[serde(rename = "chorus")]
    Chorus,
    /// Suspend's counters (CR 702.62a).
    #[serde(rename = "time")]
    Time,
    /// Sagas (CR 714.3).
    #[serde(rename = "lore")]
    Lore,
    /// The One Ring.
    #[serde(rename = "burden")]
    Burden,
    /// Gemstone Mine.
    #[serde(rename = "mining")]
    Mining,
    /// Depletion counters (Sandstone Needle).
    #[serde(rename = "depletion")]
    Depletion,
    // Keyword counters: the permanent has that keyword (CR 122.1b).
    #[serde(rename = "flying")]
    KwFlying,
    #[serde(rename = "first strike")]
    KwFirstStrike,
    #[serde(rename = "double strike")]
    KwDoubleStrike,
    #[serde(rename = "deathtouch")]
    KwDeathtouch,
    #[serde(rename = "haste")]
    KwHaste,
    #[serde(rename = "hexproof")]
    KwHexproof,
    #[serde(rename = "indestructible")]
    KwIndestructible,
    #[serde(rename = "lifelink")]
    KwLifelink,
    #[serde(rename = "menace")]
    KwMenace,
    #[serde(rename = "reach")]
    KwReach,
    #[serde(rename = "trample")]
    KwTrample,
    #[serde(rename = "vigilance")]
    KwVigilance,
    // Counters with no rules of their own (CR 122.1): cards count them.
    #[serde(rename = "quest")]
    Quest,
    #[serde(rename = "hour")]
    Hour,
    #[serde(rename = "growth")]
    Growth,
    #[serde(rename = "verse")]
    Verse,
    #[serde(rename = "slime")]
    Slime,
    #[serde(rename = "credit")]
    Credit,
    #[serde(rename = "film")]
    Film,
    #[serde(rename = "ki")]
    Ki,
    #[serde(rename = "page")]
    Page,
    #[serde(rename = "brick")]
    Brick,
    #[serde(rename = "fuse")]
    Fuse,
    #[serde(rename = "study")]
    Study,
    #[serde(rename = "oil")]
    Oil,
    #[serde(rename = "book")]
    Book,
    #[serde(rename = "spore")]
    Spore,
    #[serde(rename = "storage")]
    Storage,
    #[serde(rename = "soul")]
    Soul,
    #[serde(rename = "bounty")]
    Bounty,
    #[serde(rename = "ice")]
    Ice,
    #[serde(rename = "flood")]
    Flood,
    #[serde(rename = "tide")]
    Tide,
    #[serde(rename = "plan")]
    Plan,
    #[serde(rename = "doom")]
    Doom,
    #[serde(rename = "blood")]
    Blood,
    #[serde(rename = "gem")]
    Gem,
    #[serde(rename = "coin")]
    Coin,
    /// CR 122.1d: a permanent with a stun counter that would become
    /// untapped instead has one removed.
    #[serde(rename = "stun")]
    Stun,
    /// Fading (CR 702.32a).
    #[serde(rename = "fade")]
    Fade,
    /// CR 122.1c: damage to it is prevented, and its destruction by an
    /// effect replaced, by removing one.
    #[serde(rename = "shield")]
    Shield,
    /// CR 122.1h: if a permanent with one would be put into a graveyard
    /// from the battlefield, it's exiled instead.
    #[serde(rename = "finality")]
    Finality,
}

/// A designation a permanent keeps until it leaves the battlefield.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Designation {
    /// CR 702.112b.
    Renowned,
    /// CR 701.37b.
    Monstrous,
}

impl CounterKind {
    /// The keyword a keyword counter gives (CR 122.1b).
    pub fn keyword(self) -> Option<Keyword> {
        Some(match self {
            CounterKind::KwFlying => Keyword::Flying,
            CounterKind::KwFirstStrike => Keyword::FirstStrike,
            CounterKind::KwDoubleStrike => Keyword::DoubleStrike,
            CounterKind::KwDeathtouch => Keyword::Deathtouch,
            CounterKind::KwHaste => Keyword::Haste,
            CounterKind::KwHexproof => Keyword::Hexproof,
            CounterKind::KwIndestructible => Keyword::Indestructible,
            CounterKind::KwLifelink => Keyword::Lifelink,
            CounterKind::KwMenace => Keyword::Menace,
            CounterKind::KwReach => Keyword::Reach,
            CounterKind::KwTrample => Keyword::Trample,
            CounterKind::KwVigilance => Keyword::Vigilance,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ChoiceSpec {
    CardName,
    /// "Choose a nonland card name" (Phyrexian Revoker; CR 201.4a).
    NonlandCardName,
    Color,
    Number {
        min: i64,
        max: i64,
    },
    /// "Pay any amount of life": a number from 0 to the chooser's life
    /// total (CR 119.4, 107.1b).
    LifeAmount,
    /// "a player with the most life or tied for most life" (The Black Gate).
    PlayerMostLife,
    /// An opponent still in the game.
    Opponent,
    /// A creature type (CR 205.3m; Cavern of Souls).
    CreatureType,
    /// A color other than this one (WUBRG letter; Thriving lands).
    ColorOtherThan(String),
    /// Colorless or a color (Giver of Runes); colorless is stored as 5.
    ColorOrColorless,
    /// "Choose a basic land type" (CR 205.3i): stored as an index into
    /// Plains, Island, Swamp, Mountain, Forest.
    BasicLandType,
    /// One of these named options, stored as its index ("your choice of a
    /// Blood token, a Clue token, or a Food token").
    Named(Vec<String>),
}

/// The basic land types in the order [`ChoiceSpec::BasicLandType`] numbers them.
pub const BASIC_LAND_TYPES: [&str; 5] = ["Plains", "Island", "Swamp", "Mountain", "Forest"];

/// Mana produced by an effect (CR 106).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ManaSpec {
    /// Specific symbols, e.g. "{C}{C}" or "{B}{B}{B}".
    Fixed(String),
    /// One of several fixed options ("Add {G} or {U}").
    OneOf(Vec<String>),
    /// N mana in any combination of colors (each chosen separately).
    AnyColor(Quantity),
    /// N mana of any one color.
    AnyOneColor(Quantity),
    /// One mana of any color in your commander's color identity (CR 903.4f).
    CommanderIdentity,
    /// One mana of any of the colors of an object (Chrome Mox's exiled card).
    ColorOf(ObjectRef),
    /// One mana of any type the triggering permanent produced (Kinnan).
    TypeProducedByTrigger,
    /// An amount of {C} ("add an amount of {C} equal to ...").
    Colorless(Quantity),
    /// One mana of any color among [objects] (Mox Amber).
    ColorsAmong(ObjectFilter),
    /// One mana of any color a land an opponent controls could produce
    /// (Fellwar Stone, Exotic Orchard; CR 106.7).
    OpponentLandColors,
    /// One mana of any type a land you control could produce, colorless
    /// included (Reflecting Pool, Horizon of Progress; CR 106.7).
    YourLandTypes,
    /// Fixed symbols added [times] times ("Add {G} for each creature you control").
    Times { mana: String, times: Quantity },
    /// One of several single symbols, [times] times, each chosen separately
    /// ("Add {B} or {G} for each permanent destroyed this way").
    OneOfTimes {
        options: Vec<String>,
        times: Quantity,
    },
    /// "X {G} or X {W}": [times] mana, all of one of these single symbols
    /// (Brigid, Doun's Mind).
    SameOfTimes {
        options: Vec<String>,
        times: Quantity,
    },
    /// One mana of the color chosen as the source entered (Utopia Sprawl).
    ChosenColor(String),
    /// "{U} or one mana of the chosen color" (Thriving lands).
    FixedOrChosenColor { fixed: String, store: String },
    /// One mana of the type its source last noted (Jeweled Amulet).
    NotedType(String),
    /// One mana of each color among [objects] (Bloom Tender's vivid).
    EachColorAmong(ObjectFilter),
    /// "Choose a color. Add an amount of mana of that color equal to your
    /// devotion to that color" (Nykthos; CR 700.5).
    DevotionOfChosen,
    /// "Reveal any number of [filter] cards in your hand. Add [mana] for
    /// each card revealed this way" (Metalworker): one option per number
    /// of cards revealed, from one to all of them (CR 701.20a, 605.1a).
    PerRevealed { mana: String, filter: ObjectFilter },
}

// ---- references, filters, quantities ----------------------------------------

/// A single object an effect refers to.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ObjectRef {
    /// The object the ability is on ("this", "~").
    This,
    /// The object chosen for target slot N.
    Target(u8),
    /// The object from the trigger event ("that card", "that spell").
    Triggering,
    /// An object remembered by name ("the exiled card").
    Remembered(String),
    /// The object or card this is attached to ("enchanted creature", CR 303.4b).
    AttachedTo,
}

/// A set of objects an effect acts on.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ObjectSet {
    One(ObjectRef),
    /// "each creature you control", "all other cards revealed this way".
    All(ObjectFilter),
    /// "each creature target player controls", "all lands that player
    /// controls": the permanents matching `filter` that `who` controls.
    ControlledBy {
        who: PlayerRef,
        filter: ObjectFilter,
    },
    /// "the top N cards of [player]'s library".
    TopOfLibrary {
        owner: PlayerRef,
        count: Quantity,
    },
    /// Cards a player chooses from one of their zones ("a nonland card from your hand").
    ChosenFrom {
        who: PlayerRef,
        zone: ZoneName,
        filter: ObjectFilter,
        count: Quantity,
    },
    /// Every card in a player's zone ("target player's graveyard").
    Zone {
        owner: PlayerRef,
        zone: ZoneName,
    },
}

/// A player an effect refers to.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum PlayerRef {
    /// The ability's controller.
    You,
    /// The player chosen for target slot N.
    Target(u8),
    ControllerOf(ObjectRef),
    OwnerOf(ObjectRef),
    /// The player from the trigger event ("that player").
    Triggering,
    /// The player bound by [`Effect::ForEachPlayer`].
    Each,
    /// A player chosen earlier in the effect (`choose: opponent`, stored under this name).
    Chosen(String),
    /// The opponent promised the spell's gift (CR 702.174a).
    GiftRecipient,
    /// "Defending player": the player the source is attacking, or the
    /// attacked planeswalker's or battle's controller or protector (CR 506.2).
    Defending,
}

/// A relation to the ability's controller, for filters and "each" effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum PlayerRel {
    #[default]
    Any,
    You,
    Opponent,
}

/// What a target slot accepts (CR 115).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetSpec {
    pub what: TargetKind,
    /// "up to N" targets; default exactly 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub up_to: Option<u32>,
    /// A target only if this holds as the spell is cast ("If the gift was
    /// promised, instead … target"; CR 601.2c, 702.174m).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<Condition>,
    /// "two target players": a slot whose target must differ from slot N's
    /// (one "target" instance, CR 601.2c).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub different_from: Option<u8>,
    /// "up to two target cards from a single graveyard" (Unlicensed
    /// Hearse; CR 601.2c): every target of the slot is in one zone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub same_zone: bool,
    /// "that each have a different mana value" (Agadeem's Awakening; CR
    /// 601.2c): no two targets of the slot share a mana value.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub distinct_mana_values: bool,
    /// "X targets": exactly X different targets, X announced first (CR 601.2b-c).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub count_x: bool,
    /// With `up_to`, at least this many ("one or two targets").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_least: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum TargetKind {
    /// "any target" (CR 115.4).
    Any,
    /// A permanent (or card in a zone) matching the filter.
    Object(ObjectFilter),
    /// A spell on the stack matching the filter.
    Spell(ObjectFilter),
    Player(PlayerRel),
    /// An activated or triggered ability on the stack (Stifle; mana
    /// abilities never are, CR 605.3b).
    Ability,
    /// "target activated or triggered ability you control" (Peter Parker's
    /// Camera): an ability on the stack whose controller is related so.
    AbilityControlledBy(PlayerRel),
    /// A spell matching the filter, or an ability on the stack (Deflecting Swat).
    SpellOrAbility(ObjectFilter),
    /// "target spell or [filter] permanent": the filter applies to both
    /// (Sink into Stupor: "spell or nonland permanent an opponent controls").
    SpellOrPermanent(ObjectFilter),
    /// "target player who was dealt combat damage by [this] this turn"
    /// (Hope of Ghirapur).
    PlayerDealtCombatDamageByThis,
    /// "target player or planeswalker" (Lava Spike, Sunscorched Desert).
    PlayerOrPlaneswalker,
    /// "target opponent or planeswalker" (Stensia Banquet): an opponent, or
    /// any planeswalker.
    OpponentOrPlaneswalker,
}

/// Object characteristics a filter can test. All present fields must match.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectFilter {
    /// Only this object.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub this: bool,
    /// "a creature dealt damage by ~ this turn" (Sengir Vampire; CR 120.1).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dealt_damage_by_this: bool,
    /// "target creature that was dealt damage this turn" (Fatal Blow;
    /// CR 120.1): any source dealt it damage this turn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dealt_damage_this_turn: bool,
    /// "creatures that attacked this turn": declared as an attacker this
    /// turn (CR 508.1).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub attacked_this_turn: bool,
    /// "that each share a color with it" (conspire; CR 105.2, 702.78a): shares
    /// a color with the source.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shares_color_with_this: bool,
    /// "that convoked ~": tapped to pay for this spell's convoke (CR 702.51a).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub convoked: bool,
    /// A target owned by the controller of target slot N's target ("target
    /// artifact card in that player's graveyard", Goblin Welder; CR 601.2c).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_controls_target: Option<u8>,
    /// The object the source is attached to ("enchanted creature",
    /// "equipped creature"; CR 303.4b, 301.5a).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub attached: bool,
    /// "target enchanted permanent": one with an Aura attached to it (CR
    /// 303.4b; Venomous Vines), not what the source is attached to.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub enchanted: bool,
    /// "other"/"another": not this object.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub other: bool,
    /// "other" in a spell: not the object chosen for target slot N ("Target
    /// creature you control gets +2/+1 … Each other creature you control
    /// gets +1/+1", Phalanx Tactics; CR 608.2c). A spell can't be among the
    /// objects such a filter scans, so its "other" means the target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_target: Option<u8>,
    /// "other" in a trigger of the creature an Equipment or Aura is attached
    /// to: not the triggering object ("Whenever equipped creature attacks
    /// alone, it gets +1/+1 … for each other creature you control", Sigil
    /// of Valor). The source isn't a creature; "it" is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_triggering: bool,
    /// Any of these card types ("artifact or enchantment").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<String>,
    /// None of these card types ("noncreature").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_types: Vec<String>,
    /// Each of these card types as well ("artifact creature", "land
    /// creatures": CR 205.2a).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also_types: Vec<String>,
    /// "historic": legendary, an artifact, or a Saga (CR 700.6).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub historic: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtypes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_subtypes: Vec<String>,
    /// e.g. "basic", "nonbasic" via `not_supertypes`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supertypes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_supertypes: Vec<String>,
    /// Any of these colors, as WUBRG letters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// "colorless" (CR 105.2c): no colors.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub colorless: bool,
    /// "multicolored" (CR 105.2b): two or more colors.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multicolored: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    pub controller: PlayerRel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone: Option<ZoneName>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<bool>,
    /// "a card with the chosen name".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub named: Option<String>,
    /// Whose card it is ("an opponent's graveyard": cards opponents own).
    #[serde(default, skip_serializing_if = "is_default")]
    pub owner: PlayerRel,
    /// "non[color]": none of these color letters (Snuff Out: "nonblack").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_color: Option<String>,
    /// "with mana value, power, or toughness equal to the chosen number"
    /// (Talion): the source's choice under this name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number_is: Option<String>,
    /// "with the same name as this" ("each card named Rite of Flame", CR 201.2).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub same_name: bool,
    /// "with mana value N or greater" (CR 202.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_mana_value: Option<u32>,
    /// "with mana value N or less" (CR 202.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_mana_value: Option<u32>,
    /// "of the chosen type": a creature type the filter's source chose as
    /// it entered, stored under this name (Cavern of Souls).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen_subtype: Option<String>,
    /// "that aren't of the chosen type": `chosen_subtype` negated
    /// (Kindred Dominance).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_chosen_subtype: bool,
    /// "of the chosen color": the color the filter's source chose as it
    /// entered, stored as `chosen_color` (Heraldic Banner). A flag, not a
    /// store name, to keep the IR small.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chosen_color: bool,
    /// "with power X or less": the X announced for the spell or ability
    /// (CR 107.3a, 601.2b), for its target slots.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub max_power_x: bool,
    /// "with power less than this creature's power" (mentor, CR 702.134a).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub power_less_than_this: bool,
    /// "with power greater than this creature's power" (training, CR 702.149a).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub power_greater_than_this: bool,
    /// "[target creature] that player controls" in a trigger: controlled by
    /// the player the trigger names (the player dealt damage, …).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub controller_triggering: bool,
    /// "[target creature] defending player controls": controlled by the
    /// source attacker's defending player (CR 506.2).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub controller_defending: bool,
    /// "a spell that targets ~" (heroic): a spell on the stack with this
    /// object among its targets (CR 115.1).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub targets_this: bool,
    /// "a spell that targets a permanent you control" (Turn Aside): a
    /// spell on the stack with an object target matching this (CR 115.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub targets_matching: Option<Box<ObjectFilter>>,
    /// "with mana value X or less", as `max_power_x`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub max_mana_value_x: bool,
    /// "with mana value X" (The Mycosynth Gardens): exactly the X announced.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mana_value_x: bool,
    /// "with the chosen name": the card name the filter's source chose as it
    /// entered, stored under this name (Disruptor Flute; CR 201.4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen_name: Option<String>,
    /// "with mana value equal to the chosen number": the number the filter's
    /// source chose as it entered, stored under this name (Sanctum Prelate).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mana_value_chosen: Option<String>,
    /// "with mana value equal to [amount]", worked out as the effect
    /// resolves (Aether Vial: the charge counters on it). Only a choice made
    /// by an effect can test it; elsewhere nothing matches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mana_value_is: Option<Box<Quantity>>,
    /// "a double-faced card" (CR 712.1).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub double_faced: bool,
    /// "your commander": a card designated a commander (CR 903.3, 903.3d),
    /// with `owner` saying whose.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub commander: bool,
    /// "attached to [this]" (Kellan: "each Aura and Equipment attached to"
    /// it; CR 301.5, 303.4).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub attached_to_this: bool,
    /// "an Aura card that could enchant it" (Auratouched Mage): an Aura
    /// that could legally be attached to this object (CR 303.4).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub could_enchant_this: bool,
    /// "[permanent] that entered this turn" (Ocelot Pride).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub entered_this_turn: bool,
    /// "your Ring-bearer": on the battlefield under your control with the
    /// Ring-bearer designation (CR 701.54e).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ring_bearer: bool,
    /// "with [one of these keywords]" ("with flash or haste", Shadow the
    /// Hedgehog). In a leaves-the-battlefield trigger, the card's printed
    /// keywords.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub with_keyword: Vec<Keyword>,
    /// "without [keyword]" ("a creature without flanking", CR 702.25a).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub without_keyword: Vec<Keyword>,
    /// "unpaired" (CR 702.95b).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unpaired: bool,
    /// "this creature and the creature it's paired with", while it is paired
    /// (CR 702.95b; Tandem Lookout).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paired_with_this: bool,
    /// "the rest": not among the objects remembered under this name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_remembered: Option<String>,
    /// "from among those cards": among the objects remembered under this
    /// name (Ripples of Undeath).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remembered: Option<String>,
    /// "that shares a card type with it": shares a card type with those
    /// noted under this name by [`Effect::RememberCardTypes`] (CR 205.2a).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_type_in: Option<String>,
    /// "a spell (or ability) with a single target" (Misdirection; CR 115.10a).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub single_target: bool,
    /// Any of these filters matches as well as the rest ("an artifact,
    /// enchantment, or token": bargain, CR 702.166a).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub any_of: Vec<ObjectFilter>,
    /// "except during its controller's turn" (Defense Grid): a spell matches
    /// only while its caster isn't the active player.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_on_controllers_turn: bool,
    /// "with mana cost {0} or {1}" (Urza's Saga): the printed mana cost is
    /// one of these; a card without a mana cost matches none (CR 202.1b).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mana_cost_in: Vec<String>,
    /// "with power N or less" (CR 208.1; Imperial Recruiter).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_power: Option<i32>,
    /// "with power greater than its base power" (Kutzil; CR 208.4).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub power_above_base: bool,
    /// "with power N or greater" (CR 208.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_power: Option<i32>,
    /// "with the least toughness or tied for least toughness among creatures
    /// you control" (bolster, CR 701.39a).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub least_toughness: bool,
    /// "tapped" / "untapped" (CR 110.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tapped: Option<bool>,
    /// "attacking or blocking" (CR 506.4).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub attacking_or_blocking: bool,
    /// "with toughness N or less" (CR 208.1; Recruiter of the Guard).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_toughness: Option<i32>,
    /// "with toughness N or greater" (CR 208.1; Gallant Strike).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_toughness: Option<i32>,
    /// "attacking creatures" (CR 506.4).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub attacking: bool,
    /// "target blocking creature" (CR 506.4, 509.1g).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub blocking: bool,
    /// "unblocked attacking creature" (CR 509.1h): attacking, after blockers
    /// were declared, with none blocking it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unblocked: bool,
    /// "creature it's blocking" (Tinder Wall): blocked by the filter's
    /// source, or by it as it last existed this combat (CR 113.7a, 608.2h).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub blocked_by_this: bool,
    /// "that don't have the same name as this" (Marvin, Murderous Mimic).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub different_name: bool,
    /// "with a +1/+1 counter on it" (Agatha's Soul Cauldron).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub with_counter: Option<CounterKind>,
    /// "with a mana ability" (Moonsilver Key; CR 605.1a).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub with_mana_ability: bool,
}

/// Numbers (CR 107.1).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Quantity {
    Fixed(i64),
    Expr(QuantityExpr),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum QuantityExpr {
    /// The announced X (CR 107.3).
    X,
    /// "The number of colors in your commanders' color identity" (War
    /// Room; CR 903.4): 0 without a commander.
    CommanderIdentityColors,
    PowerOf(ObjectRef),
    /// An object's toughness (last known information once it's gone, CR 608.2h).
    ToughnessOf(ObjectRef),
    ManaValueOf(ObjectRef),
    /// The number of objects matching a filter.
    Count(ObjectFilter),
    /// The number of different names among permanents matching a filter
    /// ("lands with different names", Field of the Dead; CR 201.2).
    DistinctNames(ObjectFilter),
    /// Devotion to a color (CR 700.5).
    Devotion(String),
    CardsInLibrary(PlayerRef),
    /// Opponents dealt combat damage this turn (Tymna).
    OpponentsDealtCombatDamageThisTurn,
    /// How many times the source's squad cost was paid (CR 702.157a).
    SquadPaid,
    /// How many times the source was kicked ("for each time it was
    /// kicked", multikicker; CR 702.33c-d).
    TimesKicked,
    /// The most cards a player discarded this way (Windfall).
    MostDiscardedThisWay,
    /// A remembered value ("for each permanent destroyed this way": the
    /// `destroyed` count a destroy effect records).
    Var(String),
    /// How many objects are remembered under a name ("draw that many").
    NumberRemembered(String),
    /// How many cards linked to this source under a name are still in exile
    /// ("cards exiled with Asmodeus", CR 607.2a).
    LinkedInExile(String),
    Plus(Box<Quantity>, i64),
    /// A quantity times a number ("4 life for each creature you control").
    Times(Box<Quantity>, i64),
    /// The number of counters of a kind on an object.
    CountersOn {
        what: ObjectRef,
        counter: CounterKind,
    },
    /// "That much": the amount from the trigger event (life gained or lost).
    TriggeringAmount,
    /// Opponents its controller attacked with a creature this combat (melee,
    /// CR 702.121a; a planeswalker's controller counts, CR 506.2).
    OpponentsAttackedThisCombat,
    /// The number of creatures blocking the triggering creature, else the
    /// source (rampage, CR 702.23a).
    BlockingThis,
    /// Permanents of any of these card types the controller has sacrificed
    /// this turn, apart from those sacrificed to pay for this spell ("each
    /// other artifact or creature you've sacrificed this turn", Dargo).
    SacrificedThisTurn(Vec<String>),
    /// Creatures matching the filter that died this turn, as they last
    /// existed on the battlefield (morbid; CR 700.4). `controller` in the
    /// filter is who controlled each as it died.
    CreaturesDiedThisTurn(ObjectFilter),
    /// Spells [players] cast this turn, of a color if given (Veil of Summer).
    SpellsCastThisTurn {
        by: PlayerRel,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
        /// Only spells of these card types ("instant and sorcery spells").
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        types: Vec<String>,
    },
    /// The most spells any one opponent cast this turn (Mindbreak Trap).
    MostSpellsCastByAnOpponent,
    /// Half of an amount, rounded up (Peer into the Abyss).
    HalfRoundedUp(Box<Quantity>),
    /// "half X, rounded down" (Wan Shi Tong).
    HalfRoundedDown(Box<Quantity>),
    /// A player's life total.
    LifeOf(PlayerRef),
    /// The number of cards in a player's hand (Jeska's Will).
    CardsInHand(PlayerRef),
    /// The number of card types among cards in a player's graveyard
    /// (delirium; CR 205.2a).
    CardTypesInGraveyard(PlayerRef),
    /// The number of graveyards with N or more cards in them (The Master of
    /// Lake-town; one graveyard per player in the game, CR 404.1).
    GraveyardsWithAtLeast(u32),
    /// The number of card types among [objects] ("for each card type among
    /// cards discarded this way", Kefka; CR 205.2a).
    CardTypesAmong(Box<ObjectSet>),
    /// The mana value of the top card of a player's library (Ad Nauseam).
    TopOfLibraryManaValue(PlayerRef),
    /// "the number of [objects] [player] controls" (Carpet of Flowers: Islands
    /// target opponent controls).
    CountOf {
        filter: ObjectFilter,
        controller: PlayerRef,
    },
    /// The negation of a quantity ("-X/-X").
    Neg(Box<Quantity>),
    /// The sum of quantities ("X is the difference": a sum with a `neg`).
    Sum(Vec<Quantity>),
    /// `then` if `value` is at least `at_least`, otherwise `otherwise`
    /// ("If X is 6 or more, ... twice X ... instead", Shatterskull Smashing).
    IfAtLeast {
        value: Box<Quantity>,
        at_least: i64,
        then: Box<Quantity>,
        otherwise: Box<Quantity>,
    },
    /// The number of opponents still in the game (bond lands: "two or more
    /// opponents"; CR 102.2).
    Opponents,
    /// The total mana spent to cast a spell (CR 601.2h; Vexing Bauble: "if
    /// no mana was spent to cast it").
    ManaSpentToCast(ObjectRef),
    /// The greatest power among creatures matching, leaving one object out
    /// ("greater than each other creature's power", Selvala; CR 208.1).
    GreatestPower {
        filter: ObjectFilter,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        except: Option<ObjectRef>,
    },
    /// The number of colors of an object (CR 105.2; Crystal: "the number of
    /// colors that spell is").
    ColorsOf(ObjectRef),
    /// "for each color among [objects]" (Chromatic Orrery): the distinct
    /// colors of the permanents that match (CR 105.2).
    ColorsAmong(ObjectFilter),
    /// The number of creatures in a player's party, 0 to 4 (CR 700.8a–b).
    PartySize(PlayerRef),
    /// "the amount of life you lost this turn": every loss, whatever life
    /// was gained (CR 119.3).
    LifeLostThisTurn(PlayerRef),
    /// How many of your opponents lost life this turn ("if an opponent lost
    /// life this turn"; CR 119.3).
    OpponentsLostLifeThisTurn,
    /// `then` if this spell targets [filter] in slot `target`, else 0
    /// (Bouncer's Beatdown: "costs {2} less to cast if it targets a black
    /// permanent"; CR 601.2f). Before the target is chosen, it counts if
    /// some legal target matches.
    IfTargets {
        target: u8,
        filter: ObjectFilter,
        then: Box<Quantity>,
    },
    /// How much mana of one type was spent to cast it ("if {R}{R} was spent
    /// to cast it", Vibrance; CR 601.2h, 400.7d): `mana` is one symbol.
    ManaSpentOf {
        what: ObjectRef,
        mana: String,
    },
    /// The number of colors of mana spent to cast it (sunburst, converge;
    /// CR 702.44a, 601.2h).
    ColorsSpentToCast(ObjectRef),
    /// "The number of basic land types among lands you control" (domain;
    /// CR 207.2c, 205.3i).
    Domain,
    /// "each creature that attacked this turn": creatures declared as
    /// attackers by any player this turn (CR 508.1).
    CreaturesAttackedThisTurn,
}

/// A part of a turn, for "cast this spell only during …" (CR 601.3, 500.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum TurnWindow {
    /// The whole turn ("during an opponent's turn").
    Turn,
    Upkeep,
    End,
    /// The combat phase (CR 506.1).
    Combat,
    DeclareAttackers,
    DeclareBlockers,
    /// "During combat before blockers are declared": the beginning of
    /// combat and declare attackers steps (CR 507, 508).
    CombatBeforeBlockers,
    /// "During combat after blockers are declared": the declare blockers
    /// step through the end of combat step (CR 509-511).
    CombatAfterBlockers,
    /// "After combat": the postcombat main phase and the ending phase.
    AfterCombat,
    /// "Before attackers are declared": the turn before its first combat's
    /// declare attackers step (CR 508.1).
    BeforeAttackers,
}

/// Conditions (intervening ifs, "if you control …").
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Condition {
    /// "Cast this spell only during [window] [on whose turn]" (CR 601.3);
    /// `attacked_you`: "and only if you've been attacked this step" (Defiant
    /// Stand: a creature attacks you, CR 508.1b).
    Window {
        window: TurnWindow,
        #[serde(default, skip_serializing_if = "is_default")]
        whose: PlayerRel,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        attacked_you: bool,
    },
    /// "[player] is an opponent" of the ability's controller (Snort's
    /// "each opponent who discarded their hand this way").
    PlayerIsOpponent(PlayerRef),
    /// The two players are different players ("each other opponent": not
    /// the one the trigger is about; Grenzo's Ruffians).
    PlayersDiffer(PlayerRef, PlayerRef),
    /// "Whenever [event] while [condition]": part of the trigger event,
    /// checked only as it happens, not again on resolution as an
    /// intervening "if" is (CR 603.4; Moonshadow).
    WhileTriggered(Box<Condition>),
    YourTurn,
    /// "Activate only during your upkeep" (Icatian Moneychanger; CR 602.5b,
    /// 503.1).
    YourUpkeep,
    /// "Activate only during your turn, before attackers are declared"
    /// (Stern Marshal; CR 602.5b, 508.1): your turn, before its first
    /// combat's declare attackers step.
    YourTurnBeforeAttackers,
    /// "If this permanent came under your control since the beginning of
    /// your last upkeep" (echo, CR 702.30a).
    CameUnderControlSinceLastUpkeep,
    /// "A player has N or less life" (any player still in the game).
    AnyPlayerLifeAtMost(i64),
    /// "an opponent controls more [objects] than you" (Land Tax, Knight of
    /// the White Orchid): some opponent still in the game controls more
    /// permanents matching the filter than you do.
    OpponentControlsMore(ObjectFilter),
    /// "if you're the monarch" (CR 725).
    YouAreMonarch,
    /// "if it's the first combat phase of the turn" (Raph & Leo; CR 500.8).
    FirstCombatPhase,
    /// "If you control a commander" (CR 903.3d).
    ControlCommander,
    /// "if this is tapped".
    ThisTapped,
    /// "if this is the second time this ability has resolved this turn"
    /// (Nissa, Resurgent Animist): this resolution counts.
    ResolvedThisTurn(u32),
    /// "if ~ is in the command zone or on the battlefield" (eminence,
    /// Inalla): such a triggered ability also works from the command zone.
    ThisInCommandZoneOrOnBattlefield,
    /// A triggered ability whose effect returns this card "from your
    /// graveyard" (Vivi's Persistence) works only while the card is in its
    /// owner's graveyard (CR 113.6m). The effect's wording carries it, so
    /// it renders as no "if" clause.
    ThisInGraveyard,
    /// "If ~ is still on the battlefield" (Auratouched Mage).
    ThisOnBattlefield,
    /// "If you have the city's blessing" (CR 702.131c).
    CitysBlessing,
    /// The Ring has tempted you N or more times (CR 701.54c).
    RingTemptedAtLeast(u32),
    /// The ability's controller has max speed: their speed is 4 (CR
    /// 702.179e; "max speed — [ability]", CR 702.178a).
    MaxSpeed,
    /// "If you gained life this turn" (Ocelot Pride; CR 119.3).
    GainedLifeThisTurn,
    /// The option this object chose under `store` as it entered is one of
    /// `indices` (Greymond: "each of the chosen abilities"; CR 614.12).
    ChoiceIn {
        store: String,
        indices: Vec<i64>,
    },
    /// "Activate only during combat" (the combat phase, CR 506.1).
    InCombat,
    /// "if this creature is attacking" (declared as an attacker, CR 508.1).
    ThisAttacking,
    /// left ≥ right.
    AtLeast(Quantity, Quantity),
    /// "if you haven't added mana with this ability this turn" (Carpet of Flowers).
    UnusedThisTurn,
    /// "If you attacked this turn" (raid): its controller attacked with one
    /// or more creatures this turn (CR 207.2c, 508.1).
    YouAttackedThisTurn,
    /// "if you attacked with two or more creatures this turn" (Minas
    /// Tirith; CR 508.1).
    AttackedWithAtLeast(u32),
    /// "if you created a token this turn" (Idol of Oblivion; CR 111.1).
    CreatedTokenThisTurn,
    /// "As long as this is attached to a creature" (The Reality Chip).
    ThisAttached,
    /// "if ... this one [is] unpaired" (soulbond, CR 702.95a).
    ThisUnpaired,
    /// "As long as this Class is level N or greater" (CR 716.2a; a
    /// permanent without a level is level 1, CR 716.2d).
    ClassLevelAtLeast(u32),
    /// A station symbol "{N+}": as long as this permanent has N or more
    /// charge counters on it (CR 721.2a).
    Station(u32),
    /// "if this permanent is attached to a creature you control" (Springheart
    /// Nantuko): what it's attached to matches.
    AttachedToMatches(ObjectFilter),
    /// It's the turn of the controller of what this is attached to ("at the
    /// beginning of the upkeep of enchanted creature's controller", Dance of
    /// the Dead).
    ActivePlayerControlsAttached,
    /// "Do this only once each turn": this ability hasn't done it this turn
    /// (see [`Effect::MarkDoneThisTurn`]).
    NotDoneThisTurn,
    /// "if it's the first time that creature has become tapped this turn"
    /// (Captain America): the triggering object became tapped once this turn.
    TriggeringFirstTappedThisTurn,
    /// "If this spell was kicked" (CR 702.33d).
    Kicked,
    /// "If this spell's awaken cost was paid" (CR 702.113a).
    Awakened,
    /// "Activate only if ~ entered this turn" (Mirrex).
    ThisEnteredThisTurn,
    /// "If an opponent was dealt damage this turn" (bloodthirst, CR 702.54a).
    OpponentDealtDamageThisTurn,
    /// This permanent is face down (CR 708).
    FaceDown,
    /// "If this spell was bargained" (CR 702.166b).
    Bargained,
    /// "If the gift was promised" (CR 702.174k).
    GiftPromised,
    /// "If this spell was cast from a graveyard" (Sevinne's Reclamation).
    CastFromGraveyard,
    /// "if its evoke cost was paid" (CR 702.74a).
    Evoked,
    /// "~ escapes with …", "unless it escaped": this permanent was a spell
    /// cast with escape (CR 702.138c-d).
    Escaped,
    /// "if you cast it": this permanent entered as a resolving spell its
    /// controller cast (The One Ring; CR 601.2, 608.3).
    WasCast,
    /// "If you cast it any time a sorcery couldn't have been cast"
    /// (Necromancy; CR 307.1): recorded for cards with
    /// [`Keyword::MayCastAsThoughFlash`].
    CastWhenSorceryCouldnt,
    /// "If both targets are still legal as this ability resolves" (Goblin
    /// Welder): each of the first N target slots still has its target
    /// (CR 608.2b).
    TargetsLegal(u8),
    /// "if it's [filter]": the object in a target slot (Pyroblast: "if it's blue").
    TargetMatches {
        target: u8,
        filter: ObjectFilter,
    },
    /// "If it's a [filter]": an object remembered earlier in the effect, or
    /// any of them ("If a land card was milled this way"; Essence Flux).
    RememberedMatches {
        name: String,
        filter: ObjectFilter,
    },
    /// "If [the top card of who's library] is a [filter] card".
    TopOfLibraryMatches {
        who: PlayerRef,
        filter: ObjectFilter,
    },
    /// "If you do" bookkeeping is in [`Effect::IfDoes`], not here.
    Not(Box<Condition>),
    /// Any of these holds ("… and/or …"; evolve, CR 702.100a).
    AnyOf(Vec<Condition>),
    /// This permanent has the designation (CR 702.112b, 701.37b).
    Designated(Designation),
    /// "a player cast N or more spells last turn" (werewolves); "no spells
    /// were cast last turn" is its negation with N = 1.
    SpellsCastLastTurn(u32),
    /// "If it's a [filter]": the triggering object (Emiel: "If it's a Unicorn").
    TriggeringMatches(ObjectFilter),
    /// "the player with the most life or tied for most life" is the
    /// triggering player (dethrone, CR 702.105a).
    TriggeringPlayerMostLife,
    /// "if it's [the triggering player]'s turn" (Tataru Taru: "if it
    /// isn't that player's turn").
    TriggeringPlayersTurn,
    /// Every condition holds ("if an opponent controls a Forest and you
    /// control an Island", Submerge).
    All(Vec<Condition>),
    /// "it's your first, second, or third turn of the game": it's your turn
    /// and you've begun at most N turns (Starting Town; CR 500.1).
    YourTurnNumberAtMost(u32),
    /// "if it had no [counters] on it": this object, as it last existed
    /// (CR 603.10a, 702.79a, 702.93a).
    HadNoCounters(CounterKind),
    /// "if it had counters on it": the triggering object (else this one)
    /// has, or had as it last existed, a counter of any kind (CR 603.10a).
    ItHadCounters,
}

/// Parts of a cost (CR 118).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum CostPart {
    /// Mana symbols, e.g. "{2}{U}".
    Mana(String),
    /// {T} (CR 107.5).
    Tap,
    /// {Q} (CR 107.6).
    Untap,
    /// "Exert ~": it won't untap during its controller's next untap step
    /// (CR 701.43a).
    Exert,
    /// A loyalty cost: put (+N) or remove (−N) loyalty counters (CR 606.4).
    Loyalty(i32),
    /// A "−X" loyalty cost: remove X loyalty counters, X chosen as it's
    /// activated (CR 606.4, 107.3a).
    LoyaltyX,
    PayLife(Quantity),
    Sacrifice(ObjectSet),
    /// "Sacrifice three artifact tokens with different names" (Transmutation
    /// Font): `count` permanents you control matching `what`, no two with
    /// the same name (CR 201.2).
    SacrificeDifferentNames {
        what: ObjectFilter,
        count: u32,
    },
    Discard(DiscardSpec),
    /// Exile a card from your hand matching the filter ("exile a blue card from your hand").
    ExileFromHand(ObjectFilter),
    /// Exile N other cards from your hand matching the filter ("exile two
    /// blue cards from your hand", Commandeer).
    ExileCardsFromHand {
        what: ObjectFilter,
        count: u32,
    },
    /// Tap N untapped [objects] you control ("Tap an untapped creature you
    /// control", Springleaf Drum). Summoning sickness doesn't apply: they
    /// aren't paying their own {T} (CR 302.6).
    TapUntapped {
        what: ObjectFilter,
        #[serde(default = "one")]
        count: u32,
    },
    /// "Tap any number of other untapped creatures you control with total
    /// power N or greater" (crew, CR 702.122a).
    TapPower(u32),
    /// "Put [N] [counter] counters on this" (Devoted Druid; CR 118.3).
    PutCounters {
        counter: CounterKind,
        amount: u32,
    },
    /// "Exile a [filter] card with mana value X from your hand": the spell's
    /// X is the exiled card's mana value (Disrupting Shoal; CR 107.3).
    ExileFromHandForX(ObjectFilter),
    /// Pay energy: "{E}{E}" (CR 107.14, 122.1).
    PayEnergy(Quantity),
    /// "have each other player gain N life" (Reverent Silence's
    /// alternative cost, CR 118.9): always payable.
    OthersGainLife(Quantity),
    /// Craft (CR 702.167a): exile this permanent and [materials] from among
    /// permanents you control and/or cards in your graveyard (CR 702.167b),
    /// between `min` and `max` of them. They're remembered as "crafted" and
    /// this card as "craft_self".
    Craft {
        materials: ObjectFilter,
        min: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<u32>,
    },
    /// Exile N other cards from your graveyard (escape); "exile a creature
    /// card from your graveyard" (Makeshift Mauler) has a `filter`.
    ExileFromGraveyard {
        count: u32,
        other: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<ObjectFilter>,
    },
    /// Exile an object (e.g. "Exile a creature you control"); `remember` names it for the effect.
    Exile {
        what: ObjectFilter,
        remember: String,
    },
    /// Remove N counters of a kind from this object (CR 122).
    RemoveCounters {
        counter: CounterKind,
        amount: u32,
    },
    /// "Remove X storage counters from ~" / "remove any number of storage
    /// counters from ~" (Calciform Pools, Fountain of Cho): X is announced
    /// with the ability and can't exceed the counters on it (CR 107.3a,
    /// 602.2b, 118.3).
    RemoveXCounters {
        counter: CounterKind,
        /// Written "any number of" rather than "X".
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        any_number: bool,
    },
    /// "Remove three counters from among creatures you control" (Tayam;
    /// CR 118.3): any kinds, from any of them, one at a time.
    RemoveCountersAmong {
        filter: ObjectFilter,
        amount: u32,
    },
    /// "Tap enchanted creature" (Nature's Chosen): tap the permanent this
    /// is attached to (not its own {T}, so summoning sickness doesn't
    /// matter, CR 302.6).
    TapAttached,
    /// "Blight N": put N -1/-1 counters on a creature you control (CR
    /// 701.68a); impossible without a creature (701.68b).
    Blight(u32),
    /// A mana cost paid `times` times (cumulative upkeep, CR 702.24a).
    ManaRepeated {
        mana: String,
        times: Quantity,
    },
    /// "Return N [permanents] you control to their owner's hand" (Daze).
    ReturnToHand {
        what: ObjectFilter,
        count: u32,
    },
    /// "Exile this card from your graveyard" (an ability that works from the
    /// graveyard, CR 113.6m).
    ExileSelf,
}

impl Effect {
    /// Calls `f` on this effect and every nested effect, depth first.
    pub fn walk(&self, f: &mut impl FnMut(&Effect)) {
        f(self);
        for c in children(self) {
            c.walk(f);
        }
    }
}

impl CardIr {
    /// Structural checks: target indices refer to declared slots.
    pub fn validate(&self) -> Result<(), String> {
        for (fi, face) in self.faces.iter().enumerate() {
            for (ai, a) in face.abilities.iter().enumerate() {
                let (targets, effect) = match a {
                    Ability::Spell(s) => (s.targets.len(), Some(&s.effect)),
                    Ability::Activated(x) => (x.targets.len(), Some(&x.effect)),
                    Ability::Triggered(t) => (t.targets.len(), Some(&t.effect)),
                    _ => (0, None),
                };
                if let Some(e) = effect {
                    let max = max_target_ref(e);
                    if let Some(m) = max
                        && usize::from(m) >= targets
                    {
                        return Err(format!(
                            "face {fi} ability {ai}: refers to target {m} but declares {targets} target slot(s)"
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    /// Escape hatches used by this card (function names).
    pub fn escapes(&self) -> Vec<String> {
        let mut out = Vec::new();
        for face in &self.faces {
            for a in &face.abilities {
                match a {
                    Ability::Escape(e) => out.push(e.function.clone()),
                    Ability::Spell(s) => collect_escapes(&s.effect, &mut out),
                    Ability::Activated(x) => collect_escapes(&x.effect, &mut out),
                    Ability::Triggered(t) => collect_escapes(&t.effect, &mut out),
                    Ability::Replacement(r) => collect_escapes(&r.instead, &mut out),
                    Ability::OpeningHand(o) => collect_escapes(&o.effect, &mut out),
                    Ability::Keyword(_) | Ability::Static(_) | Ability::AsEnters { .. } => {}
                }
            }
        }
        out
    }
}

/// "[permanent] connives" (CR 701.50a): its controller draws a card, then
/// discards a card; if a nonland card was discarded this way, a +1/+1
/// counter on the conniving permanent.
/// "Reveal ~ and shuffle it into its owner's library instead" (Darksteel
/// Colossus; CR 614.1a, 701.24a), the `instead` of a self graveyard
/// replacement. The engine applies it as the card moves.
#[must_use]
pub fn shuffle_into_library_instead() -> Effect {
    let it = || ObjectSet::One(ObjectRef::Triggering);
    Effect::Seq(vec![
        Effect::Reveal(it()),
        Effect::Move {
            what: it(),
            to: Destination::TopOfLibrary,
            under_owners: false,
        },
        Effect::Shuffle(PlayerRef::OwnerOf(ObjectRef::Triggering)),
    ])
}

/// "[who] shuffles their graveyard into their library" (CR 701.24a): the
/// whole graveyard goes into that library, which is then shuffled.
#[must_use]
pub fn shuffle_graveyard_into_library(who: PlayerRef) -> Effect {
    Effect::Seq(vec![
        Effect::Move {
            what: ObjectSet::Zone {
                owner: who.clone(),
                zone: ZoneName::Graveyard,
            },
            to: Destination::TopOfLibrary,
            under_owners: false,
        },
        Effect::Shuffle(who),
    ])
}

/// "Shuffle it into its owner's library" (Worldspine Wurm's trigger, from
/// the graveyard; CR 701.24a). A new object by then isn't moved (CR 400.7).
#[must_use]
pub fn shuffle_this_into_library() -> Effect {
    Effect::Seq(vec![
        Effect::Move {
            what: ObjectSet::One(ObjectRef::This),
            to: Destination::TopOfLibrary,
            under_owners: false,
        },
        Effect::Shuffle(PlayerRef::OwnerOf(ObjectRef::This)),
    ])
}

pub fn connive(what: ObjectRef) -> Effect {
    let who = match what {
        ObjectRef::This => PlayerRef::You,
        ref o => PlayerRef::ControllerOf(o.clone()),
    };
    Effect::Seq(vec![
        Effect::Draw {
            who: who.clone(),
            amount: Quantity::Fixed(1),
        },
        Effect::Discard {
            who,
            what: DiscardSpec::Chosen {
                count: Quantity::Fixed(1),
                filter: ObjectFilter::default(),
            },
        },
        Effect::If {
            condition: Condition::RememberedMatches {
                name: "discarded".into(),
                filter: ObjectFilter {
                    not_types: vec!["land".into()],
                    ..ObjectFilter::default()
                },
            },
            then: Box::new(Effect::PutCounters {
                what: ObjectSet::One(what),
                counter: CounterKind::PlusOne,
                amount: Quantity::Fixed(1),
            }),
            otherwise: None,
        },
    ])
}

/// The permanent a [`connive`] sequence is about.
pub fn connive_subject(e: &Effect) -> Option<&ObjectRef> {
    let Effect::Seq(v) = e else { return None };
    let Some(Effect::If { then, .. }) = v.get(2) else {
        return None;
    };
    let Effect::PutCounters {
        what: ObjectSet::One(o),
        ..
    } = &**then
    else {
        return None;
    };
    (*e == connive(o.clone())).then_some(o)
}

fn children(e: &Effect) -> Vec<&Effect> {
    match e {
        Effect::Seq(v) => v.iter().collect(),
        Effect::Modal { modes, .. } => modes.iter().collect(),
        Effect::May(x)
        | Effect::Unless { effect: x, .. }
        | Effect::ForEachPlayer { effect: x, .. }
        | Effect::ForEachObject { effect: x, .. }
        | Effect::WhileSourceTapped { effect: x, .. }
        | Effect::WithX { effect: x, .. }
        | Effect::AsPlayer { effect: x, .. }
        | Effect::Delayed { effect: x, .. } => vec![x],
        Effect::FlipCoin { won, lost } => vec![won, lost],
        Effect::IfDoes {
            action,
            then,
            otherwise,
            ..
        } => {
            let mut v: Vec<&Effect> = vec![action, then];
            v.extend(otherwise.as_deref());
            v
        }
        Effect::If {
            then, otherwise, ..
        } => {
            let mut v: Vec<&Effect> = vec![then];
            v.extend(otherwise.as_deref());
            v
        }
        Effect::ExchangeControl { otherwise, .. } => otherwise.as_deref().into_iter().collect(),
        Effect::ExtraTurn { at_end, .. } => at_end.as_deref().into_iter().collect(),
        Effect::Repeat(x) | Effect::AnyNumberOfTimes(x) => vec![x],
        _ => Vec::new(),
    }
}

fn collect_escapes(e: &Effect, out: &mut Vec<String>) {
    if let Effect::Escape(x) = e {
        out.push(x.function.clone());
    }
    for c in children(e) {
        collect_escapes(c, out);
    }
}

fn max_target_ref(e: &Effect) -> Option<u8> {
    let own = match e {
        Effect::DealDamage {
            to: Recipient::Target(n),
            ..
        } => Some(*n),
        Effect::Destroy(ObjectSet::One(ObjectRef::Target(n)))
        | Effect::Counter(ObjectSet::One(ObjectRef::Target(n)))
        | Effect::Tap(ObjectSet::One(ObjectRef::Target(n)))
        | Effect::Untap(ObjectSet::One(ObjectRef::Target(n)))
        | Effect::TapOrUntap(ObjectSet::One(ObjectRef::Target(n))) => Some(*n),
        Effect::Exile {
            what: ObjectSet::One(ObjectRef::Target(n)),
            ..
        } => Some(*n),
        Effect::GainLife {
            who: PlayerRef::ControllerOf(ObjectRef::Target(n)) | PlayerRef::Target(n),
            ..
        } => Some(*n),
        Effect::ExchangeControl { a, b, .. } => [a, b]
            .into_iter()
            .filter_map(|r| match r {
                ObjectRef::Target(n) => Some(*n),
                _ => None,
            })
            .max(),
        _ => None,
    };
    children(e)
        .into_iter()
        .filter_map(max_target_ref)
        .chain(own)
        .max()
}

fn one() -> u32 {
    1
}
