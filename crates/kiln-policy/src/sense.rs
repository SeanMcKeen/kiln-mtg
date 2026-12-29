//! Option sense: which options of a decision a competent player wouldn't
//! take, and why. Shared by greedy (which scores what's left) and search
//! (which only explores what's left), so neither spends a turn on a
//! pointless or self-harming play. It never removes every option: when all
//! are judged follies, all stay.
//!
//! Most checks read the rules text (the IR): what an effect does to the
//! objects it targets, whether a spell only protects or only makes mana, a
//! counterspell's target. One needs a look ahead: whether an activated
//! ability or an instant or sorcery would change anything at all (an untap
//! ability on an untapped Monolith, Dramatic Reversal with nothing tapped, a
//! Scepter with nothing imprinted). That dry run plays the option out on a
//! copy of the game consistent with what the player knows
//! ([`PlayerView::determinize`]), resolves it with everyone passing, and
//! compares [`Game::effect_digest`] before and after.

use kiln_engine::CardDef;
use kiln_engine::ir::{self, Effect, PlayerRuleKind, TargetKind, TargetSpec, Trigger};
use kiln_engine::{Action, DecisionKind, Game, PendingDecision, PlayerView, Step, Target};
use kiln_types::CardType;
use kiln_types::{ObjectId, PlayerId};

use crate::{GreedyPolicy, Policy};

/// Why an option is a folly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Folly {
    /// A harmful effect aimed at the player's own permanent, spell or self.
    SelfHarm,
    /// A helpful effect aimed at an opponent's.
    HelpsOpponent,
    /// Resolving it would change nothing (the dry run).
    NoEffect,
    /// A spell that only protects, with nothing to protect against.
    OutOfWindow,
    /// Mana that would empty from the pool unused.
    WastedMana,
    /// Attacking with no power and nothing that triggers on the attack.
    PointlessAttack,
    /// Not blocking while the damage coming at the player would kill them
    /// (life, or 21 commander damage, CR 903.10a).
    LethalUnblocked,
    /// A choice that makes the player lose the game outright (paying X life
    /// equal to their life total, CR 119.4, 704.5a).
    LosesGame,
}

impl Folly {
    pub fn name(self) -> &'static str {
        match self {
            Self::SelfHarm => "self-harm",
            Self::HelpsOpponent => "helps an opponent",
            Self::NoEffect => "no effect",
            Self::OutOfWindow => "nothing to respond to",
            Self::WastedMana => "wasted mana",
            Self::PointlessAttack => "pointless attack",
            Self::LethalUnblocked => "lethal left unblocked",
            Self::LosesGame => "loses the game",
        }
    }
}

/// How hard to look.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Depth {
    /// No checks: the policy ignores sense (M9's behavior, for comparisons).
    Off,
    /// Rules-text checks only (cheap: rollouts).
    #[default]
    Text,
    /// Plus dry runs of activated abilities, instants and sorceries.
    DryRun,
}

/// Off: policies ignore follies (a baseline for `kiln dev audit
/// --no-sense`). The judge itself always works.
static IGNORED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether policies act on follies (default true).
pub fn set_policies_use_sense(on: bool) {
    IGNORED.store(!on, std::sync::atomic::Ordering::Relaxed);
}

fn ignored() -> bool {
    IGNORED.load(std::sync::atomic::Ordering::Relaxed)
}

/// For policies: [`judge`], or nothing singled out when sense is switched off.
pub fn policy_judge(
    view: &PlayerView<'_>,
    d: &PendingDecision,
    depth: Depth,
) -> Vec<Option<Folly>> {
    if ignored() || depth == Depth::Off {
        return vec![None; d.option_count()];
    }
    judge(view, d, depth)
}

/// For policies: [`action_folly`], or none when sense is switched off.
pub fn policy_action_folly(
    view: &PlayerView<'_>,
    d: &PendingDecision,
    index: usize,
    a: &Action,
    depth: Depth,
) -> Option<Folly> {
    if ignored() || depth == Depth::Off {
        return None;
    }
    action_folly(view, d, index, a, depth)
}

/// Each option's folly, if it is one. All `None` when every option would be
/// a folly (then none is singled out).
pub fn judge(view: &PlayerView<'_>, d: &PendingDecision, depth: Depth) -> Vec<Option<Folly>> {
    let n = d.option_count();
    let mut out: Vec<Option<Folly>> = match &d.kind {
        DecisionKind::Priority { actions } => actions
            .iter()
            .enumerate()
            .map(|(i, a)| action_folly(view, d, i, a, depth))
            .collect(),
        DecisionKind::ChooseTarget { spell, targets, .. } => {
            let aim = aimed(view, *spell);
            targets.iter().map(|t| polarity(view, *t, aim)).collect()
        }
        DecisionKind::DeclareAttacker {
            creature, targets, ..
        } => {
            let pointless = pointless_attacker(view, *creature);
            targets
                .iter()
                .map(|t| (t.is_some() && pointless).then_some(Folly::PointlessAttack))
                .collect()
        }
        DecisionKind::DeclareBlocker { attackers, .. } => {
            // The attackers this creature could block (the ones coming at
            // its controller): lethal, then not blocking is a folly. Any
            // block is at least a chance to survive.
            let lethal = lethal_incoming(view, attackers);
            attackers
                .iter()
                .map(|a| (a.is_none() && lethal).then_some(Folly::LethalUnblocked))
                .collect()
        }
        k @ DecisionKind::ChooseNumber { source, .. } => {
            let life = view.player(view.me()).life;
            let pays_x_life = view
                .card(*source)
                .and_then(|def| def.spell())
                .is_some_and(|sp| {
                    sp.additional_costs.iter().any(|c| {
                        matches!(
                            c,
                            ir::CostPart::PayLife(ir::Quantity::Expr(ir::QuantityExpr::X))
                        )
                    })
                });
            (0..n)
                .map(|i| {
                    let x = k.number_at(i);
                    (pays_x_life && x >= life).then_some(Folly::LosesGame)
                })
                .collect()
        }
        _ => vec![None; n],
    };
    out.resize(n, None);
    if out.iter().all(Option::is_some) {
        out.iter_mut().for_each(|f| *f = None);
    }
    out
}

/// For policies: the options [`judge`] leaves.
pub fn sensible(view: &PlayerView<'_>, d: &PendingDecision, depth: Depth) -> Vec<bool> {
    policy_judge(view, d, depth)
        .iter()
        .map(Option::is_none)
        .collect()
}

/// Whether an effect hurts what it touches (damage, removal, countering…).
pub fn harmful(e: &Effect) -> bool {
    let mut bad = false;
    e.walk(&mut |x| {
        bad |= match x {
            // The player sacrificing what the effect itself made or set
            // aside (Kiki-Jiki's token copy at the next end step, CR 603.7)
            // is a drawback of the ability, not harm to its target.
            Effect::Sacrifice {
                who: ir::PlayerRef::You,
                what: ir::ObjectSet::One(ir::ObjectRef::Remembered(_)),
            } => false,
            Effect::DealDamage { .. }
            | Effect::Destroy(_)
            | Effect::Exile { .. }
            | Effect::Counter(_)
            | Effect::CounterAndExile(_)
            | Effect::CounterToTopOfLibrary(_)
            | Effect::CounterAndSuspend { .. }
            | Effect::Tap(_)
            | Effect::Move { .. }
            | Effect::Sacrifice { .. }
            | Effect::Unless { .. } => true,
            Effect::Discard { who, .. } | Effect::LoseLife { who, .. } => {
                !matches!(who, ir::PlayerRef::You)
            }
            Effect::PutCounters { counter, .. } => *counter == ir::CounterKind::MinusOne,
            Effect::Pump { power, .. } => match power {
                ir::Quantity::Fixed(n) => *n < 0,
                ir::Quantity::Expr(ir::QuantityExpr::Neg(_)) => true,
                ir::Quantity::Expr(_) => false,
            },
            _ => false,
        };
    });
    bad
}

/// What an effect does to what it targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aim {
    /// Damage, removal, countering, discard… (aim at opponents).
    Harm,
    /// Cards, life, untapping, keywords, counters, pumps (aim at oneself).
    Help,
    /// Neither clearly: looking at a hand, tapping or untapping (Pestermite).
    Neutral,
}

/// Whether an effect clearly benefits what it touches.
fn helpful(e: &Effect) -> bool {
    let mut good = false;
    e.walk(&mut |x| {
        good |= match x {
            Effect::Draw { .. }
            | Effect::GainLife { .. }
            | Effect::GainKeyword { .. }
            | Effect::Untap(_) => true,
            Effect::PutCounters { counter, .. } => *counter != ir::CounterKind::MinusOne,
            Effect::Pump { power, .. } => match power {
                ir::Quantity::Fixed(n) => *n > 0,
                ir::Quantity::Expr(ir::QuantityExpr::Neg(_)) => false,
                ir::Quantity::Expr(_) => true,
            },
            _ => false,
        };
    });
    good
}

/// Whether an effect pays the target's controller or owner back (An Offer
/// You Can't Refuse's Treasures, Beast Within's Beast, Stroke of Midnight's
/// Human): aimed at one's own, it can be a deliberate trade.
fn compensates(e: &Effect) -> bool {
    let theirs = |p: &ir::PlayerRef| {
        matches!(
            p,
            ir::PlayerRef::ControllerOf(_) | ir::PlayerRef::OwnerOf(_)
        )
    };
    let mut pays = false;
    e.walk(&mut |x| {
        pays |= match x {
            Effect::CreateToken { controller, .. } => theirs(controller),
            Effect::Draw { who, .. } | Effect::GainLife { who, .. } => theirs(who),
            _ => false,
        };
    });
    pays
}

/// [`Aim`] of an effect: harm wins over help, except that harm paid back
/// to its target's controller (Offer, Beast Within, Generous Gift) is
/// neutral: worth it on one's own permanent or spell at times.
pub fn aim(e: &Effect) -> Aim {
    if harmful(e) {
        if compensates(e) {
            Aim::Neutral
        } else {
            Aim::Harm
        }
    } else if helpful(e) {
        Aim::Help
    } else {
        Aim::Neutral
    }
}

/// The effect of a spell, or of activated ability `ability` of a definition.
pub fn effect_of(def: &CardDef, ability: Option<u8>) -> Option<&Effect> {
    match ability {
        Some(i) => match def.abilities.get(usize::from(i))? {
            ir::Ability::Activated(x) => Some(&x.effect),
            ir::Ability::Triggered(t) => Some(&t.effect),
            _ => None,
        },
        None => def.spell().map(|s| &s.effect),
    }
}

/// The [`Aim`] of the stack object choosing targets (`spell`: a spell, or an
/// ability's source). Unknown: harm.
pub fn aimed(view: &PlayerView<'_>, spell: ObjectId) -> Aim {
    stack_effect(view, spell).map_or(Aim::Harm, aim)
}

/// The effect of the topmost stack object `spell` (a spell, or an ability's
/// source).
pub fn stack_effect<'v>(view: &PlayerView<'v>, spell: ObjectId) -> Option<&'v Effect> {
    view.stack()
        .into_iter()
        .rev()
        .find(|s| s.object == spell)
        .and_then(|s| effect_of(view.definition(s.def), s.ability))
}

/// Whether an effect only helps creatures: +1/+1 counters or a pump, which
/// do nothing for a permanent that isn't a creature (Heliod, Sun-Crowned
/// without devotion, CR 208.3: noncreatures have no power or toughness).
pub fn pumps_creatures(e: &Effect) -> bool {
    let mut pumps = false;
    e.walk(&mut |x| {
        pumps |= match x {
            Effect::PutCounters { counter, .. } => *counter == ir::CounterKind::PlusOne,
            Effect::Pump { power, .. } => matches!(power, ir::Quantity::Fixed(n) if *n > 0),
            _ => false,
        };
    });
    pumps
}

/// A target's folly: harm to one's own, or help to an opponent's, for
/// permanents, spells and abilities on the stack, and players. Neutral
/// effects, and cards in other zones, are never a folly.
fn polarity(view: &PlayerView<'_>, t: Option<Target>, aim: Aim) -> Option<Folly> {
    let me = view.me();
    let controller = match t? {
        Target::Player(p) => p,
        Target::StackAbility { source, .. } => view
            .stack()
            .iter()
            .find(|s| s.object == source)
            .map_or(me, |s| s.controller),
        // A card in a graveyard or exile: returning it (Animate Dead, Eternal
        // Witness) is no harm to its owner's interests to judge here.
        Target::Object(id) => match view.stack().iter().find(|s| s.object == id) {
            Some(s) => s.controller,
            None if view.battlefield().contains(&id) => view.object(id)?.controller,
            None => return None,
        },
    };
    match (aim, controller == me) {
        (Aim::Harm, true) => Some(Folly::SelfHarm),
        (Aim::Help, false) => Some(Folly::HelpsOpponent),
        (Aim::Harm, false) if fights_another_opponent(view, t?) => Some(Folly::HelpsOpponent),
        _ => None,
    }
}

/// Whether target `t` is an opponent's spell or ability that itself aims at
/// another opponent's spell or ability (a counterspell in someone else's
/// counter war): hitting it helps that other opponent, whose spell may be
/// the win it stops (Sugihara, "Whose Go Is It Anyway?").
fn fights_another_opponent(view: &PlayerView<'_>, t: Target) -> bool {
    let me = view.me();
    let stack = view.stack();
    let source = match t {
        Target::Object(id) => id,
        Target::StackAbility { source, .. } => source,
        Target::Player(_) => return false,
    };
    let Some(entry) = stack.iter().find(|s| s.object == source) else {
        return false;
    };
    let controller_of = |x: &Target| -> Option<PlayerId> {
        let id = match x {
            Target::Object(id) => *id,
            Target::StackAbility { source, .. } => *source,
            Target::Player(_) => return None,
        };
        stack.iter().find(|s| s.object == id).map(|s| s.controller)
    };
    entry
        .targets
        .iter()
        .any(|x| controller_of(x).is_some_and(|c| c != me && c != entry.controller))
}

/// Whether the attackers a creature could block would kill its controller
/// if none were blocked: their power reaches the player's life, or a
/// commander's reaches 21 combat damage with what it has dealt (CR 903.10a).
pub fn lethal_incoming(view: &PlayerView<'_>, attackers: &[Option<ObjectId>]) -> bool {
    let me = view.me();
    let mut incoming = 0i64;
    for a in attackers.iter().flatten() {
        let power = view
            .object(*a)
            .and_then(|o| o.power)
            .map_or(0, |p| i64::from(p.max(0)));
        incoming += power;
        if let Some(dealt) = view.commander_damage(*a, me)
            && power > 0
            && i64::from(dealt) + power >= 21
        {
            return true;
        }
    }
    incoming >= view.player(me).life
}

/// Every leaf of `e` satisfies `leaf` (structure such as sequences, "may"
/// and conditions doesn't count).
fn only(e: &Effect, leaf: &dyn Fn(&Effect) -> bool) -> bool {
    let mut ok = true;
    e.walk(&mut |x| {
        let structural = matches!(
            x,
            Effect::Seq(_)
                | Effect::Modal { .. }
                | Effect::May(_)
                | Effect::If { .. }
                | Effect::IfDoes { .. }
                | Effect::ForEachPlayer { .. }
        );
        if !structural && !leaf(x) {
            ok = false;
        }
    });
    ok
}

/// A spell that only protects: player protections, keywords and pumps for
/// one's own, redirection (Angel's Grace, Heroic Intervention, Deflecting Swat).
fn protective_only(e: &Effect) -> bool {
    only(e, &|x| match x {
        Effect::PlayerRule { rule, .. } => matches!(
            rule,
            PlayerRuleKind::CantLose
                | PlayerRuleKind::DamageCantReduceBelowOne
                | PlayerRuleKind::OpponentsCantWin
                | PlayerRuleKind::ProtectionFromEverything
                | PlayerRuleKind::HexproofFrom(_)
                | PlayerRuleKind::LifeCantChange
        ),
        Effect::GainKeyword { .. } | Effect::ChangeTargets(_) | Effect::ChangeTarget(_) => true,
        _ => false,
    })
}

/// A spell or ability that only makes mana (Dark Ritual).
fn mana_only(e: &Effect) -> bool {
    only(e, &|x| matches!(x, Effect::AddMana { .. }))
}

/// Whether an opponent's spell or ability is on top of the stack.
fn opponent_on_stack(view: &PlayerView<'_>) -> bool {
    view.stack()
        .last()
        .is_some_and(|s| s.controller != view.me())
}

/// Whether mana made now could be spent: in response to something, or in
/// the player's own turn outside the upkeep and draw steps (main phases,
/// and combat: Najeela's extra combat costs WUBRG), or in an opponent's
/// end step. Elsewhere, with an empty stack, it empties unused (CR 500.4).
fn mana_usable(view: &PlayerView<'_>) -> bool {
    let t = view.turn();
    !view.stack().is_empty()
        || (t.active == view.me() && !matches!(t.step, Step::Upkeep | Step::Draw))
        || (t.active != view.me() && t.step == Step::End)
}

/// Whether the player has nothing to spend mana on besides `except`: no
/// other nonland card in hand, no commander in the command zone, no
/// activated ability with a mana cost on a permanent they control. A ritual
/// then only empties from the pool (CR 500.4).
fn nothing_to_spend(view: &PlayerView<'_>, except: ObjectId) -> bool {
    let me = view.me();
    let in_hand = view
        .hand()
        .iter()
        .any(|id| *id != except && view.card(*id).is_some_and(|d| !d.is(CardType::Land)));
    let commander = view.command().iter().any(|id| {
        view.object(*id).is_some_and(|o| o.owner == me) && !view.card(*id).is_some_and(|d| d.emblem)
    });
    let ability = view.battlefield().iter().any(|id| {
        view.object(*id).is_some_and(|o| o.controller == me)
            && view.card(*id).is_some_and(|d| {
                d.abilities.iter().any(|a| {
                    matches!(a, ir::Ability::Activated(x)
                        if x.cost.iter().any(|c| matches!(c, ir::CostPart::Mana(_))))
                })
            })
    });
    !(in_hand || commander || ability)
}

/// The folly of priority option `index` (action `a`), if it is one.
pub fn action_folly(
    view: &PlayerView<'_>,
    d: &PendingDecision,
    index: usize,
    a: &Action,
    depth: Depth,
) -> Option<Folly> {
    match *a {
        Action::Cast(id) => {
            let def = view.card(id)?;
            // A permanent that might not enter (Mox Diamond with no land to
            // discard): the dry run says whether it would.
            if depth == Depth::DryRun && may_fail_to_enter(def) && dry_run_is_noop(view, d, index) {
                return Some(Folly::NoEffect);
            }
            let spell = def.spell()?;
            if no_victim(view, &spell.targets, &spell.effect) {
                return Some(Folly::SelfHarm);
            }
            // An extra turn that ends in its caster's loss (Final Fortune):
            // a pilot without a planned win in that turn just loses.
            if extra_turn_then_lose(&spell.effect) {
                return Some(Folly::LosesGame);
            }
            if protective_only(&spell.effect) && !opponent_on_stack(view) {
                return Some(Folly::OutOfWindow);
            }
            if mana_only(&spell.effect) && (!mana_usable(view) || nothing_to_spend(view, id)) {
                return Some(Folly::WastedMana);
            }
            let instant_or_sorcery = def.is(CardType::Instant) || def.is(CardType::Sorcery);
            if depth == Depth::DryRun && instant_or_sorcery && dry_run_is_noop(view, d, index) {
                return Some(Folly::NoEffect);
            }
            None
        }
        Action::Activate { source, ability } => {
            let Some(ir::Ability::Activated(x)) = view.object_ability(source, ability) else {
                return None;
            };
            if mana_only(&x.effect) && !mana_usable(view) {
                return Some(Folly::WastedMana);
            }
            // "Untap this" on an untapped permanent does nothing; paying for
            // it with the permanent's own mana only spends what tapping it
            // for mana would have made (Grim Monolith, Basalt Monolith, Q37).
            if matches!(
                x.effect,
                Effect::Untap(ir::ObjectSet::One(ir::ObjectRef::This))
            ) && view.object(source).is_some_and(|o| !o.tapped)
            {
                return Some(Folly::NoEffect);
            }
            if no_victim(view, &x.targets, &x.effect) {
                return Some(Folly::SelfHarm);
            }
            if depth == Depth::DryRun && dry_run_is_noop(view, d, index) {
                return Some(Folly::NoEffect);
            }
            None
        }
        Action::Pass | Action::PlayLand(_) | Action::ActivateMana { .. } => None,
    }
}

/// A harmful targeted effect with nothing of an opponent's to aim at, so
/// it could only hit the player's own (Deadly Rollick with only one's own
/// commander on the battlefield, a counterspell with only one's own spells
/// on the stack). Cards in graveyards and other zones aren't judged.
fn no_victim(view: &PlayerView<'_>, targets: &[TargetSpec], effect: &Effect) -> bool {
    if targets.is_empty() || aim(effect) != Aim::Harm {
        return false;
    }
    let me = view.me();
    let types_match = |id: ObjectId, f: &ir::ObjectFilter| {
        view.card(id).is_some_and(|d| {
            f.types.is_empty()
                || f.types.iter().any(|t| {
                    CardType::ALL
                        .iter()
                        .any(|ct| ct.word().eq_ignore_ascii_case(t) && d.is(*ct))
                })
        })
    };
    let opponent_permanent = |f: &ir::ObjectFilter| {
        view.battlefield()
            .iter()
            .any(|id| view.object(*id).is_some_and(|o| o.controller != me) && types_match(*id, f))
    };
    let opponent_stack = || view.stack().iter().any(|s| s.controller != me);
    targets.iter().any(|t| match &t.what {
        TargetKind::Object(f) if f.zone.is_none_or(|z| z == ir::ZoneName::Battlefield) => {
            !opponent_permanent(f)
        }
        TargetKind::Spell(_) | TargetKind::Ability | TargetKind::SpellOrAbility(_) => {
            !opponent_stack()
        }
        _ => false,
    })
}

/// Whether a permanent card might not enter as it resolves: it has a
/// replacement for its own entering (Mox Diamond's "discard a land
/// instead … if you don't, put it into its owner's graveyard").
fn may_fail_to_enter(def: &CardDef) -> bool {
    !(def.is(CardType::Instant) || def.is(CardType::Sorcery))
        && def.abilities.iter().any(|a| {
            matches!(a, ir::Ability::Replacement(r)
                if matches!(&r.event, ir::ReplaceEvent::WouldEnter(f) if f.this))
        })
}

/// Whether attacking with `creature` can do nothing: no power, and no
/// "whenever … attacks" ability of the player's (Najeela's Warriors).
fn pointless_attacker(view: &PlayerView<'_>, creature: ObjectId) -> bool {
    let Some(o) = view.object(creature) else {
        return false;
    };
    if o.power.unwrap_or(0) > 0 {
        return false;
    }
    let me = o.controller;
    let attack_trigger = |id: &ObjectId| {
        view.object(*id).is_some_and(|p| p.controller == me)
            && view.card(*id).is_some_and(|def| {
                def.abilities.iter().any(|a| {
                    matches!(a, ir::Ability::Triggered(t) if matches!(t.trigger, Trigger::Attacks(_)))
                })
            })
    };
    !view.battlefield().iter().any(attack_trigger)
}

/// The best score `score` gives a spell `view`'s player could cast in
/// `g`'s pending priority decision (no folly; 0 when none).
fn best_cast(g: &Game, me: PlayerId, score: &dyn Fn(&PlayerView<'_>, ObjectId) -> i64) -> i64 {
    let Some(d) = g.pending() else { return 0 };
    let DecisionKind::Priority { actions } = &d.kind else {
        return 0;
    };
    if g.decider_for(d.player) != me {
        return 0;
    }
    let view = g.view(me);
    actions
        .iter()
        .enumerate()
        .filter_map(|(i, a)| match a {
            Action::Cast(id) if action_folly(&view, d, i, a, Depth::Text).is_none() => {
                Some(score(&view, *id))
            }
            _ => None,
        })
        .max()
        .unwrap_or(0)
}

/// Applies `first` on a determinized copy, then, if a choice of mana
/// follows, each of its options: the best spell castable afterwards.
fn best_after(
    view: &PlayerView<'_>,
    d: &PendingDecision,
    first: u32,
    score: &dyn Fn(&PlayerView<'_>, ObjectId) -> i64,
) -> i64 {
    let me = view.me();
    let seed = u64::from(view.turn().number) << 32 ^ u64::from(first) ^ 0x3A4A;
    let mut g = view.determinize(seed);
    if g.pending().map(|p| p.id) != Some(d.id) || g.apply_option(first).is_err() {
        return 0;
    }
    match g.pending().cloned() {
        Some(p) if matches!(p.kind, DecisionKind::ChooseMana { .. }) => (0..p.option_count())
            .filter_map(|o| {
                let mut h = g.clone();
                h.apply_option(u32::try_from(o).ok()?).ok()?;
                Some(best_cast(&h, me, score))
            })
            .max()
            .unwrap_or(0),
        _ => best_cast(&g, me, score),
    }
}

/// A mana ability payment plans can't use (a Signet's `{1},{T}`, a
/// Treasure's sacrifice) whose mana would let the player cast a spell that
/// scores better than anything castable now: (its option, that score).
/// Abilities `spent` rules out are skipped (a baseline repeats such mana
/// only while it makes progress, [`crate::repeat`]; Food Chain with Eternal
/// Scourge loops while each cast adds to the pool).
pub fn mana_unlock(
    view: &PlayerView<'_>,
    d: &PendingDecision,
    actions: &[Action],
    spent: &dyn Fn(ObjectId, u8) -> bool,
    score: &dyn Fn(&PlayerView<'_>, ObjectId) -> i64,
) -> Option<(usize, i64)> {
    let now = actions
        .iter()
        .enumerate()
        .filter_map(|(i, a)| match a {
            Action::Cast(id) if action_folly(view, d, i, a, Depth::Text).is_none() => {
                Some(score(view, *id))
            }
            _ => None,
        })
        .max()
        .unwrap_or(0);
    actions
        .iter()
        .enumerate()
        .filter(|(_, a)| match a {
            Action::ActivateMana { source, ability } => {
                !spent(*source, *ability)
                    && view
                        .card(*source)
                        .and_then(|def| def.mana_abilities.get(usize::from(*ability)))
                        .is_some_and(|m| !m.tap_only)
            }
            _ => false,
        })
        .filter_map(|(i, _)| {
            let after = best_after(view, d, u32::try_from(i).ok()?, score);
            (after > now).then_some((i, after))
        })
        .max_by_key(|(i, s)| (*s, std::cmp::Reverse(*i)))
}

/// Mana in the pool past which an engine stops: a thousand times the
/// largest X the engine offers (`cast.rs`), far below the pool's limit.
pub const ENGINE_ENOUGH: u64 = 1_000_000;

/// A mana engine (M13 13.1): a permanent the player controls with a {T}
/// mana ability and an ability that untaps it, where one cycle (tap it for
/// mana, pay for the untap) ends with more mana in the pool than it began
/// with. Basalt Monolith with Kinnan: three, one more from Kinnan's trigger
/// (a mana ability, CR 605.1b), less three for the untap. Repeated, it's as
/// much mana as the player wants; long runs reach the engine's loop
/// shortcut (CR 732.2a). Returns the option that runs the cycle's next half:
/// tap it if it's untapped, untap it if it's tapped.
pub fn mana_engine(
    view: &PlayerView<'_>,
    d: &PendingDecision,
    actions: &[Action],
) -> Option<usize> {
    let me = view.me();
    let pooled: u64 = view
        .player(me)
        .mana_pool
        .iter()
        .map(|m| u64::from(*m))
        .sum();
    if pooled >= ENGINE_ENOUGH {
        return None;
    }
    for (i, a) in actions.iter().enumerate() {
        let Action::Activate { source, ability } = *a else {
            continue;
        };
        let untaps_itself = matches!(
            view.object_ability(source, ability),
            Some(ir::Ability::Activated(x))
                if matches!(x.effect, Effect::Untap(ir::ObjectSet::One(ir::ObjectRef::This)))
        );
        let Some(o) = view.object(source).filter(|o| o.controller == me) else {
            continue;
        };
        if !untaps_itself || !engine_possible(view, source, ability) {
            continue;
        }
        let is_tap =
            |b: &Action| matches!(b, Action::ActivateMana { source: s, .. } if *s == source);
        let is_untap = |b: &Action| *b == Action::Activate { source, ability };
        let first = if o.tapped {
            i
        } else {
            match actions.iter().position(is_tap) {
                Some(t) => t,
                None => continue,
            }
        };
        let seed = u64::from(view.turn().number) << 32 ^ i as u64 ^ 0xE9_61_9E;
        let mut g = view.determinize(seed);
        if g.pending().map(|p| p.id) != Some(d.id) {
            continue;
        }
        let pool = |g: &Game| -> u64 {
            g.view(me)
                .player(me)
                .mana_pool
                .iter()
                .map(|m| u64::from(*m))
                .sum()
        };
        // The player's permanents, by tapped state: a cycle that taps another
        // source to pay for the untap spends that source's mana, it doesn't
        // make mana (Grim Monolith's {4} paid with Basalt Monolith).
        let tapped = |g: &Game| -> Vec<(ObjectId, bool)> {
            let v = g.view(me);
            v.battlefield()
                .iter()
                .filter_map(|id| v.object(*id))
                .filter(|x| x.controller == me)
                .map(|x| (x.id, x.tapped))
                .collect()
        };
        let before = pool(&g);
        let board = tapped(&g);
        let mut pilots = pilots_for(&g, seed);
        let halves: [&dyn Fn(&Action) -> bool; 2] = if o.tapped {
            [&is_untap, &is_tap]
        } else {
            [&is_tap, &is_untap]
        };
        let ran = halves
            .iter()
            .all(|half| run_own_action(&mut g, &mut pilots, me, half).is_some());
        if ran && tapped(&g) == board && pool(&g) > before {
            return Some(first);
        }
    }
    None
}

/// Whether a tap-and-untap cycle of `source` could gain mana at all, before
/// any dry run: its {T} mana ability makes more than the untap costs, or the
/// player controls a permanent that adds mana when one is tapped for mana
/// (Kinnan, CR 605.1b). Basalt Monolith alone makes {C}{C}{C} and costs {3}.
fn engine_possible(view: &PlayerView<'_>, source: ObjectId, untap: u8) -> bool {
    let me = view.me();
    let Some(def) = view.card(source) else {
        return false;
    };
    let made = def
        .mana_abilities
        .iter()
        .flat_map(|m| m.bags.iter())
        .map(|b| b.iter().map(|n| u32::from(*n)).sum::<u32>())
        .max()
        .unwrap_or(0);
    let cost = match view.object_ability(source, untap) {
        Some(ir::Ability::Activated(x)) => x
            .cost
            .iter()
            .map(|c| match c {
                ir::CostPart::Mana(m) => mana_value_of(m),
                _ => 0,
            })
            .sum::<u32>(),
        _ => return false,
    };
    made > cost
        || view.battlefield().iter().any(|id| {
            view.object(*id).is_some_and(|o| o.controller == me)
                && view.card(*id).is_some_and(|d| {
                    d.abilities.iter().any(|a| {
                        matches!(a, ir::Ability::Triggered(t)
                            if matches!(t.trigger, ir::Trigger::TapsForMana { .. }))
                    })
                })
        })
}

/// The mana a cost string asks for: "{3}" is three, "{2}{U}" three, "{X}" none.
fn mana_value_of(cost: &str) -> u32 {
    cost.split('{')
        .filter_map(|x| x.split_once('}').map(|(sym, _)| sym))
        .map(|sym| match sym.parse::<u32>() {
            Ok(n) => n,
            Err(_) if sym == "X" => 0,
            Err(_) => 1,
        })
        .sum()
}

/// Takes the first of `me`'s priority actions that `which` picks, answers
/// its costs and choices with the pilots, and lets what it put on the stack
/// resolve. `None` if there's no such action or the copy can't get there.
fn run_own_action(
    g: &mut Game,
    pilots: &mut [GreedyPolicy],
    me: PlayerId,
    which: &dyn Fn(&Action) -> bool,
) -> Option<()> {
    // Decisions before the next priority (a loop shortcut the engine offers
    // once the cycle repeats, CR 732.2a) go to the pilots.
    for _ in 0..200 {
        let d = g.pending()?.clone();
        if matches!(d.kind, DecisionKind::Priority { .. }) {
            break;
        }
        let who = g.decider_for(d.player);
        let i = pilots[who.0 as usize].decide(&g.view(who), &d);
        g.apply_option(i).ok()?;
    }
    let d = g.pending()?.clone();
    let DecisionKind::Priority { actions } = &d.kind else {
        return None;
    };
    if g.decider_for(d.player) != me {
        return None;
    }
    let i = actions.iter().position(which)?;
    let depth = g.view(me).stack().len();
    g.apply_option(u32::try_from(i).ok()?).ok()?;
    for _ in 0..200 {
        let d = g.pending()?.clone();
        if matches!(d.kind, DecisionKind::Priority { .. }) {
            break;
        }
        let who = g.decider_for(d.player);
        let i = pilots[who.0 as usize].decide(&g.view(who), &d);
        g.apply_option(i).ok()?;
    }
    drive_passing(g, pilots, depth)
}

/// For a choice of mana: the option after which the best spell is castable
/// (ties to the first).
pub fn best_mana_choice(
    view: &PlayerView<'_>,
    d: &PendingDecision,
    score: &dyn Fn(&PlayerView<'_>, ObjectId) -> i64,
) -> usize {
    let me = view.me();
    let mut best = (0usize, i64::MIN);
    for o in 0..d.option_count() {
        let seed = u64::from(view.turn().number) << 32 ^ o as u64 ^ 0x77A;
        let mut g = view.determinize(seed);
        if g.pending().map(|p| p.id) != Some(d.id) {
            return 0;
        }
        let Ok(oi) = u32::try_from(o) else { continue };
        if g.apply_option(oi).is_err() {
            continue;
        }
        let s = best_cast(&g, me, score);
        if s > best.1 {
            best = (o, s);
        }
    }
    best.0
}

/// Plays priority option `index` out on a determinized copy: its costs and
/// choices (greedy), then everyone passes until it has resolved. True when
/// resolving changed nothing ([`Game::effect_digest`]).
fn dry_run_is_noop(view: &PlayerView<'_>, d: &PendingDecision, index: usize) -> bool {
    let me = view.me();
    let seed = u64::from(view.turn().number) << 32 ^ index as u64 ^ 0x5E45E;
    let mut g = view.determinize(seed);
    let depth = g.view(me).stack().len();
    if g.pending().map(|p| p.id) != Some(d.id) {
        return false;
    }
    let Ok(i) = u32::try_from(index) else {
        return false;
    };
    if g.apply_option(i).is_err() {
        return false;
    }
    let mut pilots = pilots_for(&g, seed);
    // Costs and choices until the new object waits on the stack.
    let Some(item) = drive(&mut g, &mut pilots, |g| {
        let stack = g.view(me).stack();
        (stack.len() > depth)
            .then(|| stack.last().map(|s| s.object))
            .flatten()
    }) else {
        return false;
    };
    let spell = g
        .view(me)
        .stack()
        .last()
        .is_some_and(|s| s.object == item && s.ability.is_none());
    // An ability's effect on its own source counts; a spell's own trip to
    // the graveyard doesn't.
    let digest = |g: &Game, order: bool| {
        if spell {
            g.effect_digest(item, order)
        } else {
            g.ability_effect_digest(item, order)
        }
    };
    let before = (digest(&g, true), digest(&g, false));
    g.set_event_log(true);
    let from = g.events().len();
    // Everyone passes until it has resolved.
    if drive_passing(&mut g, &mut pilots, depth).is_none() {
        return false;
    }
    // A permanent spell that entered did something (its own arena slot is
    // left out of the digest).
    if spell
        && g.view(me)
            .battlefield()
            .iter()
            .any(|id| id.index == item.index)
    {
        return false;
    }
    let after = (digest(&g, true), digest(&g, false));
    if after.0 == before.0 {
        return true;
    }
    if after.1 != before.1 {
        return false;
    }
    // Only library order changed: a search that found nothing and shuffled
    // did nothing; a tutor to the top, a dig or a scry did something.
    let searches: Vec<u32> = g.events()[from.min(g.events().len())..]
        .iter()
        .filter_map(|e| match e {
            kiln_engine::Event::Searched { found, .. } => Some(*found),
            _ => None,
        })
        .collect();
    !searches.is_empty() && searches.iter().all(|f| *f == 0)
}

/// Answers decisions with the pilots until `ready` says the state it waits
/// for is reached at a priority decision. Bounded.
fn drive(
    g: &mut Game,
    pilots: &mut [GreedyPolicy],
    ready: impl Fn(&Game) -> Option<ObjectId>,
) -> Option<ObjectId> {
    for _ in 0..200 {
        let d = g.pending()?.clone();
        if matches!(d.kind, DecisionKind::Priority { .. })
            && let Some(x) = ready(g)
        {
            return Some(x);
        }
        let who = g.decider_for(d.player);
        let i = pilots[who.0 as usize].decide(&g.view(who), &d);
        g.apply_option(i).ok()?;
    }
    None
}

/// Passes priority (other decisions: the pilots) until the stack is back to
/// `depth` objects. Bounded.
fn drive_passing(g: &mut Game, pilots: &mut [GreedyPolicy], depth: usize) -> Option<()> {
    for _ in 0..400 {
        if g.is_over() {
            return Some(());
        }
        let me = g.pending()?.player;
        if g.view(me).stack().len() <= depth {
            return Some(());
        }
        let d = g.pending()?.clone();
        let i = match &d.kind {
            DecisionKind::Priority { actions } => actions
                .iter()
                .position(|a| matches!(a, Action::Pass))
                .and_then(|i| u32::try_from(i).ok())
                .unwrap_or(0),
            _ => {
                let who = g.decider_for(d.player);
                pilots[who.0 as usize].decide(&g.view(who), &d)
            }
        };
        g.apply_option(i).ok()?;
    }
    None
}

/// Greedy pilots for every seat of a dry run: rules-text sense only and no
/// look-ahead of their own ([`GreedyPolicy::nested`]), so dry runs never nest.
fn pilots_for(g: &Game, seed: u64) -> Vec<GreedyPolicy> {
    let mut pilots: Vec<GreedyPolicy> = (0..g.player_count())
        .map(|_| GreedyPolicy::nested())
        .collect();
    for (p, pilot) in pilots.iter_mut().enumerate() {
        pilot.begin_game(PlayerId(u8::try_from(p).unwrap_or(0)), seed);
    }
    pilots
}

/// Plays option `index` of `d` out on a copy of the game consistent with
/// the view (seeded): its costs and choices by greedy, then everyone passes
/// until at most `below` objects are left on the stack (0: it's empty) or
/// the game ends. `None` if the copy couldn't get there.
pub fn settle(
    view: &PlayerView<'_>,
    d: &PendingDecision,
    index: usize,
    below: usize,
    seed: u64,
) -> Option<Game> {
    let mut g = view.determinize(seed);
    if g.pending().map(|p| p.id) != Some(d.id) {
        return None;
    }
    g.apply_option(u32::try_from(index).ok()?).ok()?;
    let mut pilots = pilots_for(&g, seed);
    drive_passing(&mut g, &mut pilots, below)?;
    Some(g)
}

/// What an opponent's spell or ability on top of the stack means for the
/// player, if everyone let it (and everything under it) resolve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Threat {
    /// Nothing that needs an answer now (Sol Ring, a cantrip, someone else's fight).
    None,
    /// It aims a harmful effect at the player's own permanent, spell or self.
    AimsAtMe,
    /// It aims at the player's own spell or ability that can win the game
    /// (a counterspell on their Thassa's Oracle): any answer is worth it,
    /// even one that costs the game later (Pact of Negation).
    AimsAtMyWin,
    /// The game ends with an opponent winning or the player out of it.
    Loses,
}

/// The [`Threat`] of the top of the stack, at a priority decision of the
/// player's (`d`, whose pass is option `pass`). The loss check plays the
/// stack out with everyone passing on a determinized copy.
pub fn stack_threat(view: &PlayerView<'_>, d: &PendingDecision, pass: usize) -> Threat {
    let me = view.me();
    let stack = view.stack();
    let Some(top) = stack.last() else {
        return Threat::None;
    };
    if top.controller == me {
        return Threat::None;
    }
    let seed = u64::from(view.turn().number) << 32 ^ stack.len() as u64 ^ 0x7E2A7;
    if let Some(g) = settle(view, d, pass, 0, seed) {
        let lost = match g.result() {
            Some(kiln_engine::GameResult::Win { player, .. }) => *player != me,
            _ => !g.player_state(me).in_game(),
        };
        if lost {
            return Threat::Loses;
        }
    }
    aimed_threat(view, top)
}

/// Whether a stack object aims a harmful effect at the player's own things,
/// and whether one of them is a spell or ability that can win.
fn aimed_threat(view: &PlayerView<'_>, top: &kiln_engine::StackEntry) -> Threat {
    let def = view.definition(top.def);
    let aim = effect_of(def, top.ability).map_or(Aim::Harm, aim);
    if aim != Aim::Harm || !top.targets.iter().any(|t| owned_by_me(view, *t)) {
        return Threat::None;
    }
    let me = view.me();
    let stack = view.stack();
    let my_win = top.targets.iter().any(|t| {
        let id = match t {
            Target::Object(id) => *id,
            Target::StackAbility { source, .. } => *source,
            Target::Player(_) => return false,
        };
        stack
            .iter()
            .any(|s| s.object == id && s.controller == me && can_win(view.definition(s.def)))
    });
    if my_win {
        Threat::AimsAtMyWin
    } else {
        Threat::AimsAtMe
    }
}

/// [`stack_threat`] from the rules text alone (search's playouts): the top
/// object can win outright ([`can_win`]: an opponent's Thassa's Oracle or
/// its trigger), or aims a harmful effect at the player's own things.
pub fn text_threat(view: &PlayerView<'_>) -> Threat {
    let me = view.me();
    let stack = view.stack();
    let Some(top) = stack.last() else {
        return Threat::None;
    };
    if top.controller == me {
        return Threat::None;
    }
    if can_win(view.definition(top.def)) {
        return Threat::Loses;
    }
    aimed_threat(view, top)
}

/// Whether target `t` is the player, or a permanent or stack object they control.
fn owned_by_me(view: &PlayerView<'_>, t: Target) -> bool {
    let me = view.me();
    match t {
        Target::Player(p) => p == me,
        Target::StackAbility { source, .. } => view
            .stack()
            .iter()
            .any(|s| s.object == source && s.controller == me),
        Target::Object(id) => match view.stack().iter().find(|s| s.object == id) {
            Some(s) => s.controller == me,
            None => view.object(id).is_some_and(|o| o.controller == me),
        },
    }
}

/// "Take an extra turn after this one. At the beginning of that turn's end
/// step, you lose the game" (Final Fortune, Last Chance).
pub fn extra_turn_then_lose(e: &Effect) -> bool {
    let mut found = false;
    e.walk(&mut |x| {
        if let Effect::ExtraTurn {
            at_end: Some(end), ..
        } = x
        {
            found |= risks_own_loss(end);
        }
    });
    found
}

/// Whether an effect can make its own controller lose the game (Pact of
/// Negation's upkeep payment).
pub fn risks_own_loss(e: &Effect) -> bool {
    let mut risk = false;
    e.walk(&mut |x| risk |= matches!(x, Effect::LoseGame(ir::PlayerRef::You)));
    risk
}

/// Whether a definition can win the game for its controller outright
/// (Thassa's Oracle, Laboratory Maniac, Approach): a `win_game` anywhere.
pub fn can_win(def: &CardDef) -> bool {
    let mut win = false;
    for a in &def.abilities {
        let e = match a {
            ir::Ability::Spell(s) => &s.effect,
            ir::Ability::Activated(x) => &x.effect,
            ir::Ability::Triggered(t) => &t.effect,
            _ => continue,
        };
        e.walk(&mut |x| win |= matches!(x, Effect::WinGame(ir::PlayerRef::You)));
    }
    win
}

/// Whether an ability wins off an empty library (Thassa's Oracle, Laboratory
/// Maniac, Jace, Wielder of Mysteries): a win effect checked against the
/// library's size.
pub fn wins_on_empty_library(a: &ir::Ability) -> bool {
    let s = format!("{a:?}");
    s.contains("WinGame") && s.contains("CardsInLibrary")
}

/// Whether an effect empties its controller's library on purpose (Demonic
/// Consultation naming a card that isn't there, Tainted Pact): the other
/// half of an empty-library win.
pub fn empties_own_library(e: &Effect) -> bool {
    let mut yes = false;
    e.walk(&mut |x| {
        yes |= match x {
            Effect::RevealUntil {
                who: ir::PlayerRef::You,
                rest_to,
                ..
            } => matches!(rest_to, ir::Destination::Exile),
            Effect::Escape(esc) => esc.function == "tainted_pact",
            _ => false,
        };
    });
    yes
}
