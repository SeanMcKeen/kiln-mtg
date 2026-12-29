//! Oracle-text parser **prototype** (M3 spike, step A3).
//!
//! A hand-written compositional recursive-descent parser: small sub-parsers
//! for filters, targets, quantities, costs and mana are composed inside
//! templates for effects, triggers, keywords and statics. It covers the most
//! common phrase families only; any line it can't parse completely is
//! reported as unsupported, never approximated (Design Principle 9).
//!
//! Input lines are reminder-stripped Oracle text. Self-references (the card's
//! name, its short name, "this creature", …) are normalized to `~` and the
//! text is lowercased before parsing.

use crate::ir::{
    Ability, ActivatedAbility, ChoiceSpec, Condition, CostPart, CounterKind, Destination,
    DiscardSpec, Effect, Keyword, ManaSpec, ObjectFilter, ObjectRef, ObjectSet, PlayerRef,
    PlayerRel, PlayerRuleKind, Quantity, QuantityExpr, Recipient, ReplaceEvent, ReplacementAbility,
    RuleMod, SpellAbility, StaticAbility, StaticEffect, StepName, TargetKind, TargetSpec, Timing,
    TokenSpec, Trigger, TriggeredAbility, ZoneName,
};
use crate::ir::{RestOrder, TakeSpec};

/// Ability words (CR 207.2c): no rules meaning, so the parser drops them.
const ABILITY_WORDS: [&str; 59] = [
    "adamant",
    "addendum",
    "alliance",
    "battalion",
    "bloodrush",
    "celebration",
    "channel",
    "chroma",
    "cohort",
    "constellation",
    "converge",
    "council's dilemma",
    "coven",
    "delirium",
    "descend 4",
    "descend 8",
    "disappear",
    "domain",
    "eerie",
    "eminence",
    "enrage",
    "fateful hour",
    "fathomless descent",
    "ferocious",
    "flurry",
    "formidable",
    "grandeur",
    "hellbent",
    "heroic",
    "imprint",
    "infusion",
    "inspired",
    "join forces",
    "kinship",
    "landfall",
    "lieutenant",
    "magecraft",
    "metalcraft",
    "morbid",
    "opus",
    "pack tactics",
    "paradox",
    "parley",
    "radiance",
    "raid",
    "rally",
    "renew",
    "repartee",
    "revolt",
    "secret council",
    "spell mastery",
    "strive",
    "survival",
    "sweep",
    "tempting offer",
    "threshold",
    "undergrowth",
    "valiant",
    "will of the council",
];

/// The parse of one face.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsedFace {
    pub abilities: Vec<Ability>,
    /// One entry per input line: the normalized line and whether it parsed
    /// (and, for [`parse_face_checked`], passed the renderer lint).
    pub lines: Vec<(String, bool)>,
    /// Lines that parsed but whose rendering didn't match (checked parses only).
    pub lint_failures: Vec<String>,
}

impl ParsedFace {
    pub fn complete(&self) -> bool {
        self.lines.iter().all(|(_, ok)| *ok)
    }
}

/// Parses one face's reminder-stripped text. `is_spell` = instant or sorcery
/// (its non-ability lines form the spell ability).
pub fn parse_face(text: &str, name: &str, is_spell: bool) -> ParsedFace {
    parse_face_with(text, name, is_spell, false)
}

/// Like [`parse_face`], but a line counts as parsed only if rendering its IR
/// matches the line (the mandatory renderer lint, ADR-0007).
pub fn parse_face_checked(text: &str, name: &str, is_spell: bool) -> ParsedFace {
    parse_face_with(text, name, is_spell, true)
}

/// "choose one —" and its kin: the number of modes to choose.
fn modal_header(line: &str) -> Option<(u32, Option<u32>)> {
    match line.trim_end_matches(' ') {
        "choose one —" => Some((1, Some(1))),
        "choose one or both —" => Some((1, Some(2))),
        "choose two —" => Some((2, Some(2))),
        "choose one or more —" => Some((1, None)),
        _ => None,
    }
}

/// "choose three. you may choose the same mode more than once.": the
/// number of modes, any of them chosen more than once (CR 700.2d).
fn repeat_header(line: &str) -> Option<u32> {
    let n = line
        .trim_end()
        .strip_prefix("choose ")?
        .strip_suffix(". you may choose the same mode more than once.")?;
    match n {
        "two" => Some(2),
        "three" => Some(3),
        "four" => Some(4),
        _ => None,
    }
}

/// A modal spell: the header at `lines[i]` and its "• " mode lines (CR
/// 700.2). Returns the spell line and how many lines it used; `None` if any
/// mode doesn't parse (or, with `lint`, doesn't render back).
fn modal_spell(lines: &[String], i: usize, lint: bool) -> Option<(LineIr, usize)> {
    if lines[i].trim_end() == "spree" {
        return spree_spell(lines, i, lint);
    }
    // "choose three. you may choose the same mode more than once." (CR 700.2d)
    if let Some(n) = repeat_header(&lines[i]) {
        let (targets, mut effect, used) = modal_modes(lines, i, n, Some(n), lint, Ctx::default())?;
        if let Effect::Modal { repeat, .. } = &mut effect {
            *repeat = true;
        }
        return Some((LineIr::Spell(targets, effect), used));
    }
    // "choose one. if you control a commander as you cast ~, you may choose
    // both instead." (Jeska's Will; CR 700.2): a higher maximum if the
    // condition holds as it's cast.
    if let Some(cond) = lines[i]
        .trim_end()
        .strip_prefix("choose one. if ")
        .and_then(|r| r.strip_suffix(", you may choose both instead."))
    {
        let cond = cond.strip_suffix(" as you cast ~").unwrap_or(cond);
        // "you control an artifact and an enchantment" (Soul Transfer):
        // both are "you control".
        let cond = match cond.split_once(" and ") {
            Some((a, b))
                if a.starts_with("you control ")
                    && !b.starts_with("you control ")
                    && !b.starts_with("an opponent controls ") =>
            {
                format!("{a} and you control {b}")
            }
            _ => cond.to_owned(),
        };
        let condition = if cond == "you control a commander" {
            Condition::ControlCommander
        } else {
            free_cast_condition(&cond)?
        };
        let (targets, mut effect, used) = modal_modes(lines, i, 1, Some(1), lint, Ctx::default())?;
        if let Effect::Modal { max_if, .. } = &mut effect {
            *max_if = Some(Box::new(crate::ir::MaxIf { condition, max: 2 }));
        }
        return Some((LineIr::Spell(targets, effect), used));
    }
    let (min, max) = modal_header(&lines[i])?;
    let (targets, effect, used) = modal_modes(lines, i, min, max, lint, Ctx::default())?;
    Some((LineIr::Spell(targets, effect), used))
}

/// A spree spell: "Spree" and its "+ [cost] — [effect]" modes (CR
/// 702.172a): choose one or more modes, paying each chosen mode's cost as an
/// additional cost.
fn spree_spell(lines: &[String], i: usize, lint: bool) -> Option<(LineIr, usize)> {
    let mut ctx = Ctx::default();
    let mut modes = Vec::new();
    let mut mode_costs = Vec::new();
    let mut j = i + 1;
    while let Some(body) = lines.get(j).and_then(|l| l.strip_prefix("+ ")) {
        let (cost_text, text) = body.split_once(" — ")?;
        let cost = cost_list(cost_text)?;
        let text = text.trim_end_matches('.');
        let e = effect_text(text, &mut ctx)?;
        if lint
            && !(crate::render::matches(&crate::render::render_effect(&e, &ctx.targets), text)
                && crate::render::matches(&crate::render::render_costs(&cost), cost_text))
        {
            return None;
        }
        modes.push(e);
        mode_costs.push(cost);
        j += 1;
    }
    if modes.len() < 2 {
        return None;
    }
    let max = u32::try_from(modes.len()).ok()?;
    Some((
        LineIr::Spell(
            ctx.targets,
            Effect::Modal {
                min: 1,
                max,
                modes,
                max_if: None,
                mode_costs,
                repeat: false,
            },
        ),
        j - i,
    ))
}

/// The "• " mode lines after the header at `lines[i]`, as one modal effect
/// with shared target slots (CR 700.2). Returns the lines used, header
/// included.
fn modal_modes(
    lines: &[String],
    i: usize,
    min: u32,
    max: Option<u32>,
    lint: bool,
    mut ctx: Ctx,
) -> Option<(Vec<TargetSpec>, Effect, usize)> {
    let mut modes = Vec::new();
    let mut j = i + 1;
    while let Some(body) = lines.get(j).and_then(|l| l.strip_prefix("• ")) {
        let text = body.trim_end_matches('.');
        // A mode's name ("• heckle — tap target creature") is a flavor word
        // with no rules meaning (CR 207.2d).
        let text = match text.split_once(" — ") {
            Some((name, rest))
                if name.split(' ').count() <= 4
                    && name
                        .chars()
                        .all(|ch| ch.is_alphabetic() || matches!(ch, ' ' | '\'' | '-')) =>
            {
                rest
            }
            _ => text,
        };
        let e = effect_text(text, &mut ctx)?;
        if lint && !crate::render::matches(&crate::render::render_effect(&e, &ctx.targets), text) {
            return None;
        }
        modes.push(e);
        j += 1;
    }
    if modes.len() < 2 {
        return None;
    }
    let max = max.unwrap_or(u32::try_from(modes.len()).unwrap_or(1));
    Some((
        ctx.targets,
        Effect::Modal {
            min,
            max,
            modes,
            max_if: None,
            mode_costs: Vec::new(),
            repeat: false,
        },
        j - i,
    ))
}

/// "When ~ enters, choose one —" and its "• " modes: a modal triggered
/// ability (CR 700.2b, 603.3c).
fn modal_trigger(lines: &[String], i: usize, lint: bool) -> Option<(LineIr, usize)> {
    let line = &lines[i];
    let (head, header) = line.rsplit_once(", ")?;
    let (min, max) = modal_header(header)?;
    let mut c = Cur::new(head);
    if !(c.lit("when ") || c.lit("whenever ") || c.lit("at ")) {
        return None;
    }
    let trigger = trigger_phrase(c.s)?;
    // The modes are a triggered ability's effect: "that land" is the
    // triggering object.
    let ctx = Ctx {
        trigger: true,
        about_other: trigger_about_other(&trigger),
        about_either: trigger_about_either(&trigger),
        ..Ctx::default()
    };
    let (targets, effect, used) = modal_modes(lines, i, min, max, lint, ctx)?;
    let a = Ability::Triggered(TriggeredAbility {
        trigger,
        condition: None,
        targets,
        effect,
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
    });
    if lint
        && let Ability::Triggered(t) = &a
        && !crate::render::matches(
            &format!("{}, {header}", crate::render::render_trigger(&t.trigger)),
            line,
        )
    {
        return None;
    }
    Some((LineIr::Abilities(vec![a]), used))
}

fn parse_face_with(text: &str, name: &str, is_spell: bool, lint: bool) -> ParsedFace {
    let mut out = ParsedFace::default();
    let mut spell: Option<SpellAbility> = None;
    let mut extra_costs: Vec<CostPart> = Vec::new();
    let mut per_target: Vec<CostPart> = Vec::new();
    let mut cost_options: Vec<Vec<CostPart>> = Vec::new();
    let mut reduction: Option<Quantity> = None;
    let mut alt_costs: Vec<CostPart> = Vec::new();
    let mut overload: Option<(Vec<CostPart>, usize)> = None;
    let mut awaken: Option<(u32, Vec<CostPart>, usize)> = None;
    let mut cleave: Option<(Vec<CostPart>, usize)> = None;
    // CR 702.148a: a cleave card's bracketed words are part of its normal
    // text; the cleaved text (without them) is parsed for its cleave cost.
    let has_cleave = text.lines().any(|l| l.trim().starts_with("Cleave {"));
    let mut bestow: Option<Vec<CostPart>> = None;
    let mut free_if: Option<Condition> = None;
    let mut cast_only: Option<Condition> = None;
    let mut cond_alt: Vec<crate::ir::AltCost> = Vec::new();
    let all: Vec<String> = text
        .lines()
        .map(|raw| {
            if has_cleave {
                normalize_line(&raw.replace(['[', ']'], ""), name)
            } else {
                normalize_line(raw, name)
            }
        })
        .filter(|l| !l.is_empty())
        .collect();
    // "Morbid — That creature gets -13/-13 until end of turn instead if a
    // creature died this turn" (Tragic Slip): an "instead" line of a spell
    // replaces the line before it (CR 608.2c), so they're read together.
    let mut all = all;
    if is_spell {
        let mut i = 1;
        while i < all.len() {
            let l = &all[i];
            // Not a replacement effect ("if ~ would be put into a graveyard
            // …, … instead", Nexus of Fate; CR 614.1a).
            // "Metalcraft — If you control three or more artifacts, exile
            // that creature" (Dispatch) acts on the line before's target.
            let instead = !l.contains(" would ")
                && ((l.contains(" instead if ") && !l.starts_with("if "))
                    || (l.starts_with("if ")
                        && (l.ends_with(" instead.") || l.ends_with(" that creature."))));
            let prev = &all[i - 1];
            if instead && prev.ends_with('.') && !prev.contains(": ") && !prev.starts_with("kicker")
            {
                let merged = format!("{prev} {l}");
                all[i - 1] = merged;
                all.remove(i);
            } else {
                i += 1;
            }
        }
    }
    // A Class's current level bar (CR 716.2): abilities after "{cost}: level
    // N" exist only at level N or higher.
    let mut class_level: u32 = 1;
    let mut i = 0;
    while i < all.len() {
        let line = all[i].clone();
        i += 1;
        // "{2}{R}: Level 2" (CR 716.2a): activate only if this Class is level
        // N-1 and only as a sorcery.
        if let Some((cost, n)) = line.split_once(": level ").and_then(|(cost, n)| {
            let n = n.trim_end_matches('.').parse::<u32>().ok()?;
            (n == class_level + 1).then_some(())?;
            Some((cost_list(cost)?, n))
        }) {
            let below = Condition::Not(Box::new(Condition::ClassLevelAtLeast(n)));
            out.abilities.push(Ability::Activated(ActivatedAbility {
                cost,
                targets: Vec::new(),
                effect: Effect::SetClassLevel(n),
                timing: Timing::Sorcery,
                condition: Some(if n == 2 {
                    below
                } else {
                    Condition::All(vec![Condition::ClassLevelAtLeast(n - 1), below])
                }),
                once_per_turn: false,
                max_per_turn: 0,
                power_up: false,
                zone: None,
                cost_reduction: None,
                x_min: None,
            }));
            class_level = n;
            out.lines.push((line, true));
            continue;
        }
        // "If an opponent controls an Island and you control a Mountain, you
        // may cast this spell without paying its mana cost" (CR 118.9).
        if let Some(cond) = line
            .strip_prefix("if ")
            .and_then(|r| r.strip_suffix(", you may cast ~ without paying its mana cost."))
            .and_then(free_cast_condition)
        {
            free_if = Some(cond);
            out.lines.push((line, true));
            continue;
        }
        // "If an opponent cast a blue spell this turn, you may pay {R}
        // rather than pay this spell's mana cost" (Ricochet Trap; a
        // conditional alternative cost, CR 118.9).
        if let Some(rest) = line.strip_prefix("if an opponent cast a ")
            && let Some((color, tail)) = rest.split_once(" spell this turn, you may pay ")
            && let Some((_, letter)) = COLORS.iter().find(|(w, _)| *w == color)
            && let Some(cost) = tail
                .strip_suffix(" rather than pay ~'s mana cost.")
                .and_then(cost_list)
            && cost.iter().all(|p| matches!(p, CostPart::Mana(_)))
        {
            cond_alt.push(crate::ir::AltCost {
                cost,
                condition: Some(Condition::AtLeast(
                    Quantity::Expr(QuantityExpr::SpellsCastThisTurn {
                        by: PlayerRel::Opponent,
                        color: Some((*letter).to_owned()),
                        types: Vec::new(),
                    }),
                    Quantity::Fixed(1),
                )),
                effect: None,
                evoke: false,
                bestow: false,
                awaken: false,
            });
            out.lines.push((line, true));
            continue;
        }
        // "Bestow {3}{W}" (CR 702.103a): an alternative cost; cast this way
        // it's an Aura spell with enchant creature.
        if !is_spell
            && let Some(rest) = line.strip_prefix("bestow ")
            && let Some(cost) = cost_list(rest.trim_end_matches('.'))
            && (!lint
                || crate::render::matches(
                    &format!("bestow {}", crate::render::render_costs(&cost)),
                    &line,
                ))
        {
            bestow = Some(cost);
            out.lines.push((line, true));
            continue;
        }
        // "Cleave {4}{U}{U}{R}" (CR 702.148a): an alternative cost whose spell
        // is the text without its bracketed words.
        if is_spell
            && has_cleave
            && let Some(rest) = line.strip_prefix("cleave ")
            && let Some(cost) = cost_list(rest.trim_end_matches('.'))
        {
            cleave = Some((cost, out.lines.len()));
            out.lines.push((line, true));
            continue;
        }
        // "Awaken 3—{5}{B}" (CR 702.113a): the rider is added once the
        // spell's text is known.
        if is_spell
            && let Some(rest) = line.strip_prefix("awaken ")
            && let Some((n, cost_text)) = rest.trim_end_matches('.').split_once('—')
            && let Ok(n) = n.trim().parse::<u32>()
            && let Some(cost) = cost_list(cost_text.trim())
        {
            awaken = Some((n, cost, out.lines.len()));
            out.lines.push((line, true));
            continue;
        }
        // "Overload {2}{U}" (CR 702.96a): the alternative effect is built once
        // the spell's text is known.
        if is_spell
            && let Some(rest) = line.strip_prefix("overload ")
            && let Some(cost) = cost_list(rest.trim_end_matches('.'))
        {
            overload = Some((cost, out.lines.len()));
            out.lines.push((line, true));
            continue;
        }
        // "You may sacrifice a Mountain rather than pay this spell's mana
        // cost" (an alternative cost, CR 118.9).
        if let Some(rest) = line.strip_prefix("you may ")
            && let Some(cost_text) = rest.strip_suffix(" rather than pay ~'s mana cost.")
            && let Some(mut cost) = alt_cost_text(cost_text)
        {
            alt_costs.append(&mut cost);
            out.lines.push((line, true));
            continue;
        }
        // Strive: "~ costs {2}{w} more to cast for each target beyond the
        // first" (Ajani's Presence; CR 601.2f): mana, on an instant or
        // sorcery.
        if is_spell
            && per_target.is_empty()
            && let Some(cost) = line
                .trim_end_matches('.')
                .strip_prefix("~ costs ")
                .and_then(|r| r.strip_suffix(" more to cast for each target beyond the first"))
                .and_then(cost_list)
                .filter(|c| !c.is_empty() && c.iter().all(|p| matches!(p, CostPart::Mana(_))))
        {
            per_target = cost;
            out.lines.push((line, true));
            continue;
        }
        // "Cast this spell only during combat" (CR 601.3); a permanent
        // card's restriction rides on its own spell ability (Illusory
        // Angel: "cast ~ only if you've cast another spell this turn").
        if cast_only.is_none()
            && let Some(c) = line
                .strip_prefix("cast ~ only ")
                .and_then(|r| r.strip_suffix('.'))
                .and_then(cast_window)
        {
            cast_only = Some(c);
            out.lines.push((line, true));
            continue;
        }
        // "This spell costs {X} less to cast, where X is the greatest power
        // among creatures you control" (The Great Henge; CR 601.2f, 107.3):
        // generic mana only.
        if reduction.is_none()
            && let Some(rest) = line
                .trim_end_matches('.')
                .strip_prefix("~ costs {x} less to cast, where x is ")
        {
            let ctx = Ctx::default();
            let mut c = Cur::new(rest);
            if let Some(q @ Quantity::Expr(_)) = equal_qty(&mut c, &ctx)
                && c.done()
            {
                reduction = Some(q);
                out.lines.push((line, true));
                continue;
            }
        }
        // "This spell costs {1} less to cast for each attacking creature you
        // control" (Embercleave; CR 601.2f): generic mana only.
        if reduction.is_none()
            && let Some(rest) = line.trim_end_matches('.').strip_prefix("~ costs {")
            && let Some((n, tail)) = rest.split_once("} less to cast for each ")
            && let Ok(n) = n.parse::<i64>()
            && n >= 1
        {
            // "for each creature on the battlefield": anyone's.
            let mut c = Cur::new(tail.strip_suffix(" on the battlefield").unwrap_or(tail));
            if let Some(q) = for_each_qty(&mut c)
                && c.done()
            {
                let q = Quantity::Expr(q);
                reduction = Some(if n == 1 {
                    q
                } else {
                    Quantity::Expr(QuantityExpr::Times(Box::new(q), n))
                });
                out.lines.push((line, true));
                continue;
            }
        }
        // "This spell costs {3} less to cast if you control a creature with
        // power 4 or greater" (Bolt Bend; CR 601.2f): N if you control one.
        if reduction.is_none()
            && let Some(rest) = line.trim_end_matches('.').strip_prefix("~ costs {")
            && let Some((n, tail)) = rest.split_once("} less to cast if you control ")
            && let Ok(n) = n.parse::<i64>()
            && n >= 1
        {
            let mut c = Cur::new(tail);
            if (c.lit("a ") || c.lit("an "))
                && let Some((mut f, false)) = filter(&mut c)
                && c.done()
                && f.controller == PlayerRel::Any
            {
                f.controller = PlayerRel::You;
                reduction = Some(Quantity::Expr(QuantityExpr::IfAtLeast {
                    value: Box::new(Quantity::Expr(QuantityExpr::Count(f))),
                    at_least: 1,
                    then: Box::new(Quantity::Fixed(n)),
                    otherwise: Box::new(Quantity::Fixed(0)),
                }));
                out.lines.push((line, true));
                continue;
            }
        }
        // "This spell costs {2} less to cast if you've cast another spell
        // this turn" (Rally the Monastery; CR 601.2f): its total cost is
        // worked out before it becomes cast (CR 601.2i), so only earlier
        // spells count.
        if reduction.is_none()
            && let Some(rest) = line.trim_end_matches('.').strip_prefix("~ costs {")
            && let Some((n, "")) =
                rest.split_once("} less to cast if you've cast another spell this turn")
            && let Ok(n) = n.parse::<i64>()
            && n >= 1
        {
            reduction = Some(Quantity::Expr(QuantityExpr::IfAtLeast {
                value: Box::new(Quantity::Expr(QuantityExpr::SpellsCastThisTurn {
                    by: PlayerRel::You,
                    color: None,
                    types: Vec::new(),
                })),
                at_least: 1,
                then: Box::new(Quantity::Fixed(n)),
                otherwise: Box::new(Quantity::Fixed(0)),
            }));
            out.lines.push((line, true));
            continue;
        }
        // Morbid: "This spell costs {3} less to cast if a creature died this
        // turn" (Purple Worm; CR 601.2f, 700.4).
        if reduction.is_none()
            && let Some(rest) = line.trim_end_matches('.').strip_prefix("~ costs {")
            && let Some((n, cond)) = rest.split_once("} less to cast if ")
            && let Ok(n) = n.parse::<i64>()
            && n >= 1
            && let Some(Condition::AtLeast(value, Quantity::Fixed(at_least))) =
                activation_condition(cond)
            && matches!(
                value,
                Quantity::Expr(QuantityExpr::CreaturesDiedThisTurn(_))
            )
        {
            reduction = Some(Quantity::Expr(QuantityExpr::IfAtLeast {
                value: Box::new(value),
                at_least,
                then: Box::new(Quantity::Fixed(n)),
                otherwise: Box::new(Quantity::Fixed(0)),
            }));
            out.lines.push((line, true));
            continue;
        }
        // "This spell costs {2} less to cast if it targets a black permanent"
        // (Bouncer's Beatdown; CR 601.2f): its first target slot.
        if reduction.is_none()
            && let Some(rest) = line.trim_end_matches('.').strip_prefix("~ costs {")
            && let Some((n, tail)) = rest.split_once("} less to cast if it targets ")
            && let Ok(n) = n.parse::<i64>()
            && n >= 1
        {
            let mut c = Cur::new(tail);
            if (c.lit("a ") || c.lit("an "))
                && let Some((f, false)) = filter(&mut c)
                && c.done()
            {
                reduction = Some(Quantity::Expr(QuantityExpr::IfTargets {
                    target: 0,
                    filter: f,
                    then: Box::new(Quantity::Fixed(n)),
                }));
                out.lines.push((line, true));
                continue;
            }
        }
        // "Affinity for artifacts" (CR 702.41a): this spell costs {1} less for
        // each artifact you control.
        if line == "affinity for artifacts" {
            reduction = Some(Quantity::Expr(QuantityExpr::Count(ObjectFilter {
                types: vec!["artifact".into()],
                controller: PlayerRel::You,
                ..ObjectFilter::default()
            })));
            out.lines.push((line, true));
            continue;
        }
        // "As an additional cost to cast this spell, you may sacrifice any
        // number of artifacts and/or creatures. This spell costs {2} less to
        // cast for each permanent sacrificed this way and {2} less to cast for
        // each other artifact or creature you've sacrificed this turn"
        // (Dargo; CR 601.2b, 601.2f). The number is announced like X.
        if reduction.is_none()
            && let Some((cost, reduce)) = sacrifice_any_number(&line, lint)
        {
            extra_costs.push(cost);
            reduction = Some(reduce);
            out.lines.push((line, true));
            continue;
        }
        // "As an additional cost to cast this spell, …" (CR 601.2b, 118.8);
        // permanent spells too (Goremand).
        if let Some(rest) = line.strip_prefix("as an additional cost to cast ~, ")
            && let Some(cost) = cost_list(rest.trim_end_matches('.'))
            && (!lint
                || crate::render::matches(
                    &format!(
                        "as an additional cost to cast ~, {}",
                        crate::render::render_costs(&cost)
                    ),
                    &line,
                ))
        {
            extra_costs.extend(cost);
            out.lines.push((line, true));
            continue;
        }
        // "As an additional cost to cast this spell, discard a card or pay 3
        // life" (one of the two, CR 601.2b).
        if let Some(rest) = line.strip_prefix("as an additional cost to cast ~, ")
            && let Some((a, b)) = rest.trim_end_matches('.').split_once(" or ")
            && let (Some(a), Some(b)) = (cost_list(a), cost_list(b))
            && (!lint
                || crate::render::matches(
                    &format!(
                        "as an additional cost to cast ~, {} or {}",
                        crate::render::render_costs(&a),
                        crate::render::render_costs(&b)
                    ),
                    &line,
                ))
        {
            cost_options = vec![a, b];
            out.lines.push((line, true));
            continue;
        }
        let modal = if is_spell {
            modal_spell(&all, i - 1, lint)
        } else {
            modal_trigger(&all, i - 1, lint)
        };
        let parsed = match modal {
            Some((ir, used)) => {
                for l in &all[i..i - 1 + used] {
                    out.lines.push((l.clone(), true));
                }
                i += used - 1;
                Some(ir)
            }
            None => parse_line(&line, is_spell),
        };
        let modal_parsed = matches!(&parsed, Some(LineIr::Spell(_, Effect::Modal { .. })))
            || matches!(&parsed, Some(LineIr::Abilities(a))
                if matches!(a.as_slice(), [Ability::Triggered(t)] if matches!(t.effect, Effect::Modal { .. })));
        if lint
            && !modal_parsed
            && let Some(ir) = &parsed
            && !crate::render::matches(&crate::render::render_line(ir), &line)
        {
            out.lint_failures.push(line.clone());
            out.lines.push((line, false));
            continue;
        }
        match parsed {
            Some(LineIr::Abilities(a)) if class_level > 1 => {
                // CR 716.2: this level's abilities exist only at that level.
                let level = Condition::ClassLevelAtLeast(class_level);
                let gate = |c: &mut Option<Condition>| {
                    *c = Some(match c.take() {
                        None => level.clone(),
                        Some(prev) => Condition::All(vec![level.clone(), prev]),
                    });
                };
                let mut ok = true;
                for mut ab in a {
                    match &mut ab {
                        Ability::Static(s) => gate(&mut s.condition),
                        Ability::Triggered(t) => gate(&mut t.condition),
                        Ability::Activated(x) => gate(&mut x.condition),
                        Ability::Replacement(r) => gate(&mut r.condition),
                        _ => ok = false,
                    }
                    out.abilities.push(ab);
                }
                out.lines.push((line, ok));
            }
            Some(LineIr::Abilities(a)) => {
                out.abilities.extend(a);
                out.lines.push((line, true));
            }
            Some(LineIr::Spell(targets, effect)) => {
                let s = spell.get_or_insert_with(|| SpellAbility {
                    targets: Vec::new(),
                    effect: Effect::Seq(Vec::new()),
                    alternative_costs: Vec::new(),
                    additional_costs: Vec::new(),
                    additional_cost_options: Vec::new(),
                    flash_if_targets: None,
                    per_extra_target: Vec::new(),
                    cost_reduction: None,
                    cast_condition: None,
                });
                let offset = u8::try_from(s.targets.len()).unwrap_or(0);
                s.targets.extend(targets);
                let effect = shift_targets(effect, offset);
                s.effect = match std::mem::replace(&mut s.effect, Effect::Seq(Vec::new())) {
                    Effect::Seq(mut v) if !v.is_empty() || offset == 0 => {
                        v.push(effect);
                        if v.len() == 1 {
                            v.pop().unwrap_or(Effect::Seq(Vec::new()))
                        } else {
                            Effect::Seq(v)
                        }
                    }
                    prev => Effect::Seq(vec![prev, effect]),
                };
                out.lines.push((line, true));
            }
            None => out.lines.push((line, false)),
        }
    }
    // A permanent card's cost reduction lives on a spell ability of its own.
    if spell.is_none()
        && (reduction.is_some()
            || !alt_costs.is_empty()
            || bestow.is_some()
            || free_if.is_some()
            || !cond_alt.is_empty()
            || !extra_costs.is_empty()
            || !cost_options.is_empty()
            || cast_only.is_some())
    {
        spell = Some(SpellAbility {
            targets: Vec::new(),
            effect: Effect::Seq(Vec::new()),
            alternative_costs: Vec::new(),
            additional_costs: Vec::new(),
            additional_cost_options: Vec::new(),
            flash_if_targets: None,
            per_extra_target: Vec::new(),
            cost_reduction: None,
            cast_condition: None,
        });
    }
    // CR 607.2a: "the exiled card" in one ability names what another of this
    // card's abilities exiles (Oblivion Ring, Journey to Nowhere).
    let refers = out
        .abilities
        .iter()
        .any(|a| serde_json::to_string(a).is_ok_and(|j| j.contains(r#""remembered":"exiled""#)));
    let spell_refers = spell.as_ref().is_some_and(|s| {
        serde_json::to_string(&s.effect).is_ok_and(|j| j.contains(r#""remembered":"exiled""#))
    });
    // "~ is the chosen type in addition to its other types" on a card that
    // chooses a basic land type adds that land type (Thran Portal; CR 305.7).
    if out.abilities.iter().any(|a| {
        matches!(
            a,
            Ability::AsEnters {
                choose: ChoiceSpec::BasicLandType,
                ..
            }
        )
    }) {
        for a in &mut out.abilities {
            if let Ability::Static(StaticAbility {
                effect:
                    e @ StaticEffect::AddCreatureTypes {
                        chosen: Some(_),
                        outside: false,
                        ..
                    },
                condition: None,
            }) = a
                && matches!(e, StaticEffect::AddCreatureTypes { affected, .. } if affected.this)
            {
                *e = StaticEffect::LandType {
                    affected: ObjectFilter {
                        this: true,
                        ..ObjectFilter::default()
                    },
                    land_type: "chosen".into(),
                    replace: false,
                };
            }
        }
    }
    if refers || spell_refers {
        for a in &mut out.abilities {
            match a {
                Ability::Triggered(t) => link_exiles(&mut t.effect),
                Ability::Activated(x) => link_exiles(&mut x.effect),
                _ => {}
            }
        }
        if let Some(s) = &mut spell {
            link_exiles(&mut s.effect);
        }
    }
    match spell {
        Some(mut s) => {
            s.additional_costs = extra_costs;
            s.per_extra_target = per_target;
            s.additional_cost_options = cost_options;
            s.cost_reduction = reduction;
            s.cast_condition = cast_only;
            if !alt_costs.is_empty() {
                s.alternative_costs.push(crate::ir::AltCost {
                    cost: alt_costs,
                    condition: None,
                    effect: None,
                    evoke: false,
                    bestow: false,
                    awaken: false,
                });
            }
            s.alternative_costs.append(&mut cond_alt);
            if let Some(cond) = free_if {
                s.alternative_costs.push(crate::ir::AltCost {
                    cost: Vec::new(),
                    condition: Some(cond),
                    effect: None,
                    evoke: false,
                    bestow: false,
                    awaken: false,
                });
            }
            if let Some(cost) = bestow {
                s.alternative_costs.push(crate::ir::AltCost {
                    cost,
                    condition: None,
                    effect: None,
                    evoke: false,
                    bestow: true,
                    awaken: false,
                });
            }
            if let Some((cost, line)) = cleave {
                let cleaved = remove_bracketed(text);
                let alt = parse_face_with(&cleaved, name, is_spell, lint);
                let alt_spell = alt.abilities.iter().find_map(|a| match a {
                    Ability::Spell(x) => Some(x.clone()),
                    _ => None,
                });
                // The alternative effect stands in without targets (as
                // overload's does), so only targetless spells are taken.
                match alt_spell {
                    Some(x)
                        if alt.lines.iter().all(|(_, ok)| *ok)
                            && x.targets.is_empty()
                            && s.targets.is_empty() =>
                    {
                        s.alternative_costs.push(crate::ir::AltCost {
                            cost,
                            condition: None,
                            effect: Some(x.effect),
                            evoke: false,
                            bestow: false,
                            awaken: false,
                        });
                    }
                    _ => {
                        if let Some(l) = out.lines.get_mut(line) {
                            l.1 = false;
                        }
                    }
                }
            }
            if let Some((cost, line)) = overload {
                match overload_effect(&s.effect, &s.targets) {
                    Some(effect) => s.alternative_costs.push(crate::ir::AltCost {
                        cost,
                        condition: None,
                        effect: Some(effect),
                        evoke: false,
                        bestow: false,
                        awaken: false,
                    }),
                    None => {
                        if let Some(l) = out.lines.get_mut(line) {
                            l.1 = false;
                        }
                    }
                }
            }
            if let Some((n, cost, line)) = awaken {
                match awaken_rider(n, &s.targets) {
                    Some((rider, spec)) => {
                        s.targets.push(spec);
                        let body = std::mem::replace(&mut s.effect, Effect::Seq(Vec::new()));
                        s.effect = Effect::Seq(vec![
                            body,
                            Effect::If {
                                condition: Condition::Awakened,
                                then: Box::new(rider),
                                otherwise: None,
                            },
                        ]);
                        s.alternative_costs.push(crate::ir::AltCost {
                            cost,
                            condition: None,
                            effect: None,
                            evoke: false,
                            bestow: false,
                            awaken: true,
                        });
                    }
                    None => {
                        if let Some(l) = out.lines.get_mut(line) {
                            l.1 = false;
                        }
                    }
                }
            }
            if is_spell {
                other_means_target(&mut s);
            }
            out.abilities.push(Ability::Spell(s));
        }
        // An additional cost with no spell ability to carry it.
        None if !extra_costs.is_empty() => out.lines.push(("<additional cost>".into(), false)),
        None => {}
    }
    if text.contains(" named ") {
        restore_token_names(&mut out.abilities, text, name);
    }
    out
}

/// Awaken N's spell ability (CR 702.113a): "put N +1/+1 counters on target
/// land you control. That land becomes a 0/0 Elemental creature with haste.
/// It's still a land." Returns the rider and its target slot, which is
/// chosen only if the awaken cost is paid (CR 702.113b).
fn awaken_rider(n: u32, targets: &[TargetSpec]) -> Option<(Effect, TargetSpec)> {
    let mut ctx = Ctx {
        targets: targets.to_vec(),
        spell: true,
        ..Ctx::default()
    };
    let put = effect_text(
        &format!("put {n} +1/+1 counters on target land you control"),
        &mut ctx,
    )?;
    let Effect::PutCounters { what, .. } = &put else {
        return None;
    };
    let what = what.clone();
    if ctx.targets.len() != targets.len() + 1 {
        return None;
    }
    let mut spec = ctx.targets.pop()?;
    spec.when = Some(Condition::Awakened);
    let becomes = Effect::Become {
        what: what.clone(),
        base_pt: Some([0, 0]),
        add_subtypes: vec!["Elemental".into()],
        add_types: vec!["creature".into()],
        remove_types: Vec::new(),
        permanent: true,
        colors: None,
        x_pt: false,
        all_creature_types: false,
    };
    let haste = Effect::GainKeywordForever {
        what,
        keyword: Keyword::Haste,
    };
    Some((Effect::Seq(vec![put, becomes, haste]), spec))
}

/// The word-by-word title case the token parser gives a name it read from
/// lowercased text.
fn title_words(n: &str) -> String {
    n.split(' ')
        .map(|w| {
            let mut ch = w.chars();
            ch.next()
                .map(|f| f.to_uppercase().chain(ch).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// "Target creature you control gets +2/+1 until end of turn. Each other
/// creature you control gets +1/+1" (Phalanx Tactics): a spell is never among
/// the permanents an "each other" set scans, so in a spell with one object
/// target its "other" means that target (CR 608.2c).
fn other_means_target(s: &mut SpellAbility) {
    fn walk(v: &mut serde_json::Value) -> bool {
        let mut changed = false;
        match v {
            serde_json::Value::Object(m) => {
                if let Some(serde_json::Value::Object(f)) = m.get_mut("all")
                    && f.get("other") == Some(&serde_json::Value::Bool(true))
                    && f.get("zone").is_none_or(|z| z == "battlefield")
                {
                    f.remove("other");
                    f.insert("not_target".into(), serde_json::Value::from(0));
                    changed = true;
                }
                for x in m.values_mut() {
                    changed |= walk(x);
                }
            }
            serde_json::Value::Array(a) => {
                for x in a {
                    changed |= walk(x);
                }
            }
            _ => {}
        }
        changed
    }
    if s.targets.len() != 1 || !matches!(s.targets[0].what, TargetKind::Object(_)) {
        return;
    }
    let Ok(mut v) = serde_json::to_value(&s.effect) else {
        return;
    };
    if walk(&mut v)
        && let Ok(e) = serde_json::from_value(v)
    {
        s.effect = e;
    }
}

/// "Create a 0/1 red Kobold creature token named Kobolds of Kher Keep"
/// (CR 111.4): the token's name is the printed text, so a name read from the
/// lowercased line ("Kobolds Of ~") is put back as printed.
fn restore_token_names(abilities: &mut Vec<Ability>, text: &str, card: &str) {
    let Ok(mut json) = serde_json::to_string(&*abilities) else {
        return;
    };
    let mut changed = false;
    for (_, rest) in text
        .match_indices(" named ")
        .map(|(i, _)| text.split_at(i + 7))
    {
        let printed = &rest[..rest.find(['.', ',', '"']).unwrap_or(rest.len())];
        if printed.is_empty() || printed.contains('\n') {
            continue;
        }
        // The parser read the line with the card's name, and its short name
        // ("Koma" in "Koma's Coil"; CR 201.5), as "~".
        let lower = if card.is_empty() {
            printed.to_lowercase()
        } else {
            normalize_line(printed, card)
        };
        let parsed = title_words(&lower);
        if parsed == printed {
            continue;
        }
        let (Ok(from), Ok(to)) = (
            serde_json::to_string(&parsed),
            serde_json::to_string(printed),
        ) else {
            continue;
        };
        let (from, to) = (format!("\"name\":{from}"), format!("\"name\":{to}"));
        if json.contains(&from) {
            json = json.replace(&from, &to);
            changed = true;
        }
    }
    if changed && let Ok(a) = serde_json::from_str(&json) {
        *abilities = a;
    }
}

/// "Until your next turn, [noncreature] spells your opponents cast cost {1}
/// more to cast", "… spells you cast cost {1} less to cast" (CR 601.2f,
/// 611.2b). Its own frame, outside the recursive effect parser's.
#[inline(never)]
fn temp_cost_change(text: &str) -> Option<Effect> {
    let rest = text.strip_prefix("until your next turn, ")?;
    for (mid, rel, more) in [
        (
            " spells your opponents cast cost {",
            PlayerRel::Opponent,
            true,
        ),
        (" spells you cast cost {", PlayerRel::You, false),
    ] {
        let padded = format!(" {rest}");
        let Some((spells, tail)) = padded.split_once(mid) else {
            continue;
        };
        let suffix = if more {
            "} more to cast"
        } else {
            "} less to cast"
        };
        let amount = tail.strip_suffix(suffix)?.parse::<u32>().ok()?;
        let spells = spells.trim();
        let mut f = if spells.is_empty() {
            ObjectFilter::default()
        } else {
            let probe_text = format!("{spells} spell");
            let mut c = Cur::new(&probe_text);
            let (f, false) = filter(&mut c)? else {
                return None;
            };
            if c.s != " spell" || f.controller != PlayerRel::Any {
                return None;
            }
            f
        };
        f.controller = rel;
        return Some(if more {
            Effect::CostMoreUntilYourNextTurn { spells: f, amount }
        } else {
            Effect::CostLessUntilYourNextTurn { spells: f, amount }
        });
    }
    None
}

/// "[effect], where x is that creature's power": its own frame, as the
/// recursive effect parser's frames stay small (debug stacks).
#[inline(never)]
fn where_x(sentence: &str, ctx: &mut Ctx) -> Option<Effect> {
    let (head, q) = sentence.rsplit_once(", where x is ")?;
    let effect = effect_text(head, ctx)?;
    let mut c = Cur::new(q);
    let x = equal_qty(&mut c, ctx)?;
    if !c.done() {
        return None;
    }
    // A mana ability's amount is read as it resolves (CR 605.1a): kept in
    // the mana itself so the ability stays a mana ability.
    if let Effect::AddMana {
        mana: ManaSpec::AnyOneColor(Quantity::Expr(QuantityExpr::X)),
        spend_only_on,
        for_abilities,
        also_abilities,
        uncounterable,
        to,
        keep_until_end_of_turn,
    } = effect
    {
        return Some(Effect::AddMana {
            mana: ManaSpec::AnyOneColor(x),
            spend_only_on,
            for_abilities,
            also_abilities,
            uncounterable,
            to,
            keep_until_end_of_turn,
        });
    }
    // "draw two cards, then amass zombies x, where x is the number of cards
    // in your hand" (Commence the Endgame): X is counted when the clause
    // that uses it happens (CR 608.2h), after the clauses before it.
    if let Effect::Seq(mut items) = effect {
        let uses_x = |e: &Effect| {
            serde_json::to_string(e)
                .unwrap_or_default()
                .contains(r#""x""#)
        };
        let first = items.iter().position(uses_x).unwrap_or(0);
        let mut tail = items.split_off(first);
        let inner = if tail.len() == 1 {
            tail.remove(0)
        } else {
            Effect::Seq(tail)
        };
        let wrapped = Effect::WithX {
            x,
            effect: Box::new(inner),
        };
        if items.is_empty() {
            return Some(wrapped);
        }
        items.push(wrapped);
        return Some(Effect::Seq(items));
    }
    Some(Effect::WithX {
        x,
        effect: Box::new(effect),
    })
}

/// "[create a number of] treasure tokens equal to …".
#[inline(never)]
/// "[permanent] endures N" (CR 701.63a): "you may [put N +1/+1 counters
/// on it]; if you don't, create an N/N white Spirit creature token".
pub(crate) fn endure(put: Effect, n: i32) -> Effect {
    Effect::IfDoes {
        who: PlayerRef::You,
        action: Box::new(put),
        then: Box::new(Effect::Seq(Vec::new())),
        otherwise: Some(Box::new(Effect::CreateToken {
            token: TokenSpec::Creature {
                power: n,
                toughness: n,
                colors: "W".into(),
                subtypes: vec!["Spirit".into()],
                keywords: Vec::new(),
                name: None,
                types: Vec::new(),
                abilities: Vec::new(),
            },
            count: Quantity::Fixed(1),
            controller: PlayerRef::You,
            attacking: false,
            tapped: false,
            remember: None,
        })),
    }
}

fn tokens_equal_to(c: &mut Cur, ctx: &mut Ctx) -> Option<Effect> {
    // "create a number of 1/1 red goblin creature tokens equal to ~'s
    // power" (Krenko, Tin Street Kingpin; CR 111.1).
    let mut probe = *c;
    if let Some(token) = creature_token(&mut probe, true)
        && probe.lit(" equal to ")
        && let Some(count) = equal_qty(&mut probe, ctx)
    {
        *c = probe;
        return Some(Effect::CreateToken {
            token,
            count,
            controller: PlayerRef::You,
            attacking: false,
            tapped: false,
            remember: None,
        });
    }
    let name = ["treasure", "clue", "food", "blood", "gold"]
        .iter()
        .find(|t| c.word(t))?;
    if !c.lit(" tokens equal to ") {
        return None;
    }
    let count = equal_qty(c, ctx)?;
    let mut cap = name.to_string();
    cap[..1].make_ascii_uppercase();
    Some(Effect::CreateToken {
        token: TokenSpec::Predefined(cap),
        count,
        controller: PlayerRef::You,
        attacking: false,
        tapped: false,
        remember: None,
    })
}

/// A cleave card's text without its cleave line and bracketed words
/// (CR 702.148a).
fn remove_bracketed(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut depth = 0u32;
    for ch in text.chars() {
        match ch {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out.lines()
        .filter(|l| !l.trim().starts_with("Cleave {"))
        .map(|l| l.trim_end().replace(" .", ".").replace("  ", " "))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether `line` names `short` (lowercase) capitalized and not at the start
/// of a sentence: a proper name ("Exile Balthor"), not a word ("Turn").
fn named_mid_sentence(line: &str, short: &str) -> bool {
    let mut chars = short.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let cap: String = first.to_uppercase().chain(chars).collect();
    line.match_indices(&cap).any(|(i, _)| {
        let before = line[..i].trim_end();
        !before.is_empty() && !before.ends_with(['.', ':', '—', '•', '"'])
    })
}

/// Whether `line` (as printed) starts with a flavor word: "Mystic Arcanum
/// — At the beginning of …", "Designed Only for Killing — Creatures your
/// opponents control get -1/-1" (CR 207.2d: no rules meaning). Only
/// title-case words before " — ": a Saga's chapter numbers ("II — When")
/// aren't, and neither are keywords written "[keyword] — [text]" (a Case's
/// "Solved", CR 719.3c; exhaust, boast, forecast, companion, …).
fn flavor_word(line: &str) -> bool {
    let Some((name, rest)) = line.trim().split_once(" — ") else {
        return false;
    };
    let minor = [
        "of", "the", "a", "an", "and", "to", "in", "on", "for", "with",
    ];
    let words: Vec<&str> = name.split(' ').collect();
    let keyword = [
        "Solved",
        "Visit",
        "Prize",
        "Exhaust",
        "Power-up",
        "Boast",
        "Forecast",
        "Companion",
        "Vivid",
        "Max speed",
        "Station",
    ];
    words.len() <= 5
        && !keyword.contains(&name)
        && name.chars().any(char::is_lowercase)
        && !name.contains(['{', '}', ':', '•', '"', '(', ')', '—'])
        && words
            .iter()
            .all(|w| minor.contains(w) || w.starts_with(char::is_uppercase))
        && !rest.is_empty()
}

/// Lowercases and replaces self-references with `~`.
/// "[objects] gain(s) [keywords] and get(s) +a/+b …" as "[objects] get(s)
/// +a/+b and gain(s) [keywords] …" (the same effects, CR 611.2a).
pub(crate) fn swap_gain_get(sentence: &str) -> Option<String> {
    for (gain, get) in [(" gains ", " and gets "), (" gain ", " and get ")] {
        let Some(i) = sentence.find(gain) else {
            continue;
        };
        let from = i + gain.len();
        let Some(j) = sentence[from..].find(get) else {
            continue;
        };
        let keywords = &sentence[from..from + j];
        if keywords.contains('"') || keywords.contains(" until ") || keywords.contains(". ") {
            continue;
        }
        let after = &sentence[from + j + get.len()..];
        let end = after.find([' ', ',', '.']).unwrap_or(after.len());
        let pt = &after[..end];
        if !(pt.starts_with('+') || pt.starts_with('-')) || !pt.contains('/') {
            continue;
        }
        return Some(format!(
            "{} {} {pt} and {} {keywords}{}",
            &sentence[..i],
            get.trim_start_matches(" and ").trim(),
            gain.trim(),
            &after[end..]
        ));
    }
    None
}

/// "until end of turn, [effect][, where x is …]" as "[effect] until end of
/// turn[, where x is …]", for effects that last until end of turn (not
/// "until end of turn, whenever …" or "…, you may …").
pub(crate) fn hoist_until_eot(sentence: &str) -> Option<String> {
    let (text, dot) = match sentence.strip_suffix('.') {
        Some(t) => (t, "."),
        None => (sentence, ""),
    };
    let rest = text.strip_prefix("until end of turn, ")?;
    if ["if ", "whenever ", "you ", "double ", "any ", "spells "]
        .iter()
        .any(|p| rest.starts_with(p))
        || rest.contains('"')
        || rest.contains(" until ")
    {
        return None;
    }
    let (body, tail) = match rest.split_once(", where x is ") {
        Some((b, w)) => (b, format!(", where x is {w}")),
        None => (rest, String::new()),
    };
    Some(format!("{body} until end of turn{tail}{dot}"))
}

/// `line` with each whole-word, capitalized `face` (a one-word card name)
/// replaced by "~", unless it's the verb of "[Name] target …".
fn replace_own_name(line: &str, face: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(i) = rest.find(face) {
        let before = rest[..i].chars().next_back();
        let after = &rest[i + face.len()..];
        let bounded = !before.is_some_and(char::is_alphanumeric)
            && !after.chars().next().is_some_and(char::is_alphanumeric);
        out.push_str(&rest[..i]);
        if bounded && !after.starts_with(" target") {
            out.push('~');
        } else {
            out.push_str(face);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

pub fn normalize_line(line: &str, name: &str) -> String {
    // A granted ability that names the granting card ("Equipped creature
    // has \"Whenever this creature attacks, you may sacrifice Spare
    // Dagger…\""): the name means that Equipment (CR 201.5), but "~" in a
    // granted ability is the creature that has it. Leave it unparsed.
    let guarded: String;
    let faces: Vec<&str> = name.split(" // ").filter(|f| !f.is_empty()).collect();
    let line = if line
        .split('"')
        .skip(1)
        .step_by(2)
        .any(|q| faces.iter().any(|f| q.contains(f)))
    {
        guarded = line
            .split('"')
            .enumerate()
            .map(|(i, seg)| {
                if i % 2 == 1 {
                    faces
                        .iter()
                        .fold(seg.to_owned(), |s, f| s.replace(f, "the granting card"))
                } else {
                    seg.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\"");
        guarded.as_str()
    } else {
        line
    };
    // A one-word name that's also a rules word (Lifelink, Regenerate,
    // Fight): only the capitalized name refers to the card, and not as a
    // verb ("Regenerate target creature"; CR 201.5).
    let single: Vec<&str> = name
        .split(" // ")
        .filter(|f| !f.contains(' ') && f.len() > 2)
        .collect();
    let mut pre = line.trim().to_owned();
    for face in &single {
        pre = replace_own_name(&pre, face);
    }
    let mut l = pre.to_lowercase();
    // Reminder text stripped from mid-sentence leaves a space before the
    // period: "you get {e}{e} (two energy counters)." (CR 207.2a).
    if l.contains(" .") {
        l = l.replace(" .", ".");
    }
    for face_orig in name.split(" // ") {
        let face_l = face_orig.to_lowercase();
        let face = face_l.as_str();
        if !face.is_empty() && !single.contains(&face_orig) {
            l = l.replace(face, "~");
        }
        if let Some((short, _)) = face.split_once(", ")
            && short.len() > 2
        {
            l = replace_word(&l, short, "~");
        } else if let Some((short, _)) = face.split_once(" of ")
            && short.len() > 2
            && (!short.contains(' ')
                || face_orig
                    .split_once(" of ")
                    .is_some_and(|(s, _)| line.contains(s)))
        {
            // "Loran of the Third Path" is "Loran" in its own text, and
            // "Rosie Cotton of South Lane" is "Rosie Cotton" (CR 201.5).
            l = replace_word(&l, short, "~");
        } else if let Some((short, _)) = face.split_once(" the ")
            && short.len() > 2
            && !short.contains(' ')
            && named_mid_sentence(line, short)
        {
            // "Balthor the Defiled" is "Balthor" (CR 201.5), but "Turn the
            // Tide" isn't "turn": only a capitalized name inside a sentence.
            l = replace_word(&l, short, "~");
        }
    }
    // "tap that creature and it doesn't untap during its controller's next
    // untap step" (Kashi-Tribe Warriors) is two sentences; so is "destroy
    // that creature. the creature can't be regenerated" (Mephitic Ooze).
    for (from, to) in [
        (
            "tap that creature and it doesn't untap during",
            "tap that creature. it doesn't untap during",
        ),
        (
            "tap that creature. that creature doesn't untap during",
            "tap that creature. it doesn't untap during",
        ),
        (
            "destroy that creature. the creature can't be regenerated",
            "destroy that creature. it can't be regenerated",
        ),
        // "create a 1/1 colorless eldrazi scion creature token. it has
        // \"sacrifice ~: add {c}.\"" is the token with that ability.
        (" creature token. it has \"", " creature token with \""),
        (" creature tokens. they have \"", " creature tokens with \""),
        // "for each other creature on the battlefield named ~" (Relentless
        // Rats): every player's, as "other creatures named ~".
        (
            "for each other creature on the battlefield named ~",
            "for each other creature named ~",
        ),
    ] {
        if l.contains(from) {
            l = l.replace(from, to);
        }
    }
    // "target creature gets +3/+3 until end of turn and must be blocked this
    // turn if able" (Compelled Duel): the same creature, as Enlarge's two
    // sentences say it. Only for one target: "each creature you control …"
    // (Joraga Invocation) has no "it".
    if l.starts_with("target creature ") && !l.contains(". ") {
        l = l.replace(
            " until end of turn and must be blocked this turn if able",
            " until end of turn. it must be blocked this turn if able",
        );
        // "target creature gets +1/+0 until end of turn and can't be
        // blocked this turn" (Distortion Strike).
        l = l.replace(
            " until end of turn and can't be blocked this turn",
            " until end of turn. it can't be blocked this turn",
        );
    }
    // "look at the top two cards … put one of them into your hand and the
    // other into your graveyard" (Tower Geist): "the other" of two is "the
    // rest".
    if l.contains("look at the top two cards") {
        l = l.replace(
            "put one of them into your hand and the other into your graveyard",
            "put one of them into your hand and the rest into your graveyard",
        );
    }
    // "exile up to two target creatures you control, then return those
    // cards to the battlefield under their owner's control" (Displace): each
    // card under its owner's control.
    l = l.replace(
        "then return those cards to the battlefield under their owner's control",
        "then return those cards to the battlefield under their owners' control",
    );
    // "the total life lost this way" says the same as "the life lost this
    // way" (Gray Merchant's two printings).
    l = l.replace("the total life lost this way", "the life lost this way");
    // "choose target artifact or enchantment. its owner shuffles it into
    // their library" (Deglamer): Zoyowa's Justice's wording.
    if let Some(what) = l
        .strip_prefix("choose target ")
        .and_then(|r| r.strip_suffix(". its owner shuffles it into their library."))
    {
        l = format!("the owner of target {what} shuffles it into their library.");
    }
    // "flying; fear" (Dust Elemental): older keyword lists use semicolons
    // (CR 702.1). Only when every part is a keyword.
    if l.contains("; ") {
        let commas = l.replace("; ", ", ");
        if keyword_line(&commas).is_some() {
            l = commas;
        }
    }
    // "creatures you control get +1/+1 until end of turn. untap them"
    // (Rallying Roar): the same creatures, all untapped as it resolves
    // (CR 608.2c).
    if l.starts_with("creatures you control get ") {
        for from in [
            " until end of turn. untap them",
            " until end of turn. untap those creatures",
        ] {
            l = l.replace(from, " until end of turn. untap all creatures you control");
        }
    }
    for this in [
        "this creature",
        "this artifact",
        "this enchantment",
        "this land",
        "this permanent",
        "this spell",
        "this card",
        "this planeswalker",
        "this battle",
        "this vehicle",
        "this equipment",
        "this aura",
        "this class",
        "this token",
    ] {
        l = l.replace(this, "~");
    }
    // "if you would put one or more +1/+1 counters on a creature you
    // control, put that many plus one +1/+1 counters on it instead" is the
    // passive "if one or more … would be put on …, that many plus one …
    // are put on it instead" (CR 614.1a).
    if l.contains("that many plus one ") {
        if let Some(rest) = l.strip_prefix("if you would put one or more ")
            && let Some((kind, tail)) = rest.split_once(" on ")
            && let Some((on, plus)) = tail.split_once(", put that many plus one ")
            && let Some((what, end)) = plus.rsplit_once(" on ")
        {
            l = format!(
                "if one or more {kind} would be put on {on}, that many plus one {what} are put on {end}"
            );
        }
        for that in [
            " are put on that creature instead",
            " are put on that permanent instead",
        ] {
            l = l.replace(that, " are put on it instead");
        }
    }
    // "draw a card for each creature you control with a +1/+1 counter on
    // it. those creatures gain indestructible until end of turn" (Inspiring
    // Call): the creatures counted are the ones that gain it (CR 608.2c).
    // Felidar Retreat: "put a +1/+1 counter on each creature you control.
    // those creatures gain vigilance until end of turn".
    if let Some((head, tail)) = l.split_once(". those creatures gain ")
        && let Some(i) = head.rfind("each creature ")
        && !head[i..].contains(['.', ','])
    {
        let group = &head[i + "each creature ".len()..];
        l = format!("{head}. each creature {group} gains {tail}");
    }
    // "~ deals 2 damage to any target and 3 damage to you" (Goblin
    // Artillery): two damage events, in order (CR 120.3, 608.2c).
    if let Some(i) = l.find(" damage to any target and ") {
        let at = i + " damage to any target and ".len();
        let digits = l[at..].chars().take_while(char::is_ascii_digit).count();
        if digits > 0 && l[at + digits..].starts_with(" damage to you") {
            l = format!("{} damage to any target. ~ deals {}", &l[..i], &l[at..]);
        }
    }
    // "each creature you control of the chosen type other than ~ gets
    // +1/+1" is "other creatures you control of the chosen type get +1/+1"
    // (Lifecraft Engine).
    if let Some(rest) = l.strip_prefix("each creature ")
        && let Some((group, tail)) = rest.split_once(" other than ~ gets ")
        && !group.contains(['.', ','])
    {
        l = format!("other creatures {group} get {tail}");
    }
    // "target creature you control other than ~" is "another target
    // creature you control" (Rosie Cotton of South Lane).
    if let Some(at) = l.find(" other than ~")
        && let Some(t) = l[..at].rfind("target ")
        && !l[t..at].contains(['.', ','])
        && !l[..t].ends_with("another ")
        && {
            // Only a whole object phrase: not "target player sacrifices a
            // creature other than ~".
            let mut c = Cur::new(&l[t + "target ".len()..at]);
            filter(&mut c).is_some() && c.done()
        }
    {
        l = format!(
            "{}another {}{}",
            &l[..t],
            &l[t..at],
            &l[at + " other than ~".len()..]
        );
    }
    let ability_word = ABILITY_WORDS
        .iter()
        .find_map(|w| l.strip_prefix(w).and_then(|r| r.strip_prefix(" — ")));
    if let Some(rest) = ability_word {
        l = rest.to_owned();
    } else if flavor_word(line)
        && let Some((_, rest)) = l.split_once(" — ")
    {
        l = rest.to_owned();
    }
    // A flavor word before an activated ability ("magical tinkering — {w},
    // {t}, …"; CR 207.2d) has no rules meaning. Keywords written "[keyword]
    // — [cost]: [effect]" (boast, exhaust, power-up, …; CR 702.142a,
    // 702.177a, 702.193a) and "solved —" (CR 719.3c) keep theirs.
    if let Some((head, rest)) = l.split_once(" — ")
        && rest.starts_with('{')
        && rest.contains(": ")
        && !head.is_empty()
        && head
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || " ',-".contains(ch))
        && ![
            "boast",
            "exhaust",
            "forecast",
            "power-up",
            "max speed",
            "visit",
            "solved",
            "vivid",
        ]
        .contains(&head)
    {
        l = rest.to_owned();
    }
    // "draw an additional card" (The Immortal Sun) is drawing a card.
    if l.contains("draw an additional card") {
        l = l.replace("draw an additional card", "draw a card");
    }
    // Older Oracle wording: "enters the battlefield" is "enters".
    if l.contains(" enters the battlefield") {
        l = l.replace(" enters the battlefield", " enters");
    }
    // "until end of turn, ~ gains trample and gets +x/+x, where x is …"
    // (Skittering Cicada) is "~ gains trample and gets +x/+x until end of
    // turn, where x is …".
    if let Some(i) = l.find(", until end of turn, ~ gains ")
        && let Some(rel) = l[i..].find(", where x is ")
    {
        let j = i + rel;
        let body = &l[i + ", until end of turn, ".len()..j];
        if body.contains(" and gets ") && !body.contains(['.', ',']) {
            l = format!("{}, {body} until end of turn{}", &l[..i], &l[j..]);
        }
    }
    // "creatures you control gain trample and get +x/+x until end of turn"
    // (Craterhoof) is "get +x/+x and gain trample": the same two effects.
    for (gain, get) in [(" gain ", " get "), (" gains ", " gets ")] {
        let and_get = format!(" and{get}");
        if let Some(i) = l.find(gain)
            && let Some(j) = l[i..].find(&and_get).map(|j| i + j)
            && let Some(k) = l[j..].find(" until end of turn").map(|k| j + k)
        {
            let kws = &l[i + gain.len()..j];
            let pt = &l[j + and_get.len()..k];
            if !kws.is_empty()
                && !kws.contains(['.', ','])
                && pt.starts_with(['+', '-'])
                && pt.contains('/')
                && !pt.contains(' ')
            {
                l = format!("{}{get}{pt} and{gain}{kws}{}", &l[..i], &l[k..]);
            }
        }
    }
    // "whenever a land enters under your control" is "a land you control
    // enters"; "… under an opponent's control", "an opponent controls".
    for (from, to) in [
        (" enters under your control", " you control enters"),
        (
            " enters under an opponent's control",
            " an opponent controls enters",
        ),
    ] {
        if l.contains(from) && !l.contains(&format!("~{from}")) {
            l = l.replace(from, to);
        }
    }
    l
}

fn replace_word(text: &str, word: &str, with: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find(word) {
        let before_ok = rest[..pos]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let after = &rest[pos + word.len()..];
        let after_ok = after.chars().next().is_none_or(|c| !c.is_alphanumeric());
        out.push_str(&rest[..pos]);
        out.push_str(if before_ok && after_ok { with } else { word });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The IR of one Oracle line.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LineIr {
    Abilities(Vec<Ability>),
    Spell(Vec<TargetSpec>, Effect),
}

/// Parses one normalized line (see [`normalize_line`]).
pub fn parse_line(line: &str, is_spell: bool) -> Option<LineIr> {
    // "when you next cast an instant or sorcery spell this turn, copy that
    // spell. you may choose new targets for the copy" (Doublecast): a
    // delayed trigger that triggers once, this turn (CR 603.7b, 603.7c).
    if is_spell
        && let Some(rest) = line.strip_prefix("when you next cast ")
        && let Some((what, effect)) = rest.split_once(" this turn, ")
        && let Some(Ability::Triggered(t)) =
            triggered(&format!("whenever you cast {what}, {effect}"))
        && t.targets.is_empty()
        && t.condition.is_none()
        && !t.once_each_turn
        && !t.one_or_more
        && !t.resolves_anyway
        && matches!(t.trigger, Trigger::Cast { .. })
    {
        return Some(LineIr::Spell(
            Vec::new(),
            Effect::Delayed {
                at: Trigger::NextThisTurn(Box::new(t.trigger)),
                effect: Box::new(t.effect),
                about: None,
            },
        ));
    }
    // "until end of turn, whenever a player casts an instant or sorcery
    // spell, …" (Bonus Round): a delayed trigger lasting this turn
    // (CR 603.7b).
    if is_spell
        && let Some(rest) = line.strip_prefix("until end of turn, ")
        && rest.starts_with("whenever ")
        && let Some(Ability::Triggered(t)) = triggered(rest)
        && t.targets.is_empty()
        && t.condition.is_none()
        && !t.once_each_turn
        && !t.one_or_more
        && !t.resolves_anyway
    {
        return Some(LineIr::Spell(
            Vec::new(),
            Effect::Delayed {
                at: Trigger::ThisTurn(Box::new(t.trigger)),
                effect: Box::new(t.effect),
                about: None,
            },
        ));
    }
    if let Some(a) = crew(line) {
        return Some(LineIr::Abilities(vec![a]));
    }
    // "~ attacks or blocks each combat if able" (Relentless Raptor; CR
    // 508.1d, 509.1c): both requirements, each where it can apply.
    if line.trim_end_matches('.') == "~ attacks or blocks each combat if able" {
        let rule = |r| {
            Ability::Static(StaticAbility {
                effect: StaticEffect::Rule(r),
                condition: None,
            })
        };
        return Some(LineIr::Abilities(vec![
            rule(RuleMod::AttacksEachCombat),
            rule(RuleMod::BlocksEachCombat),
        ]));
    }
    // "[if ~ hasn't been exerted this turn, ]you may exert ~ as it attacks.
    // when you do, [effect]" (CR 701.43d, 607.2h).
    {
        let body = line.trim_end_matches('.');
        let (once, body) = match body.strip_prefix("if ~ hasn't been exerted this turn, ") {
            Some(r) => (true, r),
            None => (false, body),
        };
        let rest = body
            .strip_prefix("you may exert ~ as it attacks")
            .or_else(|| body.strip_prefix("you may exert it as it attacks"));
        if let Some(rest) = rest {
            let mut v = vec![Ability::Static(StaticAbility {
                effect: StaticEffect::Rule(RuleMod::MayExertAsAttacks {
                    once_per_turn: once,
                }),
                condition: None,
            })];
            if !rest.is_empty() {
                let effect = rest.strip_prefix(". when you do, ")?;
                let Some(Ability::Triggered(mut t)) =
                    triggered(&format!("whenever ~ attacks, {effect}."))
                else {
                    return None;
                };
                t.trigger = Trigger::Exerted;
                v.push(Ability::Triggered(t));
            }
            return Some(LineIr::Abilities(v));
        }
    }
    if let Some(a) = station(line) {
        return Some(LineIr::Abilities(vec![a]));
    }
    // A station symbol: "12+ | [abilities]" (CR 721.2a): this permanent has
    // them as long as it has that many charge counters.
    if let Some((n, inner)) = line.split_once("+ | ")
        && !n.is_empty()
        && n.chars().all(|ch| ch.is_ascii_digit())
        && let Ok(n) = n.parse::<u32>()
        && let Some(LineIr::Abilities(v)) = parse_line(inner, false)
    {
        let this = ObjectFilter {
            this: true,
            ..ObjectFilter::default()
        };
        let statics = v
            .into_iter()
            .map(|a| {
                let effect = match a {
                    Ability::Keyword(keyword) => StaticEffect::Grant {
                        affected: this.clone(),
                        keyword,
                    },
                    other => StaticEffect::GrantAbility {
                        affected: this.clone(),
                        ability: Box::new(other),
                    },
                };
                Ability::Static(StaticAbility {
                    effect,
                    condition: Some(Condition::Station(n)),
                })
            })
            .collect();
        return Some(LineIr::Abilities(statics));
    }
    if let Some(a) = craft(line) {
        return Some(LineIr::Abilities(vec![a]));
    }
    if let Some(a) = evoke(line) {
        return Some(LineIr::Abilities(a));
    }
    // "you may reveal ~ from your opening hand. if you do, at the beginning
    // of your first main phase of the game, add {g}" (Chancellor of the
    // Tangle; CR 103.6): a delayed trigger made before the first turn, so it
    // fires in its owner's first precombat main phase.
    if let Some(rest) = line
        .trim_end_matches('.')
        .strip_prefix("you may reveal ~ from your opening hand. if you do, at the beginning of your first main phase of the game, ")
        && let Some(LineIr::Abilities(v)) =
            parse_line(&format!("at the beginning of your precombat main phase, {rest}"), is_spell)
        && let [Ability::Triggered(t)] = v.as_slice()
        && t.condition.is_none()
        && t.targets.is_empty()
    {
        return Some(LineIr::Abilities(vec![Ability::OpeningHand(
            crate::ir::OpeningHand {
                not_starting_player: false,
                effect: Effect::Seq(vec![
                    Effect::Reveal(ObjectSet::One(ObjectRef::This)),
                    Effect::Delayed {
                        at: t.trigger.clone(),
                        effect: Box::new(t.effect.clone()),
                        about: None,
                    },
                ]),
            },
        )]));
    }
    // "power-up — [cost]: [effect]" (CR 702.193a): activate only once, for
    // less on the turn the permanent entered.
    if let Some(rest) = line.strip_prefix("power-up — ")
        && rest.starts_with('{')
        && let Some(LineIr::Abilities(mut v)) = parse_line(rest, is_spell)
        && let [Ability::Activated(x)] = v.as_mut_slice()
        && !x.once_per_turn
    {
        x.power_up = true;
        return Some(LineIr::Abilities(v));
    }
    // "max speed — [ability]" (CR 702.178a): as long as its controller's
    // speed is 4, this object has the ability.
    if let Some(rest) = line.strip_prefix("max speed — ")
        && let Some(LineIr::Abilities(v)) = parse_line(rest, is_spell)
        && let [a] = v.as_slice()
    {
        return Some(LineIr::Abilities(vec![Ability::Static(
            crate::ir::StaticAbility {
                effect: StaticEffect::GrantAbility {
                    affected: ObjectFilter {
                        this: true,
                        ..ObjectFilter::default()
                    },
                    ability: Box::new(a.clone()),
                },
                condition: Some(Condition::MaxSpeed),
            },
        )]));
    }
    // "as this land enters, choose a basic land type. then you may pay 2
    // life. if you don't, it enters tapped" (Multiversal Passage): the
    // choice and the shockland replacement (CR 614.12).
    if let Some(rest) = line
        .trim_end_matches('.')
        .strip_prefix("as ~ enters, choose a basic land type. then you may pay ")
        && let Some(LineIr::Abilities(mut choose)) =
            parse_line("as ~ enters, choose a basic land type", is_spell)
        && let Some(LineIr::Abilities(pay)) =
            parse_line(&format!("as ~ enters, you may pay {rest}"), is_spell)
        && choose.len() == 1
        && pay.len() == 1
    {
        choose.extend(pay);
        return Some(LineIr::Abilities(choose));
    }
    // "during your turn, your opponents can't cast spells or activate
    // abilities of artifacts, creatures, or enchantments" (Myrel, Shield of
    // Argive; Grand Abolisher's two statics, CR 101.2, 602.5).
    if let Some(group) = line.trim_end_matches('.').strip_prefix(
        "during your turn, your opponents can't cast spells or activate abilities of ",
    ) {
        let mut c = Cur::new(group);
        let (sources, true) = filter(&mut c)? else {
            return None;
        };
        if !c.done() || sources.zone.is_some() {
            return None;
        }
        let during = |effect| {
            Ability::Static(StaticAbility {
                effect,
                condition: Some(Condition::YourTurn),
            })
        };
        return Some(LineIr::Abilities(vec![
            during(StaticEffect::CantCast {
                who: PlayerRel::Opponent,
                spells: ObjectFilter::default(),
            }),
            during(StaticEffect::CantActivate {
                who: PlayerRel::Opponent,
                sources,
                except_mana: false,
            }),
        ]));
    }
    // "Activated abilities of artifacts can't be activated" (Null Rod,
    // Collector Ouphe; CR 602.5), "… unless they're mana abilities"
    // (Pithing Needle-style locks, CR 605).
    if let Some(group) = line
        .trim_end_matches('.')
        .strip_prefix("activated abilities of ")
        && let Some((group, except_mana)) = group
            .strip_suffix(" can't be activated unless they're mana abilities")
            .map(|g| (g, true))
            .or_else(|| {
                group
                    .strip_suffix(" can't be activated")
                    .map(|g| (g, false))
            })
    {
        let mut c = Cur::new(group);
        let (sources, true) = filter(&mut c)? else {
            return None;
        };
        if !c.done() || sources.zone.is_some() || sources.this {
            return None;
        }
        return Some(LineIr::Abilities(vec![Ability::Static(StaticAbility {
            effect: StaticEffect::CantActivate {
                who: PlayerRel::Any,
                sources,
                except_mana,
            },
            condition: None,
        })]));
    }
    // "~ enters tapped with two depletion counters on it" (CR 614.1c).
    if let Some(rest) = line.strip_prefix("~ enters tapped with ")
        && let (Some(tapped), Some(counters)) = (
            static_line("~ enters tapped"),
            static_line(&format!("~ enters with {rest}")),
        )
    {
        return Some(LineIr::Abilities(vec![tapped, counters]));
    }
    // "enchanted creature can't attack or block, and its activated abilities
    // can't be activated" (Arrest; CR 602.5): two static abilities.
    for (tail, except_mana) in [
        (", and its activated abilities can't be activated", false),
        (
            ", and its activated abilities can't be activated unless they're mana abilities",
            true,
        ),
    ] {
        if let Some(head) = line.trim_end_matches('.').strip_suffix(tail)
            && head.starts_with("enchanted ")
            && let Some(first) = static_line(head)
        {
            let mut c = Cur::new(head);
            let (sources, false) = filter(&mut c)? else {
                return None;
            };
            return Some(LineIr::Abilities(vec![
                first,
                Ability::Static(StaticAbility {
                    effect: StaticEffect::CantActivate {
                        who: PlayerRel::Any,
                        sources,
                        except_mana,
                    },
                    condition: None,
                }),
            ]));
        }
    }
    // "enchanted creature gets +2/+2 and is goaded" (Coercive Impetus; CR
    // 701.15b): the pump and a goad from the Aura's controller.
    if let Some(head) = line.trim_end_matches('.').strip_suffix(" and is goaded")
        && head.starts_with("enchanted creature ")
        && let Some(first) = static_line(head)
    {
        return Some(LineIr::Abilities(vec![
            first,
            Ability::Static(StaticAbility {
                effect: StaticEffect::Rule(RuleMod::GoadsEnchanted),
                condition: None,
            }),
        ]));
    }
    if line.trim_end_matches('.') == "~ can't attack or block" {
        return Some(LineIr::Abilities(vec![
            Ability::Keyword(Keyword::CantAttack),
            Ability::Keyword(Keyword::CantBlock),
        ]));
    }
    if let Some(k) = keyword_line(line) {
        return Some(LineIr::Abilities(k));
    }
    if let Some(mut a) = triggered(line) {
        other_means_triggering(&mut a);
        return Some(LineIr::Abilities(vec![a]));
    }
    if let Some(a) = activated(line) {
        return Some(LineIr::Abilities(vec![a]));
    }
    if let Some(a) = static_line(line) {
        return Some(LineIr::Abilities(vec![a]));
    }
    // "equipped creature gets +1/+1 for each charge counter on ~ and has
    // vigilance" (Ethereal Armor): the counted pump (CR 613.4c) and the
    // keywords (CR 613.1f), two statics with the same subject.
    for subject in ["enchanted creature ", "equipped creature "] {
        if let Some(rest) = line.trim_end_matches('.').strip_prefix(subject)
            && let Some((pump, keywords)) = rest.split_once(" and has ")
            && pump.starts_with("gets ")
            && (pump.contains(" for each ") || keywords.starts_with('"'))
            && let Some(a) = static_line(&format!("{subject}{pump}"))
            && let Some(b) = static_line(&format!("{subject}has {keywords}"))
        {
            return Some(LineIr::Abilities(vec![a, b]));
        }
    }
    // "This land enters tapped. As it enters, choose a color.": a static
    // ability followed by another ability on the same line.
    if !is_spell && let Some((first, rest)) = line.split_once(". ") {
        let a = static_line(first)?;
        if let Some(LineIr::Abilities(mut more)) = parse_line(rest, false) {
            more.insert(0, a);
            return Some(LineIr::Abilities(more));
        }
    }
    if is_spell {
        let mut ctx = Ctx {
            spell: true,
            ..Ctx::default()
        };
        let e = effect_text(line, &mut ctx)?;
        return Some(LineIr::Spell(ctx.targets, e));
    }
    None
}

// ---- cursor -------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Cur<'a> {
    s: &'a str,
    /// The whole text this cursor started on.
    all: &'a str,
}

impl<'a> Cur<'a> {
    fn new(s: &'a str) -> Self {
        Self { s, all: s }
    }
    /// The text before the cursor (empty if the cursor was moved onto
    /// another string).
    fn before(&self) -> &'a str {
        let a = self.all.as_ptr() as usize;
        let p = self.s.as_ptr() as usize;
        if p >= a && p + self.s.len() <= a + self.all.len() {
            &self.all[..p - a]
        } else {
            ""
        }
    }
    fn lit(&mut self, p: &str) -> bool {
        match self.s.strip_prefix(p) {
            Some(r) => {
                self.s = r;
                true
            }
            None => false,
        }
    }
    fn done(&self) -> bool {
        self.s.is_empty()
    }
    fn number(&mut self) -> Option<i64> {
        const WORDS: [&str; 21] = [
            "zero",
            "one",
            "two",
            "three",
            "four",
            "five",
            "six",
            "seven",
            "eight",
            "nine",
            "ten",
            "eleven",
            "twelve",
            "thirteen",
            "fourteen",
            "fifteen",
            "sixteen",
            "seventeen",
            "eighteen",
            "nineteen",
            "twenty",
        ];
        for (i, w) in WORDS.iter().enumerate() {
            if self.word(w) {
                return Some(i64::try_from(i).unwrap_or(0));
            }
        }
        if self.word("a") || self.word("an") {
            return Some(1);
        }
        let digits = self.s.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let n = self.s[..digits].parse().ok()?;
        self.s = &self.s[digits..];
        Some(n)
    }
    /// Matches `w` only at a word boundary.
    fn word(&mut self, w: &str) -> bool {
        if let Some(r) = self.s.strip_prefix(w)
            && r.chars().next().is_none_or(|c| !c.is_alphanumeric())
        {
            self.s = r;
            return true;
        }
        false
    }
    /// A run of mana symbols, returned uppercased: `{2}{U}`.
    fn mana(&mut self) -> Option<String> {
        let mut out = String::new();
        let mut c = *self;
        while c.s.starts_with('{') {
            let close = c.s.find('}')?;
            let inner = &c.s[1..close];
            if !inner
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '/')
                || inner == "t"
                || inner == "q"
            {
                break;
            }
            out.push('{');
            out.push_str(&inner.to_uppercase());
            out.push('}');
            c.s = &c.s[close + 1..];
        }
        if out.is_empty() {
            return None;
        }
        *self = c;
        Some(out)
    }
}

/// Target slots allocated while parsing one ability.
#[derive(Default)]
struct Ctx {
    targets: Vec<TargetSpec>,
    /// "two target creatures": the next slot needs exactly this many.
    exact: Option<u32>,
    /// A trigger about another object ("whenever a permanent you control
    /// enters tapped, untap it"): "it" is the triggering object.
    about_other: bool,
    /// "Whenever ~ or another creature you control enters": "that
    /// creature's toughness" is the entering creature's (Verdant Sun's
    /// Avatar), though "it" is still ~ (Kappa Cannoneer).
    about_either: bool,
    /// Parsing a triggered ability's effect: "that spell" is the triggering object.
    trigger: bool,
    /// Parsing an activated ability's effect ("its power" is the source's).
    ability: bool,
    /// The ability's cost sacrifices another permanent: "its power" is the
    /// sacrificed one's (last known information, CR 608.2h).
    sacrificed: bool,
    /// An earlier part of the effect sacrificed something: "that creature's
    /// power" is the sacrificed one's (CR 608.2h).
    sacrificed_fx: bool,
    /// Parsing an instant or sorcery: "another target" means a different
    /// object from the earlier target, not "other than this" (CR 115.3).
    spell: bool,
    /// The next target slot must differ from this one ("another target").
    different_from: Option<u8>,
    /// An earlier clause put a target "into its owner's hand": "that player"
    /// is that card's owner (Recoil, Dinrova Horror).
    owner_named: bool,
    /// "At the beginning of the upkeep of enchanted creature's controller":
    /// "that creature" is the enchanted creature (Unstable Mutation).
    attached_trigger: bool,
    /// "when this Aura enters, if enchanted creature is red, tap it" (Ray
    /// of Frost): "it" is the enchanted creature.
    attached_it: bool,
}

impl Ctx {
    fn add(&mut self, mut t: TargetSpec) -> u8 {
        if let Some(n) = self.exact.take() {
            t.at_least = Some(n);
        }
        if let Some(k) = self.different_from.take() {
            t.different_from = Some(k);
        }
        self.targets.push(t);
        u8::try_from(self.targets.len() - 1).unwrap_or(0)
    }
    fn last(&self) -> Option<u8> {
        self.targets
            .len()
            .checked_sub(1)
            .and_then(|n| u8::try_from(n).ok())
    }
}

/// Earthbend N on target `slot` (CR 701.66a): the land becomes a 0/0 land
/// creature with haste, gets N +1/+1 counters, and returns to the battlefield
/// tapped under your control when it dies or is put into exile.
pub(crate) fn earthbend(slot: u8, n: i64) -> Option<Effect> {
    let t = serde_json::json!({ "target": slot });
    serde_json::from_value(serde_json::json!({ "seq": [
        { "become": { "what": { "one": t }, "base_pt": [0, 0], "add_types": ["creature"], "permanent": true } },
        { "gain_ability": { "what": { "one": t }, "ability": { "keyword": "haste" }, "permanent": true } },
        { "put_counters": { "what": { "one": t }, "counter": "+1/+1", "amount": n } },
        { "delayed": {
            "at": { "any_of": [{ "dies": { "this": true } }, { "exiled": { "this": true } }] },
            "about": t,
            "effect": { "move": { "what": { "one": { "remembered": "became" } }, "to": "battlefield_tapped" } }
        } }
    ] }))
    .ok()
}

fn shift_targets(e: Effect, by: u8) -> Effect {
    if by == 0 {
        return e;
    }
    // Spell lines are parsed with fresh contexts; renumber later lines' targets.
    let json = serde_json::to_string(&e).unwrap_or_default();
    let mut out = String::with_capacity(json.len());
    let mut rest = json.as_str();
    while let Some(pos) = rest.find("\"target\":") {
        out.push_str(&rest[..pos + 9]);
        rest = &rest[pos + 9..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 {
            let n: u8 = rest[..digits].parse().unwrap_or(0);
            out.push_str(&(n + by).to_string());
            rest = &rest[digits..];
        }
    }
    out.push_str(rest);
    serde_json::from_str(&out).unwrap_or(e)
}

// ---- filters ------------------------------------------------------------------

const TYPES: [&str; 8] = [
    "artifact",
    "battle",
    "creature",
    "enchantment",
    "instant",
    "land",
    "planeswalker",
    "sorcery",
];
/// Creature types (CR 205.3m), lowercase → as printed. Set once from the
/// card database ([`set_creature_types`]), so no type list is committed.
static CREATURE_TYPES: std::sync::OnceLock<std::collections::BTreeMap<String, String>> =
    std::sync::OnceLock::new();

/// Gives the parser the creature types (the subtypes of creature and
/// kindred cards). The first call wins.
pub fn set_creature_types<I: IntoIterator<Item = String>>(types: I) {
    let map: std::collections::BTreeMap<String, String> = types
        .into_iter()
        .filter(|t| !t.contains(' '))
        .map(|t| (t.to_lowercase(), t))
        .collect();
    let plurals = map
        .values()
        .filter_map(|t| {
            let p = creature_type_plural(t);
            (p != t.to_lowercase()).then(|| (p, t.clone()))
        })
        .collect();
    let _ = CREATURE_PLURALS.set(plurals);
    let _ = CREATURE_TYPES.set(map);
}

/// Plural creature type words → the type ("elves" → "Elf"), for types
/// whose plural differs from the singular.
static CREATURE_PLURALS: std::sync::OnceLock<std::collections::BTreeMap<String, String>> =
    std::sync::OnceLock::new();

/// Whether the text before a noun ends with a singular determiner ("a",
/// "another", "target", "each [other]", "that").
fn singular_before(before: &str) -> bool {
    let mut b = before.trim_end();
    if b == "other" {
        b = "";
    } else if let Some(r) = b.strip_suffix(" other") {
        b = r;
    }
    let last = b.rsplit(' ').next().unwrap_or("");
    matches!(
        last,
        "a" | "an" | "another" | "target" | "each" | "that" | "this" | "one"
    )
}

/// Whether `word` (lowercase) is a creature type ("wizard").
pub(crate) fn is_creature_type_word(word: &str) -> bool {
    CREATURE_TYPES.get().is_some_and(|m| m.contains_key(word))
}

/// Whether [`set_creature_types`] has been called.
pub fn creature_types_known() -> bool {
    CREATURE_TYPES.get().is_some()
}

/// The plural of a creature type word: "elves", "dwarves", "goblins".
pub fn creature_type_plural(t: &str) -> String {
    let l = t.to_lowercase();
    match l.as_str() {
        "elf" => "elves".into(),
        "dwarf" => "dwarves".into(),
        "wolf" => "wolves".into(),
        "werewolf" => "werewolves".into(),
        "kithkin" => l,
        _ if l.ends_with("folk") => l,
        _ if l.ends_with('s') => l,
        _ => format!("{l}s"),
    }
}

/// A creature type word at the cursor (singular or plural), as printed.
fn creature_type(c: &mut Cur) -> Option<(String, bool)> {
    let map = CREATURE_TYPES.get()?;
    let len =
        c.s.find(|ch: char| !(ch.is_alphanumeric() || ch == '-'))
            .unwrap_or(c.s.len());
    let w = &c.s[..len];
    if w.is_empty() || TYPES.iter().any(|t| w.starts_with(t)) || w == "card" || w == "cards" {
        return None;
    }
    // A plural of another type first: the card database also lists "Elves"
    // as a type of its own, but "elves" is Elf's plural.
    let found = if let Some(t) = CREATURE_PLURALS.get().and_then(|m| m.get(w)) {
        Some((t.clone(), true))
    } else if let Some(t) = map.get(w) {
        // "merfolk" is singular after "a", "another", "target", "each"…
        // and plural otherwise ("other merfolk you control get +1/+1").
        let plural = creature_type_plural(t) == w && !singular_before(c.before());
        Some((t.clone(), plural))
    } else {
        None
    };
    if found.is_some() {
        c.s = &c.s[len..];
    }
    found
}

/// "goblin", "vampire or wizard" before a card type noun ("… creature
/// card"): creature types used as adjectives.
fn creature_type_adjectives(c: &mut Cur) -> Option<Vec<String>> {
    let mut probe = *c;
    let mut out = vec![creature_type(&mut probe)?.0];
    while probe.lit(" or ") {
        out.push(creature_type(&mut probe)?.0);
    }
    let next = probe.s.strip_prefix(' ')?;
    // "a Goblin permanent card" (Moggcatcher): a subtype before "permanent
    // card" is an adjective, as before a type (CR 110.4a, 205.3m).
    if TYPES.iter().any(|t| next.starts_with(t)) || next.starts_with("permanent card") {
        *c = probe;
        Some(out)
    } else {
        None
    }
}

/// The basic land types as nouns: (singular, plural, subtype).
const BASIC_LAND_TYPES: [(&str, &str, &str); 22] = [
    ("treasure", "treasures", "Treasure"),
    // "an Urza's Mine" (Urza's Tower): the land type that only appears
    // with Urza's (CR 205.3i).
    ("urza's mine", "urza's mines", "Mine"),
    ("urza's power-plant", "urza's power-plants", "Power-Plant"),
    ("urza's tower", "urza's towers", "Tower"),
    // Enchantment types (CR 205.3h): "when a cartouche you control enters".
    ("cartouche", "cartouches", "Cartouche"),
    ("shrine", "shrines", "Shrine"),
    ("saga", "sagas", "Saga"),
    ("curse", "curses", "Curse"),
    ("food", "foods", "Food"),
    ("clue", "clues", "Clue"),
    ("equipment", "equipment", "Equipment"),
    ("aura", "auras", "Aura"),
    ("vehicle", "vehicles", "Vehicle"),
    ("powerstone", "powerstones", "Powerstone"),
    ("cave", "caves", "Cave"),
    ("gate", "gates", "Gate"),
    ("desert", "deserts", "Desert"),
    ("plains", "plains", "Plains"),
    ("island", "islands", "Island"),
    ("swamp", "swamps", "Swamp"),
    ("mountain", "mountains", "Mountain"),
    ("forest", "forests", "Forest"),
];

/// The permanent types (CR 110.4a), in [`TYPES`] order.
/// The basic land types of the landwalk keywords (CR 702.14c).
pub const BASIC_LANDWALKS: [&str; 5] = ["Plains", "Island", "Swamp", "Mountain", "Forest"];

pub const PERMANENT_TYPES: [&str; 6] = [
    "artifact",
    "battle",
    "creature",
    "enchantment",
    "land",
    "planeswalker",
];
const COLORS: [(&str, &str); 5] = [
    ("white", "W"),
    ("blue", "U"),
    ("black", "B"),
    ("red", "R"),
    ("green", "G"),
];

/// A noun phrase describing objects: "another nonland permanent you control",
/// "artifact or enchantment", "creatures". Returns the filter and whether it was plural.
fn filter(c: &mut Cur) -> Option<(ObjectFilter, bool)> {
    // "your Ring-bearer" (CR 701.54e).
    if c.lit("your ring-bearer") {
        return Some((
            ObjectFilter {
                ring_bearer: true,
                ..ObjectFilter::default()
            },
            false,
        ));
    }
    // "enchanted creature", "equipped creature": what this is attached to.
    if c.lit("enchanted creature") || c.lit("equipped creature") {
        return Some((
            ObjectFilter {
                attached: true,
                types: vec!["creature".into()],
                ..ObjectFilter::default()
            },
            false,
        ));
    }
    // "enchanted land / artifact / permanent", "fortified land" (CR 303.4).
    for (phrase, ty) in [
        ("enchanted land", Some("land")),
        ("fortified land", Some("land")),
        ("enchanted artifact", Some("artifact")),
        ("enchanted permanent", None),
    ] {
        if c.lit(phrase) {
            return Some((
                ObjectFilter {
                    attached: true,
                    types: ty.map(|t| vec![t.to_owned()]).unwrap_or_default(),
                    ..ObjectFilter::default()
                },
                false,
            ));
        }
    }
    let mut f = ObjectFilter::default();
    let save = *c;
    // Position just after the last adjective, before its trailing space, so a
    // following "spell" stays matchable as " spell".
    let mut after_adjective: Option<Cur> = None;
    loop {
        if c.word("another") || c.word("other") {
            f.other = true;
        } else if c.word("basic") {
            f.supertypes.push("basic".into());
        } else if c.word("nonbasic") {
            f.not_supertypes.push("basic".into());
        } else if c.lit("attacking or blocking") {
            f.attacking_or_blocking = true;
        } else if c.word("attacking") {
            f.attacking = true;
        } else if c.word("blocking") {
            f.blocking = true;
        } else if c.word("tapped") {
            f.tapped = Some(true);
        } else if c.word("untapped") {
            f.tapped = Some(false);
        } else if c.word("nontoken") {
            f.token = Some(false);
        } else if c.word("colorless") {
            // CR 105.2c.
            f.colorless = true;
        } else if c.word("multicolored") {
            // CR 105.2b.
            f.multicolored = true;
        } else if c.word("historic") {
            // CR 700.6: legendary, an artifact, or a Saga.
            f.historic = true;
        } else if c.word("nonlegendary") {
            f.not_supertypes.push("legendary".into());
        } else if c.word("legendary") {
            f.supertypes.push("legendary".into());
        } else if let Some(i) = COLORS.iter().position(|(w, _)| c.word(w)) {
            let mut letters = COLORS[i].1.to_owned();
            // "white or blue creature": either color (CR 105.2).
            loop {
                let mut p = *c;
                if !p.lit(" or ") {
                    break;
                }
                match COLORS.iter().position(|(w, _)| p.word(w)) {
                    Some(j) => {
                        letters.push_str(COLORS[j].1);
                        *c = p;
                    }
                    None => break,
                }
            }
            f.color = Some(letters);
        } else if let Some(sub) = c.s.strip_prefix("non-").and_then(|r| {
            // "non-Vampire creature" (CR 205.3).
            let mut p = Cur::new(r);
            let (t, false) = creature_type(&mut p)? else {
                return None;
            };
            Some((t, r.len() - p.s.len()))
        }) {
            let (t, used) = sub;
            f.not_subtypes.push(t);
            c.s = &c.s["non-".len() + used..];
        } else if let Some(t) = BASIC_LAND_TYPES
            .iter()
            .map(|(w, _, t)| (*w, *t))
            .chain([("lair", "Lair")])
            .find(|(w, _)| c.word(&format!("non-{w}")))
        {
            // "non-Lair land" (Darigaaz's Caldera), "non-Equipment artifact"
            // (CR 205.3).
            f.not_subtypes.push(t.1.into());
        } else if let Some(i) = COLORS.iter().position(|(w, _)| c.word(&format!("non{w}"))) {
            // "nonblack" (Terror; CR 105.2); "nonwhite, nonblack": neither.
            let mut letters = f.not_color.take().unwrap_or_default();
            letters.push_str(COLORS[i].1);
            f.not_color = Some(letters);
        } else if let Some(t) = TYPES.iter().find(|t| c.word(&format!("non{t}"))) {
            f.not_types.push((*t).into());
        } else if let Some(t) = TYPES.iter().find(|t| {
            // "artifact creature", "land creatures": a type word before
            // another type noun is an adjective (CR 205.2a).
            let mut p = *c;
            p.word(t)
                && p.lit(" ")
                && TYPES.iter().any(|u| {
                    u != *t && {
                        let mut q = p;
                        q.word(u) || q.word(&format!("{u}s"))
                    }
                })
        }) {
            c.word(t);
            f.also_types.push((*t).into());
        } else if let Some(subs) = creature_type_adjectives(c) {
            f.subtypes.extend(subs);
        } else {
            break;
        }
        after_adjective = Some(*c);
        // "noncreature, nonland card": adjectives may be comma-separated.
        if !(c.lit(", ") || c.lit(" ")) {
            *c = save;
            return None;
        }
    }
    let mut plural = false;
    let mut types = Vec::new();
    // "permanent"/"card" nouns read ("nonland permanent"), and whether the
    // last was "permanent" ("permanent card": a card of a permanent type).
    let mut saw_noun = false;
    let mut saw_permanent = false;
    // Subtype nouns in the list ("artifact or Dragon card"): with type nouns
    // they are alternatives, not adjectives.
    let mut noun_subs: Vec<String> = Vec::new();
    loop {
        let found = TYPES.iter().find_map(|t| {
            if c.word(&format!("{t}s")) {
                Some((*t, true))
            } else if c.word(t) {
                Some((*t, false))
            } else {
                None
            }
        });
        if let Some((t, p)) = found {
            types.push(t.to_owned());
            plural |= p;
        } else if types.is_empty() && f.subtypes.is_empty() && c.word("tokens") {
            // "sacrifice a token", "tokens you control" (CR 111.1).
            plural = true;
            saw_noun = true;
            saw_permanent = true;
            f.token = Some(true);
        } else if types.is_empty() && f.subtypes.is_empty() && c.word("token") {
            saw_noun = true;
            saw_permanent = true;
            f.token = Some(true);
        } else if c.word("permanents") {
            plural = true;
            saw_noun = true;
            saw_permanent = true;
        } else if c.word("cards") {
            plural = true;
            saw_noun = true;
        } else if c.word("permanent") {
            saw_noun = true;
            saw_permanent = true;
        } else if c.word("card") {
            saw_noun = true;
        } else if let Some((sub, p)) = BASIC_LAND_TYPES.iter().find_map(|(one, many, sub)| {
            // "an Equipment card": a word with one form is singular here
            // (Plains keeps its plural reading).
            if one == many && c.word(one) {
                Some((*sub, false))
            } else if c.word(many) {
                Some((*sub, true))
            } else if c.word(one) {
                Some((*sub, false))
            } else {
                None
            }
        }) {
            // "a Forest you control", "Mountains" (CR 205.3i).
            f.subtypes.push(sub.into());
            noun_subs.push(sub.into());
            plural |= p;
            saw_noun = true;
        } else if let Some((sub, p)) = creature_type(c) {
            // "a Goblin", "Elves you control" (CR 205.3m).
            noun_subs.push(sub.clone());
            f.subtypes.push(sub);
            plural |= p;
            saw_noun = true;
        } else {
            break;
        }
        // Continue a type list ("artifact, creature, or enchantment") only if a type noun follows.
        let mut probe = *c;
        if (probe.lit(", and/or ")
            || probe.lit(" and/or ")
            || probe.lit(", or ")
            || probe.lit(" or ")
            || (probe.s.starts_with(" and ")
                && {
                    // "creature and enchantment spells": either type.
                    let mut q = probe;
                    q.lit(" and ") && TYPES.iter().any(|t| q.s.starts_with(t))
                }
                && probe.lit(" and "))
            || probe.lit(", "))
            && (TYPES.iter().any(|t| probe.s.starts_with(t))
                || probe.s.starts_with("permanent")
                || probe.s.starts_with("card")
                || BASIC_LAND_TYPES
                    .iter()
                    .any(|(one, _, _)| probe.s.starts_with(one))
                || creature_type(&mut probe.clone()).is_some())
        {
            *c = probe;
        } else {
            break;
        }
    }
    if types.is_empty()
        && !plural
        && !saw_noun
        && !save.s.starts_with("permanent")
        && !save.s.starts_with("card")
    {
        match after_adjective {
            // Adjectives only ("noncreature" before "spell").
            Some(a) => *c = a,
            None => {
                *c = save;
                return None;
            }
        }
    }
    // "permanent card": a card of a permanent type (CR 110.4a).
    if saw_permanent && types.is_empty() && (c.s.starts_with(" card") || c.s.starts_with(" spell"))
    {
        types = PERMANENT_TYPES.iter().map(|t| (*t).to_owned()).collect();
    }
    // "an artifact or Dragon card": either a type or a subtype (CR 205.3).
    if !types.is_empty() && !noun_subs.is_empty() {
        f.subtypes.retain(|s| !noun_subs.contains(s));
        f.any_of = vec![
            ObjectFilter {
                types: std::mem::take(&mut types),
                ..ObjectFilter::default()
            },
            ObjectFilter {
                subtypes: noun_subs,
                ..ObjectFilter::default()
            },
        ];
    }
    f.types = types;
    // A trailing "card" after types ("creature card").
    if !c.word(" card") && c.word(" cards") {
        plural = true;
    } else if (!f.types.is_empty() || !f.subtypes.is_empty()) && c.word(" tokens") {
        // "creature tokens", "Zombie tokens" (CR 111.1).
        plural = true;
        f.token = Some(true);
    } else if (!f.types.is_empty() || !f.subtypes.is_empty()) && c.word(" token") {
        f.token = Some(true);
    }
    // "cards named ~" (Squadron Hawk; CR 201.2).
    if c.lit(" named ~") {
        f.same_name = true;
    }
    // "for each Equipment attached to it" (Loxodon Punisher; CR 301.5,
    // 303.4).
    if c.lit(" attached to it") || c.lit(" attached to ~") {
        f.attached_to_this = true;
    }
    let mut probe = *c;
    if probe.lit(" you control") {
        f.controller = PlayerRel::You;
        *c = probe;
    } else if probe.lit(" an opponent controls") || probe.lit(" your opponents control") {
        f.controller = PlayerRel::Opponent;
        *c = probe;
    } else if probe.lit(" you don't control") {
        // Every other player is an opponent in free-for-all play (CR 102.3).
        f.controller = PlayerRel::Opponent;
        *c = probe;
    } else if probe.lit(" you own") {
        // "target permanent you own" (CR 108.3).
        f.owner = PlayerRel::You;
        *c = probe;
    }
    // "target creature that was dealt damage this turn" (CR 120.1).
    if c.lit(" that was dealt damage this turn") {
        f.dealt_damage_this_turn = true;
    }
    // "untap all creatures that attacked this turn" (CR 508.1).
    if c.lit(" that attacked this turn") {
        f.attacked_this_turn = true;
    }
    // "of the chosen type": the creature type this chose as it entered, or
    // chose while resolving ("of that type").
    // "of the chosen color" (Heraldic Banner; CR 105.2).
    if c.lit(" of the chosen color") {
        f.chosen_color = true;
    }
    if c.lit(" of the chosen type") || c.lit(" of that type") {
        f.chosen_subtype = Some("chosen_type".into());
    } else if c.lit(" that aren't of the chosen type") || c.lit(" that aren't of that type") {
        f.chosen_subtype = Some("chosen_type".into());
        f.not_chosen_subtype = true;
    }
    // "nonland permanents that aren't legendary" (CR 205.4a).
    let mut probe = *c;
    if probe.lit(" that aren't legendary") || probe.lit(" that isn't legendary") {
        f.not_supertypes.push("legendary".into());
        *c = probe;
    }
    // "each with power greater than its base power" (Kutzil; CR 208.4).
    let mut probe = *c;
    if probe.lit(" each with power greater than its base power")
        || probe.lit(" with power greater than its base power")
    {
        f.power_above_base = true;
        *c = probe;
    }
    // "with power 4 or greater" (CR 208.1).
    let mut probe = *c;
    if probe.lit(" with power ")
        && let Some(n) = probe.number().and_then(|n| i32::try_from(n).ok())
    {
        let (min, max) = if probe.lit(" or greater") {
            (Some(n), None)
        } else if probe.lit(" or less") {
            (None, Some(n))
        } else {
            (None, None)
        };
        if min.is_some() || max.is_some() {
            *c = probe;
            // "artifact, enchantment, or creature with power 4 or greater"
            // (Exorcise): the power limits only the creature, as a
            // noncreature has no power (CR 208.3).
            let g = creature_part(&mut f);
            g.min_power = min;
            g.max_power = max;
        }
    }
    // "with mana value 3 or less" / "or greater" (CR 202.3).
    let mut probe = *c;
    if probe.lit(" with mana value ")
        && let Some(n) = probe.number().and_then(|n| u32::try_from(n).ok())
    {
        if probe.lit(" or less") {
            f.max_mana_value = Some(n);
            *c = probe;
        } else if probe.lit(" or greater") {
            f.min_mana_value = Some(n);
            *c = probe;
        }
    }
    // "creature with flying", "creatures without flying" (CR 702.9).
    // "artifact, enchantment, or creature with flying" (Shattered Wings):
    // the keyword limits only the creature, the noun it follows.
    let mut probe = *c;
    if probe.lit(" without ")
        && let Some(k) = keyword(&mut probe)
    {
        creature_part(&mut f).without_keyword.push(k);
        *c = probe;
    } else {
        let mut probe = *c;
        if probe.lit(" with ")
            && let Some(k) = keyword(&mut probe)
        {
            creature_part(&mut f).with_keyword.push(k);
            *c = probe;
        }
    }
    // "an artifact card with a mana ability" (Moonsilver Key; CR 605.1a).
    if c.lit(" with a mana ability") {
        f.with_mana_ability = true;
    }
    // "each creature you control with a +1/+1 counter on it", "creatures
    // with -1/-1 counters on them" (CR 122.1).
    for (s, k) in [
        (" with a +1/+1 counter on it", CounterKind::PlusOne),
        (" with +1/+1 counters on them", CounterKind::PlusOne),
        (" with a -1/-1 counter on it", CounterKind::MinusOne),
        (" with -1/-1 counters on them", CounterKind::MinusOne),
    ] {
        if f.with_counter.is_none() && c.lit(s) {
            f.with_counter = Some(k);
        }
    }
    // "with toughness 2 or less" / "4 or greater" (CR 208.1).
    let mut probe = *c;
    if probe.lit(" with toughness ")
        && let Some(n) = probe.number().and_then(|n| i32::try_from(n).ok())
    {
        if probe.lit(" or less") {
            f.max_toughness = Some(n);
            *c = probe;
        } else if probe.lit(" or greater") {
            f.min_toughness = Some(n);
            *c = probe;
        }
    }
    Some((f, plural))
}

/// The part of a type list a trailing creature-only limit applies to: in
/// "artifact, enchantment, or creature with power 4 or greater" (Exorcise)
/// or "… or creature with flying" (Shattered Wings) the limit follows, and so
/// modifies, only "creature". Such a list becomes `any_of` [the other types,
/// creatures with the limit], and the creature filter is returned; any other
/// filter is returned whole.
fn creature_part(f: &mut ObjectFilter) -> &mut ObjectFilter {
    let split_before = f.types.is_empty()
        && f.any_of.len() == 2
        && f.any_of[1].types == ["creature"]
        && f.any_of[0].types.iter().all(|t| t != "creature");
    let others: Vec<String> = f
        .types
        .iter()
        .filter(|t| *t != "creature")
        .cloned()
        .collect();
    if !split_before && f.any_of.is_empty() && !others.is_empty() && others.len() < f.types.len() {
        f.types.clear();
        f.any_of = vec![
            ObjectFilter {
                types: others,
                ..ObjectFilter::default()
            },
            ObjectFilter {
                types: vec!["creature".into()],
                ..ObjectFilter::default()
            },
        ];
    } else if !split_before {
        return f;
    }
    &mut f.any_of[1]
}

// ---- targets and recipients ----------------------------------------------------

/// "any target", "target creature you control", "target player", "up to one target …".
fn target(c: &mut Cur, ctx: &mut Ctx) -> Option<u8> {
    // "up to x target cards" (Kozilek's Command): at most X, X announced
    // first (CR 601.2b-c).
    let up_to_x = c.s.starts_with("up to x target ");
    let slot = target_counted(c, ctx)?;
    if up_to_x && let Some(s) = ctx.targets.get_mut(usize::from(slot)) {
        s.count_x = true;
    }
    Some(slot)
}

fn target_counted(c: &mut Cur, ctx: &mut Ctx) -> Option<u8> {
    let save = *c;
    let up_to = if c.lit("up to one ") {
        Some(1)
    } else if c.s.starts_with("up to x target ") {
        c.lit("up to x ");
        Some(u32::MAX - 1)
    } else if c.lit("up to ") {
        let n = u32::try_from(c.number()?).ok()?;
        if !c.lit(" ") || n < 2 {
            *c = save;
            return None;
        }
        Some(n)
    } else if c.s.starts_with("any number of target ") {
        // "any number of target creature cards" (CR 115.1d, 601.2c).
        c.lit("any number of ");
        Some(u32::MAX)
    } else if c.s.starts_with("one or two target ") {
        c.lit("one or two ");
        ctx.exact = Some(1);
        Some(2)
    } else {
        // "two target creatures": exactly N (CR 601.2c).
        let mut p = *c;
        match p.number() {
            Some(n) if (2..=10).contains(&n) && p.lit(" ") && p.s.starts_with("target ") => {
                *c = p;
                ctx.exact = u32::try_from(n).ok();
                ctx.exact
            }
            _ => None,
        }
    };
    let many = up_to.is_some_and(|n| n > 1);
    // "up to two other target creatures" (support, CR 701.41a).
    let other_word = up_to.is_some() && c.lit("other ") && c.s.starts_with("target ");
    if c.lit("any target") {
        return Some(ctx.add(TargetSpec {
            what: TargetKind::Any,
            up_to,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        }));
    }
    if !(c.lit("target ") || c.lit("another target ")) {
        *c = save;
        ctx.exact = None;
        return None;
    }
    // "target instant spell, sorcery spell, activated ability, or triggered
    // ability" (Return the Favor).
    if c.lit("instant spell, sorcery spell, activated ability, or triggered ability") {
        return Some(ctx.add(TargetSpec {
            what: TargetKind::SpellOrAbility(ObjectFilter {
                types: vec!["instant".into(), "sorcery".into()],
                ..ObjectFilter::default()
            }),
            up_to,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        }));
    }
    let mut other = save.s.starts_with("another") || other_word;
    // A spell's "another target permanent": a different one from its
    // earlier target (Hidden Strings).
    if other && ctx.spell && !ctx.targets.is_empty() {
        other = false;
        ctx.different_from = u8::try_from(ctx.targets.len() - 1).ok();
    }
    let player_or_pw = if c.lit("player or planeswalker") {
        Some(TargetKind::PlayerOrPlaneswalker)
    } else if c.lit("opponent or planeswalker") {
        Some(TargetKind::OpponentOrPlaneswalker)
    } else {
        None
    };
    if let Some(what) = player_or_pw {
        return Some(ctx.add(TargetSpec {
            what,
            up_to,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        }));
    }
    if c.word("player") {
        return Some(ctx.add(TargetSpec {
            what: TargetKind::Player(PlayerRel::Any),
            up_to,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        }));
    }
    if c.word("opponent") {
        return Some(ctx.add(TargetSpec {
            what: TargetKind::Player(PlayerRel::Opponent),
            up_to,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        }));
    }
    let mut probe = *c;
    if let Some((mut f, plural)) = filter(&mut probe)
        && plural == many
    {
        // "target enchanted permanent" (Venomous Vines): a permanent with
        // an Aura attached (CR 303.4b), not what this is attached to.
        if f.attached && c.s.starts_with("enchanted ") {
            f.attached = false;
            f.enchanted = true;
        }
        // "noncreature artifact or noncreature enchantment": alternatives
        // that each carry their own adjectives.
        let mut alt = probe;
        if alt.lit(" or ")
            && let Some((g, p2)) = filter(&mut alt)
            && p2 == plural
            && f.controller == PlayerRel::Any
            && g.controller == PlayerRel::Any
            && f.any_of.is_empty()
            && g.any_of.is_empty()
            && (alt.done() || alt.s.starts_with(' ') || alt.s.starts_with(','))
        {
            f = ObjectFilter {
                any_of: vec![f, g],
                ..ObjectFilter::default()
            };
            probe = alt;
        }
        f.other |= other;
        // "target creature that player controls" (in a trigger naming a
        // player), "target creature defending player controls".
        if f.controller == PlayerRel::Any {
            if ctx.trigger
                && !ctx
                    .targets
                    .iter()
                    .any(|t| matches!(t.what, TargetKind::Player(_)))
                && probe.lit(" that player controls")
            {
                f.controller_triggering = true;
            } else if probe.lit(" defending player controls") {
                f.controller_defending = true;
            }
        }
        // "target creature card with power X or less" (Ruthless Technomancer).
        if probe.lit(" with power x or less") {
            f.max_power_x = true;
        } else if probe.lit(" with mana value x or less") {
            f.max_mana_value_x = true;
        } else if probe.lit(" with mana value x") {
            // Lazotep Quarry (CR 107.3a: X from the cost).
            f.mana_value_x = true;
        }
        if probe.lit(" from your graveyard") {
            f.zone = Some(ZoneName::Graveyard);
            f.owner = PlayerRel::You;
        } else if probe.lit(" from an opponent's graveyard") {
            // Disposal Mummy.
            f.zone = Some(ZoneName::Graveyard);
            f.owner = PlayerRel::Opponent;
        } else if probe.lit(" from a graveyard") || probe.lit(" from graveyards") {
            f.zone = Some(ZoneName::Graveyard);
        }
        if probe.lit(" spell") {
            // "target instant or sorcery spell you control" (Mirrorpool).
            if f.controller == PlayerRel::Any {
                if probe.lit(" you control") {
                    f.controller = PlayerRel::You;
                } else if probe.lit(" an opponent controls") {
                    f.controller = PlayerRel::Opponent;
                }
            }
            // "counter target spell with mana value x" (Spell Blast; CR
            // 107.3a: X from the cost).
            if !f.mana_value_x && probe.lit(" with mana value x") {
                f.mana_value_x = true;
            }
            *c = probe;
            return Some(ctx.add(TargetSpec {
                what: TargetKind::Spell(f),
                up_to,
                when: None,
                different_from: None,
                same_zone: false,
                distinct_mana_values: false,
                count_x: false,
                at_least: None,
            }));
        }
        *c = probe;
        return Some(ctx.add(TargetSpec {
            what: TargetKind::Object(f),
            up_to,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        }));
    }
    // "target activated or triggered ability" (Stifle; CR 113.1b, 605.3b:
    // never a mana ability).
    if c.lit("activated or triggered ability") {
        let what = if c.lit(" you control") {
            TargetKind::AbilityControlledBy(PlayerRel::You)
        } else if c.lit(" an opponent controls") {
            TargetKind::AbilityControlledBy(PlayerRel::Opponent)
        } else {
            TargetKind::Ability
        };
        return Some(ctx.add(TargetSpec {
            what,
            up_to,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        }));
    }
    if c.lit("spell or ability") {
        let single_target = c.lit(" with a single target");
        return Some(ctx.add(TargetSpec {
            what: TargetKind::SpellOrAbility(ObjectFilter {
                single_target,
                ..ObjectFilter::default()
            }),
            up_to,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        }));
    }
    if c.lit("spell") {
        let single_target = c.lit(" with a single target");
        // "target spell with mana value 4 or greater" (CR 202.3).
        let (mut min_mana_value, mut max_mana_value) = (None, None);
        let mut probe = *c;
        if probe.lit(" with mana value ")
            && let Some(n) = probe.number().and_then(|n| u32::try_from(n).ok())
        {
            if probe.lit(" or greater") {
                min_mana_value = Some(n);
                *c = probe;
            } else if probe.lit(" or less") {
                max_mana_value = Some(n);
                *c = probe;
            }
        }
        // "counter target spell with mana value x" (Spell Blast; CR 107.3a).
        let mut probe = *c;
        let mana_value_x = probe.lit(" with mana value x") && !probe.s.starts_with(" or ") && {
            *c = probe;
            true
        };
        // "counter target spell that targets a creature you control"
        // (Turn Aside; CR 115.1).
        let mut probe = *c;
        let targets_matching = if (probe.lit(" that targets a ") || probe.lit(" that targets an "))
            && let Some((g, false)) = filter(&mut probe)
            && g.zone.is_none()
        {
            *c = probe;
            Some(Box::new(g))
        } else {
            None
        };
        return Some(ctx.add(TargetSpec {
            what: TargetKind::Spell(ObjectFilter {
                single_target,
                min_mana_value,
                max_mana_value,
                mana_value_x,
                targets_matching,
                ..ObjectFilter::default()
            }),
            up_to,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        }));
    }
    *c = save;
    ctx.exact = None;
    None
}

/// Objects acted on: a target, `~`, "it", or "all/each <filter>".
fn objects(c: &mut Cur, ctx: &mut Ctx) -> Option<ObjectSet> {
    if c.lit("~") {
        return Some(ObjectSet::One(ObjectRef::This));
    }
    // What this Aura or Equipment is attached to (CR 303.4, 301.5).
    if c.lit("enchanted creature") || c.lit("equipped creature") {
        return Some(ObjectSet::One(ObjectRef::AttachedTo));
    }
    if ctx.attached_trigger && c.lit("that creature") {
        return Some(ObjectSet::One(ObjectRef::AttachedTo));
    }
    // "whenever a land you control enters tapped, … untap that land" (Tiller
    // Engine): the triggering object.
    if ctx.trigger
        && ctx.targets.is_empty()
        && (c.lit("that spell")
            || c.lit("that creature")
            || c.lit("that permanent")
            || c.lit("that land")
            || c.lit("that artifact"))
    {
        return Some(ObjectSet::One(ObjectRef::Triggering));
    }
    // "that Wizard": the triggering creature, named by its type (Inalla).
    if ctx.trigger
        && ctx.targets.is_empty()
        && let Some(rest) = c.s.strip_prefix("that ")
        && let Some(word) = rest.split([' ', '.', ',']).next()
        && is_creature_type_word(word)
    {
        c.s = &rest[word.len()..];
        return Some(ObjectSet::One(ObjectRef::Triggering));
    }
    // In a trigger about this object ("when ~ enters, tap target creature.
    // put a flying counter on that creature"), "that creature" is the target.
    if (!ctx.trigger || !ctx.about_other)
        && !ctx.targets.is_empty()
        && (c.lit("that creature") || c.lit("that permanent"))
    {
        return ctx.last().map(|t| ObjectSet::One(ObjectRef::Target(t)));
    }
    // "the exiled card": what a linked ability of this permanent exiled
    // (CR 607.2a; Oblivion Ring).
    if c.lit("the exiled cards") || c.lit("the exiled card") {
        return Some(ObjectSet::One(ObjectRef::Remembered("exiled".into())));
    }
    // "that token gains haste until end of turn": what the effect created.
    if c.lit("that token") || c.lit("those tokens") || c.lit("the token") {
        return Some(ObjectSet::One(ObjectRef::Remembered("token".into())));
    }
    // "exile target nonland permanent. at the beginning of the next end
    // step, return that card to the battlefield": the target, followed to
    // the zone it went to like "it" (CR 400.7j).
    if ctx
        .targets
        .last()
        .is_some_and(|t| matches!(t.what, TargetKind::Object(_)))
        && c.lit("that card")
    {
        return ctx.last().map(|t| ObjectSet::One(ObjectRef::Target(t)));
    }
    if c.word("it") {
        if ctx.attached_it && ctx.targets.is_empty() {
            return Some(ObjectSet::One(ObjectRef::AttachedTo));
        }
        if ctx.about_other && ctx.targets.is_empty() {
            return Some(ObjectSet::One(ObjectRef::Triggering));
        }
        return ctx
            .last()
            .map(|t| ObjectSet::One(ObjectRef::Target(t)))
            .or(Some(ObjectSet::One(ObjectRef::This)));
    }
    if c.lit("all ") || c.lit("each ") {
        let (f, _) = filter(c)?;
        if let Some(who) = controlled_by(c, ctx, &f) {
            return Some(ObjectSet::ControlledBy { who, filter: f });
        }
        return Some(ObjectSet::All(f));
    }
    // "creatures you control get …": a plural noun is every such object.
    let mut probe = *c;
    if let Some((f, true)) = filter(&mut probe) {
        *c = probe;
        // "creatures target player controls get -2/-2" (Arms of Hadar).
        if let Some(who) = controlled_by(c, ctx, &f) {
            return Some(ObjectSet::ControlledBy { who, filter: f });
        }
        return Some(ObjectSet::All(f));
    }
    target(c, ctx).map(|t| ObjectSet::One(ObjectRef::Target(t)))
}

/// "[creature] fights [target creature]", "you may have it fight target
/// creature you don't control" (CR 701.14a). Out of [`clause`] to keep its
/// recursive stack frame small.
#[inline(never)]
fn fight(c: &mut Cur, ctx: &mut Ctx) -> Option<Effect> {
    // "transform ~" (CR 701.27a), kept here off `clause`'s frame.
    if c.lit("transform ~") {
        return Some(Effect::Transform(ObjectSet::One(ObjectRef::This)));
    }
    // "monstrosity 3", "monstrosity x" (CR 701.37a).
    let mut p = *c;
    if p.lit("monstrosity ")
        && let Some(n) = x_or_number(&mut p)
    {
        *c = p;
        return Some(Effect::Monstrosity(n));
    }
    let mark = ctx.targets.len();
    let mut p = *c;
    let may = p.lit("you may have ");
    let out = fight_rest(&mut p, ctx, may);
    if out.is_some() {
        *c = p;
    } else {
        ctx.targets.truncate(mark);
    }
    out
}

fn fight_rest(p: &mut Cur, ctx: &mut Ctx, may: bool) -> Option<Effect> {
    let a = objects(p, ctx)?;
    if !matches!(a, ObjectSet::One(_)) || !p.lit(if may { " fight " } else { " fights " }) {
        return None;
    }
    // "target creature you control fights another target creature": a
    // different creature from the first (CR 115.3, 701.14c).
    let spell = ctx.spell;
    if matches!(a, ObjectSet::One(ObjectRef::Target(_))) {
        ctx.spell = true;
    }
    let b = target(p, ctx);
    ctx.spell = spell;
    let e = Effect::Fight {
        a,
        b: ObjectSet::One(ObjectRef::Target(b?)),
    };
    Some(if may { Effect::May(Box::new(e)) } else { e })
}

/// "[player] creates [tokens]": the rest of the clause as "create [tokens]",
/// created under that player's control. Out of [`clause`] to keep its
/// recursive stack frame small.
#[inline(never)]
fn others_create(rest: &str, who: &PlayerRef, ctx: &mut Ctx) -> Option<Effect> {
    let text = format!("create {rest}");
    let mut c = Cur::new(&text);
    match clause(&mut c, ctx)? {
        Effect::CreateToken {
            token,
            count,
            controller: PlayerRef::You,
            attacking: false,
            tapped,
            remember: None,
        } if c.done() => Some(Effect::CreateToken {
            token,
            count,
            controller: who.clone(),
            attacking: false,
            tapped,
            remember: None,
        }),
        _ => None,
    }
}

/// " that player controls", " target player controls", " target opponent
/// controls" after a filter with no controller of its own.
#[inline(never)]
fn controlled_by(c: &mut Cur, ctx: &mut Ctx, f: &ObjectFilter) -> Option<PlayerRef> {
    if f.controller != PlayerRel::Any || f.zone.is_some() {
        return None;
    }
    if c.lit(" that player controls") {
        return Some(PlayerRef::Triggering);
    }
    for (phrase, rel) in [
        (" target player controls", PlayerRel::Any),
        (" target opponent controls", PlayerRel::Opponent),
    ] {
        if c.lit(phrase) {
            let t = ctx.add(TargetSpec {
                what: TargetKind::Player(rel),
                up_to: None,
                when: None,
                different_from: None,
                same_zone: false,
                distinct_mana_values: false,
                count_x: false,
                at_least: None,
            });
            return Some(PlayerRef::Target(t));
        }
    }
    None
}

fn player(c: &mut Cur, ctx: &mut Ctx) -> Option<PlayerRef> {
    if c.word("you") {
        return Some(PlayerRef::You);
    }
    // "destroy target creature. its owner gains 4 life" (Path of Peace):
    // the target's owner (not "its owner's hand", read elsewhere).
    let mut probe = *c;
    if probe.lit("its owner gains ")
        && let Some(t) = ctx.last()
        && matches!(
            ctx.targets.get(usize::from(t)).map(|s| &s.what),
            Some(TargetKind::Object(_))
        )
    {
        c.lit("its owner");
        return Some(PlayerRef::OwnerOf(ObjectRef::Target(t)));
    }
    // "destroy target land. ~ deals 2 damage to that land's controller"
    // (Melt Terrain): who controlled it, by last known information (CR
    // 608.2h).
    let mut probe = *c;
    if ["land", "artifact", "enchantment", "permanent"]
        .iter()
        .any(|w| probe.lit(&format!("that {w}'s controller")))
        && let Some(t) = ctx.last()
        && matches!(
            ctx.targets.get(usize::from(t)).map(|s| &s.what),
            Some(TargetKind::Object(_))
        )
    {
        *c = probe;
        return Some(PlayerRef::ControllerOf(ObjectRef::Target(t)));
    }
    if c.lit("its controller") {
        // "whenever enchanted land becomes tapped, its controller …": the
        // triggering object's controller.
        if ctx.about_other && ctx.targets.is_empty() {
            return Some(PlayerRef::ControllerOf(ObjectRef::Triggering));
        }
        return Some(
            ctx.last()
                .map_or(PlayerRef::ControllerOf(ObjectRef::This), |t| {
                    PlayerRef::ControllerOf(ObjectRef::Target(t))
                }),
        );
    }
    if c.lit("that player") {
        // "target player mills three cards. … that player mills ten cards
        // instead": the player last named, a target if one was.
        if let Some(t) = ctx.last()
            && matches!(
                ctx.targets.get(usize::from(t)).map(|s| &s.what),
                Some(TargetKind::Player(_))
            )
        {
            return Some(PlayerRef::Target(t));
        }
        // "return target permanent to its owner's hand, then that player
        // discards a card" (Recoil, Dinrova Horror): the card's owner, who
        // is not a triggering player (an enters trigger has none).
        if let Some(t) = ctx.last()
            && ctx.owner_named
            && !ctx.about_other
            && matches!(
                ctx.targets.get(usize::from(t)).map(|s| &s.what),
                Some(TargetKind::Object(_))
            )
        {
            return Some(PlayerRef::OwnerOf(ObjectRef::Target(t)));
        }
        // "destroy target creature an opponent controls. that player loses
        // 3 life" (Dalek Drone): the opponent who controlled it.
        if let Some(t) = ctx.last()
            && !ctx.about_other
            && matches!(
                ctx.targets.get(usize::from(t)).map(|s| &s.what),
                Some(TargetKind::Object(f)) if f.controller == PlayerRel::Opponent
            )
        {
            return Some(PlayerRef::ControllerOf(ObjectRef::Target(t)));
        }
        return Some(PlayerRef::Triggering);
    }
    if c.lit("defending player") {
        return Some(PlayerRef::Defending);
    }
    // "the exiled card's owner" (Skyclave Apparition; CR 607.2a).
    // "whenever an opponent casts a spell, they lose 1 life": in a trigger,
    // "they" is the triggering player.
    if ctx.trigger && c.word("they") {
        return Some(PlayerRef::Triggering);
    }
    target(c, ctx).map(PlayerRef::Target)
}

// ---- costs and mana -------------------------------------------------------------

/// A loyalty ability's cost (CR 606.4): "+2", "−3" (Oracle's minus sign),
/// "0".
fn loyalty_cost(s: &str) -> Option<i32> {
    let (sign, digits) = if let Some(d) = s.strip_prefix('+') {
        (1, d)
    } else if let Some(d) = s.strip_prefix('−').or_else(|| s.strip_prefix('-')) {
        (-1, d)
    } else if s == "0" {
        (0, "0")
    } else {
        return None;
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<i32>().ok().map(|n| sign * n)
}

/// "exile a card from your graveyard", "exile two cards from your graveyard".
/// "exile N [other] [filter] cards from your graveyard": the count, whether
/// the cards are other than this one, and the filter.
fn graveyard_exile_cost(c: &mut Cur) -> Option<(u32, bool, Option<ObjectFilter>)> {
    let mut p = *c;
    if !p.lit("exile ") {
        return None;
    }
    let n = u32::try_from(p.number()?).ok()?;
    if p.lit(" cards from your graveyard") || p.lit(" card from your graveyard") {
        *c = p;
        return Some((n, false, None));
    }
    // "exile three other cards from your graveyard" (escape, CR 702.138a).
    if p.lit(" other cards from your graveyard") || p.lit(" other card from your graveyard") {
        *c = p;
        return Some((n, true, None));
    }
    // "exile a creature card from your graveyard" (CR 601.2h).
    p.lit(" ");
    let (mut f, _) = filter(&mut p)?;
    if !(p.lit(" cards from your graveyard")
        || p.lit(" card from your graveyard")
        || p.lit(" from your graveyard"))
    {
        return None;
    }
    *c = p;
    let other = std::mem::take(&mut f.other);
    Some((n, other, (f != ObjectFilter::default()).then_some(f)))
}

fn cost_list(s: &str) -> Option<Vec<CostPart>> {
    let mut out = Vec::new();
    // "remove three quest counters from ~ and sacrifice it": two costs.
    let s = s
        .replace(" from ~ and sacrifice it", " from ~, sacrifice ~")
        .replace(" from ~ and sacrifice ~", " from ~, sacrifice ~");
    for part in s.split(", ") {
        let mut c = Cur::new(part);
        let p = if c.lit("{t}") {
            CostPart::Tap
        } else if c.lit("tap enchanted creature") {
            CostPart::TapAttached
        } else if c.lit("{q}") {
            CostPart::Untap
        } else if c.lit("exert ~") {
            CostPart::Exert
        } else if let Some(m) = c.mana() {
            CostPart::Mana(m)
        } else if c.lit("sacrifice ~") {
            CostPart::Sacrifice(ObjectSet::One(ObjectRef::This))
        } else if c.lit("exile ~ from your graveyard") {
            CostPart::ExileSelf
        } else if c.lit("exile ~") {
            // Exiling the permanent itself (Balthor; CR 601.2h, 118.3).
            CostPart::Exile {
                what: ObjectFilter {
                    this: true,
                    ..ObjectFilter::default()
                },
                remember: "exiled_self".into(),
            }
        } else if let Some((count, other, filter)) = graveyard_exile_cost(&mut c) {
            CostPart::ExileFromGraveyard {
                count,
                other,
                filter,
            }
        } else if c.s.starts_with("pay {e}") {
            c.lit("pay ");
            let mut n = 0;
            while c.lit("{e}") {
                n += 1;
            }
            CostPart::PayEnergy(Quantity::Fixed(n))
        } else if c.s.starts_with("pay {") {
            // "discard a card or pay {5}" (Lightning Axe).
            c.lit("pay ");
            CostPart::Mana(c.mana()?)
        } else if c.lit("put ") {
            // "put a verse counter on ~" (Yisan; CR 118.3).
            let n = u32::try_from(c.number()?).ok()?;
            c.lit(" ");
            let counter = counter_kind(&mut c)?;
            if !(c.lit(" counter on ~") || c.lit(" counters on ~")) {
                return None;
            }
            CostPart::PutCounters { counter, amount: n }
        } else if c.lit("blight ") {
            // CR 701.68a.
            CostPart::Blight(u32::try_from(c.number()?).ok()?)
        } else if c.s.starts_with("remove ") && c.s.contains(" from among ") {
            // "remove three counters from among creatures you control".
            c.lit("remove ");
            let n = u32::try_from(c.number()?).ok()?;
            if !(c.lit(" counters from among ") || c.lit(" counter from among ")) {
                return None;
            }
            let (f, true) = filter(&mut c)? else {
                return None;
            };
            if f.controller != PlayerRel::You {
                return None;
            }
            CostPart::RemoveCountersAmong {
                filter: f,
                amount: n,
            }
        } else if c.s.starts_with("remove x ") || c.s.starts_with("remove any number of ") {
            // "remove x storage counters from ~" (CR 107.3a, 118.3).
            let any_number = c.lit("remove any number of ");
            if !any_number {
                c.lit("remove x ");
            }
            let counter = counter_kind(&mut c)?;
            if !c.lit(" counters from ~") {
                return None;
            }
            CostPart::RemoveXCounters {
                counter,
                any_number,
            }
        } else if c.lit("remove ") {
            // "remove a depletion counter from ~" (CR 118.3).
            let n = u32::try_from(c.number()?).ok()?;
            c.lit(" ");
            let counter = counter_kind(&mut c)?;
            if !(c.lit(" counter from ~") || c.lit(" counters from ~")) {
                return None;
            }
            CostPart::RemoveCounters { counter, amount: n }
        } else if c.lit("tap ") {
            // "tap an untapped Dwarf you control" (CR 118.3).
            let n = u32::try_from(c.number()?).ok()?;
            if !c.lit(" untapped ") {
                return None;
            }
            let (f, plural) = filter(&mut c)?;
            if plural != (n != 1) || f.controller != PlayerRel::You {
                return None;
            }
            CostPart::TapUntapped { what: f, count: n }
        } else if c.lit("return ") {
            // "return a forest you control to its owner's hand" (CR 118.3);
            // "return another creature you control …" (Quickling).
            let another = c.lit("another ");
            let n = if another { 1 } else { c.number()? };
            c.lit(" ");
            let (mut f, plural) = filter(&mut c)?;
            f.other |= another;
            if plural != (n != 1)
                || f.controller != PlayerRel::You
                || !(c.lit(" to its owner's hand") || c.lit(" to their owner's hand"))
            {
                return None;
            }
            CostPart::ReturnToHand {
                what: f,
                count: u32::try_from(n).ok()?,
            }
        } else if c.lit("sacrifice ") {
            let another = c.lit("another ");
            // "sacrifice x artifacts": X is announced (CR 107.3a).
            let x = !another && c.lit("x ");
            let n = if another || x { 1 } else { c.number()? };
            c.lit(" ");
            let (mut f, plural) = filter(&mut c)?;
            f.other |= another;
            // "a creature" / "three creatures" / "x artifacts".
            if plural != (x || n != 1) {
                return None;
            }
            // "sacrifice three artifact tokens with different names"
            // (Transmutation Font; CR 201.2).
            if !x && !another && n > 1 && c.lit(" with different names") {
                CostPart::SacrificeDifferentNames {
                    what: f,
                    count: u32::try_from(n).ok()?,
                }
            } else {
                CostPart::Sacrifice(ObjectSet::ChosenFrom {
                    who: PlayerRef::You,
                    zone: ZoneName::Battlefield,
                    filter: f,
                    count: if x {
                        Quantity::Expr(QuantityExpr::X)
                    } else {
                        Quantity::Fixed(n)
                    },
                })
            }
        } else if c.lit("pay life equal to the number of colors in your commanders' color identity")
        {
            CostPart::PayLife(Quantity::Expr(QuantityExpr::CommanderIdentityColors))
        } else if c.lit("pay ") {
            // "pay x life": X is announced (CR 107.3a; Toxic Deluge).
            let q = if c.lit("x") {
                Quantity::Expr(QuantityExpr::X)
            } else {
                Quantity::Fixed(c.number()?)
            };
            if !c.lit(" life") {
                return None;
            }
            CostPart::PayLife(q)
        } else if c.lit("discard your hand") {
            CostPart::Discard(DiscardSpec::Hand)
        } else if c.lit("discard ~") {
            CostPart::Discard(DiscardSpec::Chosen {
                count: Quantity::Fixed(1),
                filter: ObjectFilter {
                    this: true,
                    ..ObjectFilter::default()
                },
            })
        } else if c.lit("discard ") {
            // "discard x cards": X is announced (CR 107.3a).
            let q = if c.lit("x") {
                Quantity::Expr(QuantityExpr::X)
            } else {
                Quantity::Fixed(c.number()?)
            };
            // " cards" first: " card" is its prefix.
            if !(c.lit(" cards") || c.lit(" card")) {
                // "discard a land card" (Fallow Wurm; CR 701.9a).
                let mut p = c;
                if q == Quantity::Fixed(1)
                    && p.lit(" ")
                    && let Some((f, false)) = filter(&mut p)
                    // The filter may stop before " card" ("land card").
                    && (p.done() || (p.lit(" card") && p.done()))
                    && f.zone.is_none()
                    && f.controller == PlayerRel::Any
                    && !f.types.is_empty()
                {
                    c = p;
                    out.push(CostPart::Discard(DiscardSpec::Chosen {
                        count: q,
                        filter: f,
                    }));
                    continue;
                }
                return None;
            }
            // "discard a card at random" (Ogre Shaman; CR 701.9b).
            if c.lit(" at random") {
                CostPart::Discard(DiscardSpec::Random(q))
            } else {
                CostPart::Discard(DiscardSpec::Chosen {
                    count: q,
                    filter: ObjectFilter::default(),
                })
            }
        } else {
            return None;
        };
        if !c.done() {
            return None;
        }
        out.push(p);
    }
    Some(out)
}

fn mana_spec(c: &mut Cur) -> Option<ManaSpec> {
    // "x {g} or x {w}" (Brigid, Doun's Mind): all X of one of them.
    {
        let mut p = *c;
        if p.lit("x ")
            && let Some(a) = p.mana()
            && p.lit(" or x ")
            && let Some(b) = p.mana()
        {
            *c = p;
            return Some(ManaSpec::SameOfTimes {
                options: vec![a, b],
                times: Quantity::Expr(QuantityExpr::X),
            });
        }
    }
    if c.lit("one mana of the chosen color") {
        return Some(ManaSpec::ChosenColor("chosen_color".into()));
    }
    if c.lit("one mana of any color in your commander's color identity") {
        return Some(ManaSpec::CommanderIdentity);
    }
    // CR 106.7 (Exotic Orchard, Reflecting Pool).
    if c.lit("one mana of any color that a land an opponent controls could produce") {
        return Some(ManaSpec::OpponentLandColors);
    }
    if c.lit("one mana of any type that a land you control could produce") {
        return Some(ManaSpec::YourLandTypes);
    }
    // "one mana of any of the exiled cards' colors" (Pit of Offerings): what
    // a linked ability of this permanent exiled (CR 607.2a).
    if c.lit("one mana of any of the exiled cards' colors")
        || c.lit("one mana of any of the exiled card's colors")
    {
        return Some(ManaSpec::ColorOf(ObjectRef::Remembered("exiled".into())));
    }
    // "one mana of any color among legendary permanents you control"
    // (Plaza of Heroes, Mox Amber; CR 105.2).
    if c.s.starts_with("one mana of any color among ") {
        let mut p = Cur::new(&c.s["one mana of any color among ".len()..]);
        if let Some((f, true)) = filter(&mut p) {
            c.s = p.s;
            return Some(ManaSpec::ColorsAmong(f));
        }
        return None;
    }
    if c.lit("one mana of any color") {
        return Some(ManaSpec::AnyColor(Quantity::Fixed(1)));
    }
    if c.lit("x mana of any one color") {
        return Some(ManaSpec::AnyOneColor(Quantity::Expr(QuantityExpr::X)));
    }
    // "add x mana in any combination of {w} and/or {u}" (Calciform Pools).
    let mut probe = *c;
    if probe.lit("x mana in any combination of ")
        && let Some(a) = probe.mana()
        && (probe.lit(" and/or ") || probe.lit(", and/or "))
        && let Some(b) = probe.mana()
    {
        *c = probe;
        return Some(ManaSpec::OneOfTimes {
            options: vec![a, b],
            times: Quantity::Expr(QuantityExpr::X),
        });
    }
    let save = *c;
    if let Some(n) = c.number() {
        if c.lit(" mana of any one color") {
            return Some(ManaSpec::AnyOneColor(Quantity::Fixed(n)));
        }
        if c.lit(" mana in any combination of colors") {
            return Some(ManaSpec::AnyColor(Quantity::Fixed(n)));
        }
        // "add six {g}" (Castle Garenbrig): N of one symbol.
        let mut probe = *c;
        if n >= 2
            && probe.lit(" ")
            && let Some(m) = probe.mana()
            && m.matches('{').count() == 1
        {
            *c = probe;
            return Some(ManaSpec::Times {
                mana: m,
                times: Quantity::Fixed(n),
            });
        }
        let mut probe = *c;
        if probe.lit(" mana in any combination of ")
            && let Some(a) = probe.mana()
        {
            let mut options = vec![a];
            loop {
                if probe.lit(", and/or ") || probe.lit(" and/or ") {
                    if let Some(m) = probe.mana() {
                        options.push(m);
                    }
                    break;
                }
                if !probe.lit(", ") {
                    break;
                }
                match probe.mana() {
                    Some(m) => options.push(m),
                    None => break,
                }
            }
            if options.len() >= 2 {
                *c = probe;
                return Some(ManaSpec::OneOfTimes {
                    options,
                    times: Quantity::Fixed(n),
                });
            }
        }
        *c = save;
    }
    let mut probe = *c;
    if probe.lit("an amount of ")
        && let Some(m) = probe.mana()
        && probe.lit(" equal to ")
    {
        // equal_qty needs a context; "~'s power", "the number of …" need none.
        let ctx = Ctx::default();
        if let Some(q) = equal_qty(&mut probe, &ctx) {
            *c = probe;
            return Some(ManaSpec::Times { mana: m, times: q });
        }
    }
    let first = c.mana()?;
    if c.lit(" or one mana of the chosen color") {
        return Some(ManaSpec::FixedOrChosenColor {
            fixed: first,
            store: "chosen_color".into(),
        });
    }
    // "add {c} for each food you control" (Bag End Banquet).
    let mut probe = *c;
    if probe.lit(" for each ")
        && let Some(q) = for_each_qty(&mut probe)
    {
        *c = probe;
        return Some(ManaSpec::Times {
            mana: first,
            times: Quantity::Expr(q),
        });
    }
    let mut options = vec![first];
    loop {
        if c.lit(", or ") || c.lit(" or ") || c.lit(", ") {
            options.push(c.mana()?);
        } else {
            break;
        }
    }
    Some(if options.len() == 1 {
        ManaSpec::Fixed(options.remove(0))
    } else {
        ManaSpec::OneOf(options)
    })
}

// ---- effects -------------------------------------------------------------------

/// Whole-text templates kept out of [`effect_text`] so its stack frame
/// stays small: Cream of the Crop, Etali, Primal Conqueror and Primal
/// Sickness, Chandra, Flameshaper's +2.
#[inline(never)]
fn whole_text_templates(text: &str, ctx: &mut Ctx) -> Option<Effect> {
    // "you may look at the top x cards of your library, where x is that
    // creature's power. if you do, put one of those cards on top of your
    // library and the rest on the bottom of your library in any order"
    // (Cream of the Crop): X is fixed as it resolves (CR 608.2h).
    if let Some(rest) =
        text.strip_prefix("you may look at the top x cards of your library, where x is ")
        && let Some((q, put)) = rest.split_once(". if you do, put ")
        && let Some(look @ Effect::LookAtTop { .. }) = look_put_rest(&format!(
            "look at the top x cards of your library. put {put}"
        ))
    {
        let mut c = Cur::new(q);
        let x = equal_qty(&mut c, ctx)?;
        if !c.done() {
            return None;
        }
        return Some(Effect::May(Box::new(Effect::WithX {
            x,
            effect: Box::new(look),
        })));
    }
    // "each player exiles cards from the top of their library until they
    // exile a nonland card. you may cast any number of spells from among the
    // nonland cards exiled this way without paying their mana costs" (Etali,
    // Primal Conqueror; APNAP order, CR 101.4).
    if text
        == "each player exiles cards from the top of their library until they exile a nonland card. you may cast any number of spells from among the nonland cards exiled this way without paying their mana costs"
    {
        return Some(Effect::Seq(vec![
            Effect::ForEachPlayer {
                players: PlayerRel::Any,
                effect: Box::new(Effect::AsPlayer {
                    who: PlayerRef::Each,
                    effect: Box::new(Effect::ExileUntil {
                        until: ObjectFilter {
                            not_types: vec!["land".into()],
                            ..ObjectFilter::default()
                        },
                        named_differently_from: None,
                        hit: "exiled_hit".into(),
                        all: "exiled_all".into(),
                    }),
                }),
            },
            Effect::CastAnyNumberFree(ObjectSet::One(ObjectRef::Remembered("exiled_hit".into()))),
        ]));
    }
    // "they get that many poison counters" after combat damage to a player
    // (Etali, Primal Sickness; CR 122.1f).
    if ctx.trigger
        && (text == "they get that many poison counters"
            || text == "that player gets that many poison counters")
    {
        return Some(Effect::GetPoison {
            who: PlayerRef::Triggering,
            count: Quantity::Expr(QuantityExpr::TriggeringAmount),
        });
    }
    // "exile the top three cards of your library. choose one. you may play
    // that card this turn" (Chandra, Flameshaper), after other sentences.
    if let Some(head) =
        text.strip_suffix(" cards of your library. choose one. you may play that card this turn")
        && let Some((before, n)) = head.rsplit_once("exile the top ")
        && (before.is_empty() || before.ends_with(". "))
        && let Some(n) = Cur::new(n).number().filter(|n| *n > 1)
    {
        let pick = Effect::Seq(vec![
            Effect::Exile {
                what: ObjectSet::TopOfLibrary {
                    owner: PlayerRef::You,
                    count: Quantity::Fixed(n),
                },
                face_down: false,
                remember: Some("impulse".into()),
            },
            Effect::ChooseOneOf {
                what: ObjectSet::One(ObjectRef::Remembered("impulse".into())),
                remember: "chosen".into(),
            },
            Effect::MayPlay {
                what: ObjectSet::One(ObjectRef::Remembered("chosen".into())),
                lands: true,
                any_mana: false,
                while_exiled: false,
                until_next_turn: false,
                until_end_step: false,
                free: false,
                only: None,
                owner_draws: false,
                until_another_exiled: false,
                if_control: None,
            },
        ]);
        if before.is_empty() {
            return Some(pick);
        }
        let first = effect_text(before.trim_end_matches(". "), ctx)?;
        return Some(Effect::Seq(vec![first, pick]));
    }
    None
}

/// One or more sentences of effect text.
fn effect_text(text: &str, ctx: &mut Ctx) -> Option<Effect> {
    let text = text.trim().trim_end_matches('.');
    if let Some(e) = look_put_rest(text) {
        return Some(e);
    }
    if let Some(e) = reveal_until_text(text, ctx) {
        return Some(e);
    }
    if let Some(e) = put_exiled_with(text) {
        return Some(e);
    }
    if let Some(e) = look_then_sacrifice(text, ctx) {
        return Some(e);
    }
    // "Counter target spell[ unless its controller pays {X}]. If that spell
    // is countered this way, exile it instead of putting it into its owner's
    // graveyard" (Assert Authority, Syncopate; CR 701.6a, 614.1a).
    if let Some(head) = text.strip_suffix(
        ". if that spell is countered this way, exile it instead of putting it into its owner's graveyard",
    ) && head.starts_with("counter ")
    {
        let mark = ctx.targets.len();
        match effect_text(head, ctx) {
            Some(Effect::Counter(what)) => return Some(Effect::CounterAndExile(what)),
            Some(Effect::Unless {
                payer,
                cost,
                effect,
            }) if matches!(*effect, Effect::Counter(_)) => {
                let Effect::Counter(what) = *effect else {
                    return None;
                };
                return Some(Effect::Unless {
                    payer,
                    cost,
                    effect: Box::new(Effect::CounterAndExile(what)),
                });
            }
            _ => ctx.targets.truncate(mark),
        }
    }
    // "Counter target spell. If that spell is countered this way, put it on
    // top of its owner's library instead of into that player's graveyard"
    // (Memory Lapse; CR 701.6a).
    if let Some(head) = text.strip_suffix(
        ". if that spell is countered this way, put it on top of its owner's library instead of into that player's graveyard",
    ) && head.starts_with("counter ")
    {
        let mark = ctx.targets.len();
        match effect_text(head, ctx) {
            Some(Effect::Counter(what @ ObjectSet::One(ObjectRef::Target(_)))) => {
                return Some(Effect::CounterToTopOfLibrary(what));
            }
            _ => ctx.targets.truncate(mark),
        }
    }
    // "return target instant or sorcery card from your graveyard or exiled
    // card with flashback you own to your hand" (Sorceress's Schemes): one
    // target in either zone (CR 115.1, 702.34a).
    if let Some(rest) = text.strip_prefix(
        "return target instant or sorcery card from your graveyard or exiled card with flashback you own to your hand",
    ) {
        let mut c = Cur::new("instant or sorcery card");
        let (mut spell, _) = filter(&mut c)?;
        spell.zone = Some(ZoneName::Graveyard);
        spell.owner = PlayerRel::You;
        let exiled = ObjectFilter {
            zone: Some(ZoneName::Exile),
            owner: PlayerRel::You,
            with_keyword: vec![Keyword::Flashback(Vec::new())],
            ..ObjectFilter::default()
        };
        let slot = u8::try_from(ctx.targets.len()).ok()?;
        ctx.targets.push(TargetSpec {
            what: TargetKind::Object(ObjectFilter {
                any_of: vec![spell, exiled],
                ..ObjectFilter::default()
            }),
            up_to: None,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        });
        let back = Effect::Move {
            what: ObjectSet::One(ObjectRef::Target(slot)),
            to: Destination::Hand,
            under_owners: false,
        };
        let rest = rest.trim_start_matches('.').trim();
        if rest.is_empty() {
            return Some(back);
        }
        let then = effect_text(rest, ctx)?;
        return Some(Effect::Seq(vec![back, then]));
    }
    // Sarinth Steelseeker: a land to the hand, or else maybe the graveyard.
    if text
        == "look at the top card of your library. if it's a land card, you may reveal it and put it into your hand. if you don't put the card into your hand, you may put it into your graveyard"
    {
        return Some(Effect::LookAtTopEach {
            who: PlayerRef::You,
            count: Quantity::Fixed(1),
            takes: vec![
                TakeSpec {
                    filter: ObjectFilter {
                        types: vec!["land".into()],
                        ..ObjectFilter::default()
                    },
                    up_to: 1,
                    to: Destination::Hand,
                    remember: None,
                    exactly: false,
                },
                TakeSpec {
                    filter: ObjectFilter::default(),
                    up_to: 1,
                    to: Destination::Graveyard,
                    remember: None,
                    exactly: false,
                },
            ],
            rest: RestOrder::TopAnyOrder,
        });
    }
    // Plunge into Darkness: "pay any amount of life, then look at that many
    // cards from the top of your library. put one of those cards into your
    // hand and exile the rest" (CR 119.4).
    if text
        == "pay any amount of life, then look at that many cards from the top of your library. put one of those cards into your hand and exile the rest"
    {
        let paid = Quantity::Expr(QuantityExpr::Var("life_paid".into()));
        return Some(Effect::Seq(vec![
            Effect::Choose {
                what: ChoiceSpec::LifeAmount,
                store: "life_paid".into(),
            },
            Effect::Pay {
                who: PlayerRef::You,
                cost: vec![CostPart::PayLife(paid.clone())],
            },
            Effect::LookAtTop {
                who: PlayerRef::You,
                count: paid,
                take: Some(TakeSpec {
                    filter: ObjectFilter::default(),
                    up_to: 1,
                    to: Destination::Hand,
                    remember: None,
                    exactly: true,
                }),
                rest: RestOrder::Exile,
            },
        ]));
    }
    if let Some(e) = create_role(text, ctx) {
        return Some(e);
    }
    if let Some(e) = create_token_choice(text) {
        return Some(e);
    }
    // Grinning Totem.
    if text
        == "search target opponent's library for a card and exile it. then that player shuffles. until the beginning of your next upkeep, you may play that card. at the beginning of your next upkeep, if you haven't played it, put it into its owner's graveyard"
    {
        let mut c = Cur::new("target opponent");
        let slot = target(&mut c, ctx)?;
        let them = PlayerRef::Target(slot);
        let card = ObjectSet::One(ObjectRef::Remembered("searched".into()));
        return Some(Effect::Seq(vec![
            Effect::Search {
                who: PlayerRef::You,
                filter: ObjectFilter::default(),
                count: Quantity::Fixed(1),
                to: Destination::Exile,
                reveal: false,
                max_mana_value: None,
                graveyard: false,
                rest_to: None,
                remember: Some("searched".into()),
                up_to: false,
                different_names: false,
                split: None,
                library: Some(them.clone()),
                hold: false,
                min_mana_value: None,
            },
            Effect::Shuffle(them),
            Effect::MayPlayUntilYourUpkeep(card.clone()),
            Effect::Delayed {
                at: Trigger::BeginningOf {
                    step: StepName::Upkeep,
                    whose: PlayerRel::You,
                },
                effect: Box::new(Effect::Move {
                    what: card,
                    to: Destination::Graveyard,
                    under_owners: false,
                }),
                about: None,
            },
        ]));
    }
    // Rowan, Scion of War.
    if text
        == "spells you cast this turn that are black and/or red cost {x} less to cast, where x is the amount of life you lost this turn"
    {
        return Some(Effect::CostLessThisTurn {
            spells: ObjectFilter {
                color: Some("BR".into()),
                controller: PlayerRel::You,
                ..ObjectFilter::default()
            },
            amount: Quantity::Expr(QuantityExpr::LifeLostThisTurn(PlayerRef::You)),
        });
    }
    // Agadeem's Awakening.
    if text
        == "return from your graveyard to the battlefield any number of target creature cards that each have a different mana value x or less"
    {
        let slot = u8::try_from(ctx.targets.len()).ok()?;
        ctx.targets.push(TargetSpec {
            what: TargetKind::Object(ObjectFilter {
                types: vec!["creature".into()],
                zone: Some(ZoneName::Graveyard),
                owner: PlayerRel::You,
                max_mana_value_x: true,
                ..ObjectFilter::default()
            }),
            up_to: Some(u32::MAX),
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: true,
            count_x: false,
            at_least: None,
        });
        return Some(Effect::Move {
            what: ObjectSet::One(ObjectRef::Target(slot)),
            to: Destination::Battlefield,
            under_owners: false,
        });
    }
    // The Black Gate.
    if text
        == "choose a player with the most life or tied for most life. target creature can't be blocked by creatures that player controls this turn"
    {
        let slot = u8::try_from(ctx.targets.len()).ok()?;
        ctx.targets.push(TargetSpec {
            what: TargetKind::Object(ObjectFilter {
                types: vec!["creature".into()],
                ..ObjectFilter::default()
            }),
            up_to: None,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        });
        return Some(Effect::Seq(vec![
            Effect::Choose {
                what: ChoiceSpec::PlayerMostLife,
                store: "most_life".into(),
            },
            Effect::CantBeBlockedByPlayerThisTurn {
                what: ObjectSet::One(ObjectRef::Target(slot)),
                player: PlayerRef::Chosen("most_life".into()),
            },
        ]));
    }
    // Savage Summoning.
    if text
        == "the next creature spell you cast this turn can be cast as though it had flash. that spell can't be countered. that creature enters with an additional +1/+1 counter on it"
    {
        return Some(Effect::NextSpellBoon {
            filter: ObjectFilter {
                types: vec!["creature".into()],
                ..ObjectFilter::default()
            },
            flash: true,
            uncounterable: true,
            counter: Some(CounterKind::PlusOne),
        });
    }
    // "each player gains control of all creatures they own" (Homeward Path).
    if let Some(what) = text
        .strip_prefix("each player gains control of all ")
        .and_then(|r| r.strip_suffix(" they own"))
    {
        let mut c = Cur::new(what);
        if let Some((f, true)) = filter(&mut c)
            && c.done()
            && f.controller == PlayerRel::Any
        {
            return Some(Effect::OwnersGainControl(f));
        }
    }
    // Surgical Extraction.
    if text
        == "choose target card in a graveyard other than a basic land card. search its owner's graveyard, hand, and library for any number of cards with the same name as that card and exile them. then that player shuffles"
    {
        let slot = u8::try_from(ctx.targets.len()).ok()?;
        ctx.targets.push(TargetSpec {
            what: TargetKind::Object(ObjectFilter {
                zone: Some(ZoneName::Graveyard),
                not_supertypes: vec!["basic".into()],
                ..ObjectFilter::default()
            }),
            up_to: None,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        });
        return Some(Effect::Seq(vec![
            Effect::ExileSameName(ObjectRef::Target(slot)),
            Effect::Shuffle(PlayerRef::OwnerOf(ObjectRef::Target(slot))),
        ]));
    }
    // "each player may discard their hand and draw five cards. then ~ deals 5
    // damage to each opponent who discarded their hand this way" (Snort):
    // each player in APNAP order (CR 101.4). An opponent who did is dealt
    // the damage as their turn in the loop ends; nothing is checked or
    // goes on the stack mid-resolution, so that's the same.
    if let Some(rest) = text.strip_prefix("each player may discard their hand and draw ") {
        let mut c = Cur::new(rest);
        let n = draw_amount(&mut c)?;
        if !c.lit(". then ~ deals ") {
            return None;
        }
        let m = c.number()?;
        if !c.lit(" damage to each opponent who discarded their hand this way") || !c.done() {
            return None;
        }
        return Some(Effect::ForEachPlayer {
            players: PlayerRel::Any,
            effect: Box::new(Effect::IfDoes {
                who: PlayerRef::Each,
                action: Box::new(Effect::Discard {
                    who: PlayerRef::Each,
                    what: DiscardSpec::Hand,
                }),
                then: Box::new(Effect::Seq(vec![
                    Effect::Draw {
                        who: PlayerRef::Each,
                        amount: Quantity::Fixed(n),
                    },
                    Effect::If {
                        condition: Condition::PlayerIsOpponent(PlayerRef::Each),
                        then: Box::new(Effect::DealDamage {
                            to: Recipient::Player(PlayerRef::Each),
                            amount: Quantity::Fixed(m),
                        }),
                        otherwise: None,
                    },
                ])),
                otherwise: None,
            }),
        });
    }
    // "remove a -1/-1 counter from ~" (Moonshadow; as many as there are,
    // CR 609.3).
    // (A closure: "remove it from combat" isn't this and must fall through.)
    if let Some(rest) = text.strip_prefix("remove ")
        && let Some(e) = (|| {
            let mut c = Cur::new(rest);
            let n = if c.lit("a ") {
                1
            } else {
                let n = c.number()?;
                c.lit(" ").then_some(n)?
            };
            let counter = counter_kind(&mut c)?;
            let tail = if n == 1 {
                " counter from ~"
            } else {
                " counters from ~"
            };
            (c.s == tail).then_some(Effect::RemoveCounters {
                what: ObjectSet::One(ObjectRef::This),
                counter,
                amount: Quantity::Fixed(n),
            })
        })()
    {
        return Some(e);
    }
    // "look at the top x cards of your library, where x is ~'s power. put …"
    // (Famished Worldsire).
    if let Some(rest) = text.strip_prefix("look at the top x cards of your library, where x is ")
        && let Some((q, tail)) = rest.split_once(". ")
    {
        let mut c = Cur::new(q);
        if let Some(x) = equal_qty(&mut c, ctx)
            && c.done()
            && let Some(inner) =
                look_put_rest(&format!("look at the top x cards of your library. {tail}"))
        {
            return Some(Effect::WithX {
                x,
                effect: Box::new(inner),
            });
        }
    }
    // A look or reveal followed by more sentences ("… put the rest into your
    // graveyard. create a 0/1 … token", Malevolent Rumble).
    if text.starts_with("reveal the top ") || text.starts_with("look at the top ") {
        for (i, _) in text.match_indices(". ") {
            if let Some(look) = look_put_rest(&text[..i]) {
                let mark = ctx.targets.len();
                if let Some(next) = effect_text(&text[i + 2..], ctx) {
                    return Some(Effect::Seq(vec![look, next]));
                }
                ctx.targets.truncate(mark);
            }
        }
    }
    if let Some(e) = reflexive(text, ctx) {
        return Some(e);
    }
    if let Some(e) = temp_cost_change(text) {
        return Some(e);
    }
    // "detain target creature an opponent controls" (CR 701.35a).
    // Jolted Awake: "choose up to one target artifact or creature card in
    // your graveyard. you get {e}{e}. then you may pay an amount of {e}
    // equal to that card's mana value. if you do, return it from your
    // graveyard to the battlefield" (CR 107.14, 122.1, 608.2c).
    if let Some(rest) = text.strip_prefix("choose up to one target ")
        && let Some((what, tail)) = rest.split_once(" card in your graveyard. you get ")
        && let Some(energy) = tail.strip_suffix(". then you may pay an amount of {e} equal to that card's mana value. if you do, return it from your graveyard to the battlefield")
        && energy.starts_with("{e}")
        && energy.len() % 3 == 0
        && energy.as_bytes().chunks(3).all(|ch| ch == b"{e}")
    {
        let mut c = Cur::new(what);
        if let Some((mut f, false)) = filter(&mut c)
            && c.done()
            && f.zone.is_none()
            && f.controller == PlayerRel::Any
        {
            f.zone = Some(ZoneName::Graveyard);
            f.owner = PlayerRel::You;
            let t = ctx.add(TargetSpec {
                what: TargetKind::Object(f),
                up_to: Some(1),
                when: None,
                different_from: None,
                same_zone: false,
                distinct_mana_values: false,
                count_x: false,
                at_least: None,
            });
            let n = i64::try_from(energy.len() / 3).unwrap_or(0);
            return Some(Effect::Seq(vec![
                Effect::GainEnergy {
                    who: PlayerRef::You,
                    amount: Quantity::Fixed(n),
                },
                Effect::IfDoes {
                    who: PlayerRef::You,
                    action: Box::new(Effect::Pay {
                        who: PlayerRef::You,
                        cost: vec![CostPart::PayEnergy(Quantity::Expr(
                            QuantityExpr::ManaValueOf(ObjectRef::Target(t)),
                        ))],
                    }),
                    then: Box::new(Effect::Move {
                        what: ObjectSet::One(ObjectRef::Target(t)),
                        to: Destination::Battlefield,
                        under_owners: false,
                    }),
                    otherwise: None,
                },
            ]));
        }
    }
    // Metalworker: "reveal any number of artifact cards in your hand. add
    // {c}{c} for each card revealed this way" (CR 701.20a, 605.1a).
    if let Some(rest) = text.strip_prefix("reveal any number of ")
        && let Some((what, tail)) = rest.split_once(" cards in your hand. add ")
        && let Some(mana) = tail.strip_suffix(" for each card revealed this way")
        && mana.starts_with('{')
        && !mana.contains(' ')
    {
        let mut c = Cur::new(what);
        if let Some((filter, false)) = filter(&mut c)
            && c.done()
            && filter.zone.is_none()
            && filter.controller == PlayerRel::Any
        {
            return Some(Effect::AddMana {
                mana: ManaSpec::PerRevealed {
                    mana: mana.to_uppercase(),
                    filter,
                },
                spend_only_on: None,
                for_abilities: false,
                also_abilities: false,
                uncounterable: false,
                to: None,
                keep_until_end_of_turn: false,
            });
        }
    }
    // Nykthos: a mana ability (CR 605.1a) whose color is chosen as it
    // resolves and whose amount is the devotion to it (CR 700.5).
    if text
        == "choose a color. add an amount of mana of that color equal to your devotion to that color"
    {
        return Some(Effect::AddMana {
            mana: ManaSpec::DevotionOfChosen,
            spend_only_on: None,
            for_abilities: false,
            also_abilities: false,
            uncounterable: false,
            to: None,
            keep_until_end_of_turn: false,
        });
    }
    if let Some(e) = whole_text_templates(text, ctx) {
        return Some(e);
    }
    if text.starts_with("detain ") {
        let mut c = Cur::new(text);
        c.lit("detain ");
        let mark = ctx.targets.len();
        if let Some(what) = objects(&mut c, ctx)
            && c.done()
        {
            return Some(Effect::Detain(what));
        }
        ctx.targets.truncate(mark);
    }
    // "mill five cards, then put any number of creature cards milled this
    // way into your hand" (Vivien on the Hunt; CR 701.13a).
    if let Some(rest) = text.strip_prefix("mill ")
        && let Some((n, rest)) = rest.split_once(" cards, then put any number of ")
        && let Some(n) = Cur::new(n).number()
        && let Some(noun) = rest.strip_suffix(" milled this way into your hand")
    {
        let mut c = Cur::new(noun);
        if let Some((mut f, true)) = filter(&mut c)
            && c.done()
            && f.remembered.is_none()
        {
            f.remembered = Some("milled".into());
            return Some(Effect::Seq(vec![
                Effect::Mill {
                    who: PlayerRef::You,
                    count: Quantity::Fixed(n),
                    remember: Some("milled".into()),
                },
                Effect::MoveAnyNumber {
                    who: PlayerRef::You,
                    zone: ZoneName::Graveyard,
                    filter: f,
                    to: Destination::Hand,
                },
            ]));
        }
    }
    // "mill three cards. you may put a land card from among them into your
    // hand" (Six; CR 701.13a).
    if let Some(rest) = text.strip_prefix("mill ")
        && let Some((n, rest)) = rest.split_once(" cards. you may put ")
        && let Some(n) = Cur::new(n).number()
        && let Some(noun) = rest.strip_suffix(" from among them into your hand")
    {
        let mut c = Cur::new(noun);
        let one = c.lit("a ") || c.lit("an ");
        if one
            && let Some((mut f, false)) = filter(&mut c)
            && c.done()
            && f.remembered.is_none()
            && f.zone.is_none()
        {
            f.remembered = Some("milled".into());
            return Some(Effect::Seq(vec![
                Effect::Mill {
                    who: PlayerRef::You,
                    count: Quantity::Fixed(n),
                    remember: Some("milled".into()),
                },
                Effect::May(Box::new(Effect::Move {
                    what: ObjectSet::ChosenFrom {
                        who: PlayerRef::You,
                        zone: ZoneName::Graveyard,
                        filter: f,
                        count: Quantity::Fixed(1),
                    },
                    to: Destination::Hand,
                    under_owners: false,
                })),
            ]));
        }
    }
    // "mill three cards. then you may pay {1} and 3 life. if you do, put a
    // card from among those cards into your hand" (Ripples of Undeath).
    if let Some(rest) = text.strip_prefix("mill ")
        && let Some((n, rest)) = rest.split_once(" cards. then you may pay ")
        && let Some(n) = Cur::new(n).number()
        && let Some(cost) =
            rest.strip_suffix(". if you do, put a card from among those cards into your hand")
    {
        let parts: Option<Vec<CostPart>> = cost
            .split(" and ")
            .map(|p| {
                if p.starts_with('{') {
                    cost_list(p).filter(|c| c.iter().all(|x| matches!(x, CostPart::Mana(_))))
                } else {
                    cost_list(&format!("pay {p}"))
                        .filter(|c| matches!(c.as_slice(), [CostPart::PayLife(_)]))
                }
            })
            .collect::<Option<Vec<_>>>()
            .map(|v| v.into_iter().flatten().collect());
        if let Some(cost) = parts {
            return Some(Effect::Seq(vec![
                Effect::Mill {
                    who: PlayerRef::You,
                    count: Quantity::Fixed(n),
                    remember: Some("milled".into()),
                },
                Effect::IfDoes {
                    who: PlayerRef::You,
                    action: Box::new(Effect::Pay {
                        who: PlayerRef::You,
                        cost,
                    }),
                    then: Box::new(Effect::Move {
                        what: ObjectSet::ChosenFrom {
                            who: PlayerRef::You,
                            zone: ZoneName::Graveyard,
                            filter: ObjectFilter {
                                remembered: Some("milled".into()),
                                ..ObjectFilter::default()
                            },
                            count: Quantity::Fixed(1),
                        },
                        to: Destination::Hand,
                        under_owners: false,
                    }),
                    otherwise: None,
                },
            ]));
        }
    }
    // Finale of Promise (CR 608.2g, 107.3a).
    if text
        == "you may cast up to one target instant card and/or up to one target sorcery card from your graveyard each with mana value x or less without paying their mana costs. if a spell cast this way would be put into your graveyard, exile it instead. if x is 10 or more, copy each of those spells twice. you may choose new targets for the copies"
    {
        let first = u8::try_from(ctx.targets.len()).ok()?;
        for kind in ["instant", "sorcery"] {
            ctx.targets.push(TargetSpec {
                what: TargetKind::Object(ObjectFilter {
                    types: vec![kind.into()],
                    zone: Some(ZoneName::Graveyard),
                    owner: PlayerRel::You,
                    max_mana_value_x: true,
                    ..ObjectFilter::default()
                }),
                up_to: Some(1),
                when: None,
                different_from: None,
                same_zone: false,
                distinct_mana_values: false,
                count_x: false,
                at_least: None,
            });
        }
        let cast = |t: u8| {
            Effect::May(Box::new(Effect::CastAndExile {
                what: ObjectSet::One(ObjectRef::Target(t)),
                remember: "finale".into(),
            }))
        };
        return Some(Effect::Seq(vec![
            cast(first),
            cast(first + 1),
            Effect::If {
                condition: Condition::AtLeast(Quantity::Expr(QuantityExpr::X), Quantity::Fixed(10)),
                then: Box::new(Effect::CopySpell {
                    what: ObjectSet::One(ObjectRef::Remembered("finale".into())),
                    new_targets: true,
                    count: Some(Quantity::Fixed(2)),
                    controller: None,
                }),
                otherwise: None,
            },
        ]));
    }
    // Saw in Half (CR 707.9b; "dies this way": it went to a graveyard).
    if text
        == "destroy target creature. if that creature dies this way, its controller creates two tokens that are copies of that creature, except their power is half that creature's power and their toughness is half that creature's toughness. round up each time"
    {
        let t = ctx.targets.len();
        ctx.targets.push(TargetSpec {
            what: TargetKind::Object(ObjectFilter {
                types: vec!["creature".into()],
                ..ObjectFilter::default()
            }),
            up_to: None,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        });
        let t = u8::try_from(t).ok()?;
        let copy = || Effect::CreateTokenCopy {
            count: None,
            of: ObjectSet::One(ObjectRef::Target(t)),
            except: crate::ir::CopyExcept {
                half_pt: true,
                ..crate::ir::CopyExcept::default()
            },
            remember: None,
            controller: Some(PlayerRef::ControllerOf(ObjectRef::Target(t))),
        };
        return Some(Effect::Seq(vec![
            Effect::Destroy(ObjectSet::One(ObjectRef::Target(t))),
            Effect::If {
                condition: Condition::TargetMatches {
                    target: t,
                    filter: ObjectFilter {
                        zone: Some(ZoneName::Graveyard),
                        ..ObjectFilter::default()
                    },
                },
                then: Box::new(Effect::Seq(vec![copy(), copy()])),
                otherwise: None,
            },
        ]));
    }
    // Tibalt's Trickery (CR 701.6a, 706.1).
    if text
        == "counter target spell. choose 1, 2, or 3 at random. its controller mills that many cards, then exiles cards from the top of their library until they exile a nonland card with a different name than that spell. they may cast that card without paying its mana cost. then they put the exiled cards on the bottom of their library in a random order"
    {
        let t = ctx.targets.len();
        ctx.targets.push(TargetSpec {
            what: TargetKind::Spell(ObjectFilter::default()),
            up_to: None,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        });
        let t = u8::try_from(t).ok()?;
        let hit = || ObjectSet::One(ObjectRef::Remembered("trickery_hit".into()));
        return Some(Effect::Seq(vec![
            Effect::Counter(ObjectSet::One(ObjectRef::Target(t))),
            Effect::RandomNumber {
                min: 1,
                max: 3,
                store: "trickery".into(),
            },
            Effect::AsPlayer {
                who: PlayerRef::ControllerOf(ObjectRef::Target(t)),
                effect: Box::new(Effect::Seq(vec![
                    Effect::Mill {
                        who: PlayerRef::You,
                        count: Quantity::Expr(QuantityExpr::Var("trickery".into())),
                        remember: None,
                    },
                    Effect::ExileUntil {
                        until: ObjectFilter {
                            not_types: vec!["land".into()],
                            ..ObjectFilter::default()
                        },
                        named_differently_from: Some(ObjectRef::Target(t)),
                        hit: "trickery_hit".into(),
                        all: "trickery_all".into(),
                    },
                    Effect::If {
                        condition: Condition::RememberedMatches {
                            name: "trickery_hit".into(),
                            filter: ObjectFilter::default(),
                        },
                        then: Box::new(Effect::May(Box::new(Effect::Cast {
                            what: hit(),
                            without_paying: true,
                        }))),
                        otherwise: None,
                    },
                    Effect::BottomRandom(ObjectSet::One(ObjectRef::Remembered(
                        "trickery_all".into(),
                    ))),
                ])),
            },
        ]));
    }
    // Shallow Grave, Corpse Dance (CR 603.7a: the delayed exile).
    if text
        == "return the top creature card of your graveyard to the battlefield. that creature gains haste until end of turn. exile it at the beginning of the next end step"
    {
        let it = || ObjectSet::One(ObjectRef::Remembered("returned".into()));
        return Some(Effect::Seq(vec![
            Effect::ReturnTopOfGraveyard {
                filter: ObjectFilter {
                    types: vec!["creature".into()],
                    ..ObjectFilter::default()
                },
                remember: "returned".into(),
            },
            Effect::GainKeyword {
                what: it(),
                keyword: Keyword::Haste,
            },
            Effect::Delayed {
                at: Trigger::BeginningOf {
                    step: StepName::End,
                    whose: PlayerRel::Any,
                },
                effect: Box::new(Effect::Exile {
                    what: it(),
                    face_down: false,
                    remember: None,
                }),
                about: None,
            },
        ]));
    }
    // "that player copies it and may choose new targets for the copy" (Bonus
    // Round): the triggering spell, copied by its caster (CR 707.10c).
    if ctx.trigger
        && ctx.targets.is_empty()
        && text == "that player copies it and may choose new targets for the copy"
    {
        return Some(Effect::CopySpell {
            what: ObjectSet::One(ObjectRef::Triggering),
            new_targets: true,
            count: None,
            controller: Some(PlayerRef::Triggering),
        });
    }
    // "copy target instant or sorcery spell. you may choose new targets for
    // the copy" (CR 707.10c).
    if let Some(head) = text.strip_suffix(". you may choose new targets for the copy")
        && let Some(rest) = head.strip_prefix("copy ")
    {
        let mut c = Cur::new(rest);
        let what = objects(&mut c, ctx)?;
        // A spell or an ability (Return the Favor; CR 707.10).
        if let ObjectSet::One(ObjectRef::Target(i)) = &what
            && matches!(
                ctx.targets.get(usize::from(*i)).map(|s| &s.what),
                Some(
                    TargetKind::SpellOrAbility(_)
                        | TargetKind::Ability
                        | TargetKind::AbilityControlledBy(_)
                )
            )
            && c.done()
        {
            return Some(Effect::CopyTarget {
                what: ObjectRef::Target(*i),
                new_targets: true,
            });
        }
        // "whenever you cast …, copy that spell" (CR 707.10): the
        // triggering spell.
        let spell = matches!(&what, ObjectSet::One(ObjectRef::Target(i))
            if matches!(ctx.targets.get(usize::from(*i)).map(|s| &s.what), Some(TargetKind::Spell(_))))
            || (ctx.trigger
                && rest.starts_with("that spell")
                && what == ObjectSet::One(ObjectRef::Triggering));
        return (c.done() && spell).then_some(Effect::CopySpell {
            what,
            new_targets: true,
            count: None,
            controller: None,
        });
    }
    // "exile the top two cards of your library, then choose one of them.
    // you may play that card this turn" (Party Thrasher; CR 601.2, 305.1).
    let mut top = Cur::new(text);
    if top.lit("exile the top ")
        && let Some(n) = top.number().filter(|n| *n > 1)
        && top.s
            == " cards of your library, then choose one of them. you may play that card this turn"
    {
        return Some(Effect::Seq(vec![
            Effect::Exile {
                what: ObjectSet::TopOfLibrary {
                    owner: PlayerRef::You,
                    count: Quantity::Fixed(n),
                },
                face_down: false,
                remember: Some("impulse".into()),
            },
            Effect::ChooseRemembered {
                from: "impulse".into(),
                count: 1,
                remember: "chosen".into(),
            },
            Effect::MayPlay {
                what: ObjectSet::One(ObjectRef::Remembered("chosen".into())),
                lands: true,
                any_mana: false,
                while_exiled: false,
                until_next_turn: false,
                until_end_step: false,
                free: false,
                only: None,
                owner_draws: false,
                until_another_exiled: false,
                if_control: None,
            },
        ]));
    }
    // "exile target spell. it becomes plotted." (Aven Interrupter;
    // CR 702.170c).
    if let Some(head) = text
        .strip_suffix(". it becomes plotted.")
        .or_else(|| text.strip_suffix(". it becomes plotted"))
        && let Some(rest) = head.strip_prefix("exile ")
    {
        let mark = ctx.targets.len();
        let mut c = Cur::new(rest);
        if let Some(what @ ObjectSet::One(_)) = objects(&mut c, ctx)
            && c.done()
        {
            return Some(Effect::ExilePlotted(what));
        }
        ctx.targets.truncate(mark);
    }
    // "shuffle your library. then exile the top card of your library. until
    // end of turn, you may play that card without paying its mana cost"
    // (Mind's Desire; CR 701.24a).
    if let Some(rest) = text.strip_prefix("shuffle your library. then ")
        && let Some(e @ Effect::Seq(_)) = impulse(rest, ctx)
    {
        return Some(Effect::Seq(vec![Effect::Shuffle(PlayerRef::You), e]));
    }
    // "put any number of cards from your hand on the bottom of your library,
    // then draw that many cards plus one" (Valakut Awakening; CR 401.4).
    if text == crate::parse::VALAKUT_AWAKENING {
        return Some(valakut_awakening());
    }
    // "discard all the cards in your hand, then draw that many cards"
    // (Tolarian Winds): as many as were discarded (CR 701.9a).
    if text == crate::parse::WINDS {
        return Some(winds());
    }
    // Glimpse the Impossible: an impulse draw whose cards still exiled at
    // the next end step go to the graveyard, each making an Eldrazi Spawn
    // (CR 603.7a, 603.4).
    if let Some(head) = text.strip_suffix(GLIMPSE_TAIL)
        && let Some(Effect::Seq(mut v)) = impulse(head, ctx)
        && v.len() == 2
        && let Some(mut token @ Effect::CreateToken { .. }) = effect_text(GLIMPSE_TOKEN, ctx)
    {
        let those = |zone| ObjectFilter {
            remembered: Some("impulse".into()),
            zone: Some(zone),
            ..ObjectFilter::default()
        };
        if let Effect::CreateToken { count, .. } = &mut token {
            *count = Quantity::Expr(QuantityExpr::Count(those(ZoneName::Graveyard)));
        }
        v.push(Effect::Delayed {
            at: Trigger::BeginningOf {
                step: StepName::End,
                whose: PlayerRel::Any,
            },
            effect: Box::new(Effect::Seq(vec![
                Effect::Move {
                    what: ObjectSet::All(those(ZoneName::Exile)),
                    to: Destination::Graveyard,
                    under_owners: false,
                },
                token,
            ])),
            about: None,
        });
        return Some(Effect::Seq(v));
    }
    if let Some(e) = impulse(text, ctx) {
        return Some(e);
    }
    // "put a +1/+1 counter on ~. exile the top card of your library. until
    // your next end step, you may play that card" (Ob Nixilis, Captive
    // Kingpin): a sentence before an impulse draw.
    if let Some((head, rest)) = text.split_once(". ")
        && rest.starts_with("exile the top ")
    {
        let mark = ctx.targets.len();
        if let Some(first) = effect_text(head, ctx)
            && let Some(second) = impulse(rest, ctx)
        {
            return Some(Effect::Seq(vec![first, second]));
        }
        ctx.targets.truncate(mark);
    }
    // "Return target nonland permanent to its owner's hand. If you controlled
    // that permanent, draw a card": control is judged before it moves (it
    // can't change mid-resolution).
    if let Some((head, then)) = text.split_once(". if you controlled that permanent, ") {
        let first = effect_text(head, ctx)?;
        let t = ctx.last()?;
        let then = effect_text(then, ctx)?;
        return Some(Effect::If {
            condition: Condition::TargetMatches {
                target: t,
                filter: ObjectFilter {
                    controller: PlayerRel::You,
                    ..ObjectFilter::default()
                },
            },
            then: Box::new(Effect::Seq(vec![first.clone(), then])),
            otherwise: Some(Box::new(first)),
        });
    }
    if let Some((attack, rest)) = hand_attack(text, ctx) {
        if rest.is_empty() {
            return Some(attack);
        }
        let after = effect_text(rest, ctx)?;
        return Some(Effect::Seq(vec![attack, after]));
    }
    // A manland's "… until end of turn. It's still a land" is one clause.
    if let Some(head) = text.strip_suffix(". it's still a land") {
        // "… until end of turn, where x is …. it's still a land".
        if let Some((head, q)) = head.rsplit_once(", where x is ") {
            let effect = clause_full(&mut Cur::new(&format!("{head}. it's still a land")), ctx)?;
            let mut c = Cur::new(q);
            let x = equal_qty(&mut c, ctx)?;
            return c.done().then(|| Effect::WithX {
                x,
                effect: Box::new(effect),
            });
        }
        return clause_full(&mut Cur::new(text), ctx);
    }
    // "until end of turn, you don't lose unspent red mana as steps and
    // phases end" (The Last Agni Kai; CR 500.5).
    if let Some(color) = text
        .strip_prefix("until end of turn, you don't lose unspent ")
        .and_then(|r| r.strip_suffix(" mana as steps and phases end"))
        && let Some((_, sym)) = COLORS.iter().find(|(w, _)| *w == color)
    {
        return Some(Effect::KeepUnspentMana(format!("{{{sym}}}")));
    }
    // Hellkite Courser: a commander from the command zone, with haste, back
    // to the command zone at the next end step (CR 408, 603.7).
    if text
        == "you may put a commander you own from the command zone onto the battlefield. it gains haste. return it to the command zone at the beginning of the next end step"
    {
        return Some(hellkite_commander());
    }
    // "look at the top two cards of your library and exile them face down.
    // for as long as they remain exiled, you may play them if you control a
    // wizard" (Flameshape; CR 406.3).
    if let Some(rest) = text.strip_prefix("look at the top ")
        && let Some((n, rest)) = rest.split_once(" cards of your library and exile them face down. for as long as they remain exiled, you may play them if you control ")
    {
        let mut c = Cur::new(n);
        let n = c.number().filter(|n| *n > 1 && c.done());
        let mut fc = Cur::new(rest);
        if let Some(n) = n
            && (fc.lit("a ") || fc.lit("an "))
            && let Some((mut f, false)) = filter(&mut fc)
            && fc.done()
            && f.zone.is_none()
        {
            f.controller = PlayerRel::You;
            return Some(Effect::Seq(vec![
                Effect::Exile {
                    what: ObjectSet::TopOfLibrary {
                        owner: PlayerRef::You,
                        count: Quantity::Fixed(n),
                    },
                    face_down: true,
                    remember: Some("impulse".into()),
                },
                Effect::MayPlay {
                    what: ObjectSet::One(ObjectRef::Remembered("impulse".into())),
                    lands: true,
                    any_mana: false,
                    while_exiled: true,
                    until_next_turn: false,
                    until_end_step: false,
                    free: false,
                    only: None,
                    owner_draws: false,
                    until_another_exiled: false,
                    if_control: Some(f),
                },
            ]));
        }
    }
    // "discover 3" (CR 701.57a).
    if let Some(n) = text.trim_end_matches('.').strip_prefix("discover ") {
        let mut c = Cur::new(n);
        let k = c.number()?;
        if !c.done() {
            return None;
        }
        return Some(discover(Quantity::Fixed(k)));
    }
    // "the owner of target artifact or creature with mana value 1 or greater
    // shuffles it into their library. then that player discovers x, where x
    // is its mana value" (Zoyowa's Justice; CR 701.24a, 701.57a).
    if let Some(rest) = text.strip_prefix("the owner of target ")
        && let Some((what, tail)) = rest.split_once(" shuffles it into their library")
    {
        let mut c = Cur::new(what);
        let (f, false) = filter(&mut c)? else {
            return None;
        };
        if !c.done() {
            return None;
        }
        let t = ctx.add(TargetSpec {
            what: TargetKind::Object(f),
            up_to: None,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        });
        let owner = PlayerRef::OwnerOf(ObjectRef::Target(t));
        let mut seq = vec![
            Effect::Move {
                what: ObjectSet::One(ObjectRef::Target(t)),
                to: Destination::TopOfLibrary,
                under_owners: false,
            },
            Effect::Shuffle(owner.clone()),
        ];
        match tail.trim_end_matches('.') {
            "" => {}
            ". then that player discovers x, where x is its mana value" => {
                seq.push(Effect::AsPlayer {
                    who: owner,
                    effect: Box::new(discover(Quantity::Expr(QuantityExpr::ManaValueOf(
                        ObjectRef::Target(t),
                    )))),
                });
            }
            _ => return None,
        }
        return Some(Effect::Seq(seq));
    }
    // "exile up to two target cards from a single graveyard" (Unlicensed
    // Hearse; CR 601.2c): one zone for every target of the slot, and the
    // cards are linked to the permanent's other abilities (CR 607.2a).
    if let Some(head) = text
        .trim_end_matches('.')
        .strip_suffix(" from a single graveyard")
        && head.starts_with("exile up to ")
    {
        let n = ctx.targets.len();
        if let Some(Effect::Exile {
            what,
            face_down: false,
            remember: None,
        }) = effect_text(&format!("{head} from graveyards"), ctx)
            && ctx.targets.len() == n + 1
            && let Some(t) = ctx.targets.last_mut()
            && t.up_to.is_some_and(|k| k > 1)
        {
            t.same_zone = true;
            return Some(Effect::Exile {
                what,
                face_down: false,
                remember: Some("exiled".into()),
            });
        }
        return None;
    }
    // "roll x six-sided dice. for each odd result, create a 1/1 … token. for
    // each even result, put a +1/+1 counter on ~" (Clown Car; CR 706.1).
    if let Some(rest) = text.strip_prefix("roll ")
        && let Some((n, rest)) = rest.split_once(" six-sided dice. for each odd result, ")
        && let Some((odd, even)) = rest.split_once(". for each even result, ")
    {
        let count = if n == "x" {
            Quantity::Expr(QuantityExpr::X)
        } else {
            let mut c = Cur::new(n);
            let k = c.number()?;
            if !c.done() {
                return None;
            }
            Quantity::Fixed(k)
        };
        let per = |e: Effect, var: &str| -> Option<Effect> {
            let q = Quantity::Expr(QuantityExpr::Var(var.into()));
            match e {
                Effect::CreateToken {
                    token,
                    count: Quantity::Fixed(1),
                    controller,
                    attacking,
                    tapped,
                    remember,
                } => Some(Effect::CreateToken {
                    token,
                    count: q,
                    controller,
                    attacking,
                    tapped,
                    remember,
                }),
                Effect::PutCounters {
                    what,
                    counter,
                    amount: Quantity::Fixed(1),
                } => Some(Effect::PutCounters {
                    what,
                    counter,
                    amount: q,
                }),
                _ => None,
            }
        };
        let odd = per(effect_text(odd, ctx)?, "odd")?;
        let even = per(effect_text(even.trim_end_matches('.'), ctx)?, "even")?;
        return Some(Effect::Seq(vec![
            Effect::RollDice {
                count,
                sides: 6,
                odd: "odd".into(),
                even: "even".into(),
            },
            odd,
            even,
        ]));
    }
    // "~ deals 5 damage to any target. if excess damage was dealt to a
    // permanent this way, create that many tapped treasure tokens"
    // (Bottle-Cap Blast; CR 120.10).
    if let Some((head, tail)) =
        text.split_once(". if excess damage was dealt to a permanent this way, create that many ")
        && let Some(damage @ Effect::DealDamage { .. }) = effect_text(head, ctx)
        && let Some(Effect::CreateToken {
            token,
            controller,
            attacking,
            tapped,
            remember,
            ..
        }) = effect_text(&format!("create two {tail}"), ctx)
    {
        return Some(Effect::Seq(vec![
            damage,
            Effect::CreateToken {
                token,
                count: Quantity::Expr(QuantityExpr::Var("excess".into())),
                controller,
                attacking,
                tapped,
                remember,
            },
        ]));
    }
    // "[a] fights [b]. if the creature the opponent controls is dealt excess
    // damage this way, add that much {r}" (The Last Agni Kai; CR 120.4a).
    if let Some(head) = text.strip_suffix(
        ". if the creature the opponent controls is dealt excess damage this way, add that much {r}",
    ) && let Some(fight @ Effect::Fight { .. }) = effect_text(head, ctx)
    {
        return Some(Effect::Seq(vec![
            fight,
            Effect::AddMana {
                mana: ManaSpec::Times {
                    mana: "{R}".into(),
                    times: Quantity::Expr(QuantityExpr::Var("excess".into())),
                },
                spend_only_on: None,
                for_abilities: false,
                also_abilities: false,
                uncounterable: false,
                to: None,
                keep_until_end_of_turn: false,
            },
        ]));
    }
    // Goblin Welder: two targets, the second in the first one's
    // controller's graveyard; nothing happens unless both are still legal,
    // then the sacrifice and the return happen together (CR 608.2b). The
    // sacrifice is done first in one step: nothing can act in between, and
    // the returned artifact enters after the sacrificed one has left, as it
    // would when both happen at once.
    if text
        == "choose target artifact a player controls and target artifact card in that player's graveyard. if both targets are still legal as this ability resolves, that player simultaneously sacrifices the artifact and returns the artifact card to the battlefield"
    {
        let artifact = ObjectFilter {
            types: vec!["artifact".into()],
            ..ObjectFilter::default()
        };
        let spec = |what| TargetSpec {
            what: TargetKind::Object(what),
            up_to: None,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        };
        let lead = ctx.add(spec(artifact.clone()));
        let card = ctx.add(spec(ObjectFilter {
            zone: Some(ZoneName::Graveyard),
            owner_controls_target: Some(lead),
            ..artifact
        }));
        return Some(Effect::If {
            condition: Condition::TargetsLegal(2),
            then: Box::new(Effect::Seq(vec![
                Effect::Sacrifice {
                    who: PlayerRef::ControllerOf(ObjectRef::Target(lead)),
                    what: ObjectSet::One(ObjectRef::Target(lead)),
                },
                Effect::Move {
                    what: ObjectSet::One(ObjectRef::Target(card)),
                    to: Destination::Battlefield,
                    under_owners: true,
                },
            ])),
            otherwise: None,
        });
    }
    // "add {c}. if that mana is spent on a creature spell, it gains haste"
    // (Hall of the Bandit Lord); "add {r}{r}. if any of that mana is spent on
    // a creature spell, it gains haste until end of turn" (Arena of Glory;
    // CR 106.6).
    if let Some((head, until_end_of_turn)) = text
        .strip_suffix(". if that mana is spent on a creature spell, it gains haste")
        .map(|h| (h, false))
        .or_else(|| {
            text.strip_suffix(
                ". if any of that mana is spent on a creature spell, it gains haste until end of turn",
            )
            .map(|h| (h, true))
        })
        && head.starts_with("add ")
        && let Some(add @ Effect::AddMana { .. }) = clause_full(&mut Cur::new(head), ctx)
    {
        return Some(Effect::Seq(vec![
            add,
            Effect::HasteIfSpentOnCreature { until_end_of_turn },
        ]));
    }
    // "add one mana of any color. spend this mana only to cast a creature
    // spell" (CR 106.6).
    if let Some((head, spells)) = text.split_once(". spend this mana only to cast ")
        && head.starts_with("add ")
    {
        let mut c = Cur::new(spells);
        c.lit("a ");
        c.lit("an ");
        let (mut f, _) = filter(&mut c)?;
        if !(c.lit(" spells") || c.lit(" spell")) {
            return None;
        }
        if c.lit(" of the chosen type") {
            f.chosen_subtype = Some("chosen_type".into());
        }
        // "… creature spells or activate abilities of creatures" (Castle
        // Garenbrig): the same objects as spells or as ability sources.
        let mut also_abilities = false;
        if c.lit(" or activate abilities of ") {
            // "abilities of myr": a plural spelled like the singular.
            let (g, _) = filter(&mut c)?;
            if g != f || f.chosen_subtype.is_some() {
                return None;
            }
            also_abilities = true;
        }
        if !c.done() {
            return None;
        }
        // "add x mana of any one color, where x is …" (Metamorphosis).
        let first = if head.contains(", where x is ") {
            where_x(head, ctx)?
        } else {
            clause_full(&mut Cur::new(head), ctx)?
        };
        return match first {
            Effect::AddMana {
                mana,
                spend_only_on: None,
                for_abilities: false,
                also_abilities: false,
                uncounterable,
                to,
                keep_until_end_of_turn,
            } => Some(Effect::AddMana {
                mana,
                spend_only_on: Some(f),
                for_abilities: false,
                also_abilities,
                uncounterable,
                to,
                keep_until_end_of_turn,
            }),
            _ => None,
        };
    }
    // "… to the battlefield with a -1/-1 counter on it" (Persist; CR 122.6).
    for (suffix, counter) in [
        (" with a -1/-1 counter on it", CounterKind::MinusOne),
        (" with a +1/+1 counter on it", CounterKind::PlusOne),
    ] {
        if let Some(head) = text.strip_suffix(suffix)
            && head.ends_with(" to the battlefield")
            && head.starts_with("return ")
        {
            let mark = ctx.targets.len();
            match clause_full(&mut Cur::new(head), ctx) {
                Some(Effect::Move {
                    what,
                    to: Destination::Battlefield,
                    ..
                }) => return Some(Effect::ReturnWithCounter { what, counter }),
                _ => ctx.targets.truncate(mark),
            }
        }
    }
    // Pacts (CR 603.7a): a delayed trigger made as the spell resolves.
    if let Some(rest) = text.strip_prefix("at the beginning of your next upkeep, pay ")
        && let Some(cost) = rest.strip_suffix(". if you don't, you lose the game")
    {
        let mut c = Cur::new(cost);
        let m = c.mana()?;
        if !c.done() {
            return None;
        }
        return Some(Effect::Delayed {
            at: Trigger::BeginningOf {
                step: StepName::Upkeep,
                whose: PlayerRel::You,
            },
            effect: Box::new(Effect::Unless {
                payer: PlayerRef::You,
                cost: vec![CostPart::Mana(m)],
                effect: Box::new(Effect::LoseGame(PlayerRef::You)),
            }),
            about: None,
        });
    }
    if let Some(e) = reordered_effect(text, ctx) {
        return Some(e);
    }
    // "you may discard a card. if you do, draw a card" (CR 608.2c).
    if let Some(rest) = text.strip_prefix("you may ")
        && let Some((action, then)) = rest.split_once(". if you do, ")
    {
        // "you may pay {G}. if you do, draw a card" (Lifecrafter's Bestiary;
        // CR 118.1).
        // "you may pay 2 life. if you do, draw a card" (Erebos, Bleak-Hearted).
        let paid = if action.starts_with("pay {") {
            cost_list(&action[4..]).filter(|c| c.iter().all(|p| matches!(p, CostPart::Mana(_))))
        } else if action.starts_with("pay ") && action.ends_with(" life") {
            cost_list(action).filter(|c| matches!(c.as_slice(), [CostPart::PayLife(_)]))
        } else {
            None
        };
        let mark = ctx.targets.len();
        let action = if let Some(cost) = paid {
            Effect::Pay {
                who: PlayerRef::You,
                cost,
            }
        } else if let Some(rest) = action.strip_prefix("have ")
            && let Some(text) = inflect_first_verb(rest)
            && let Some(a) = clause_full(&mut Cur::new(&text), ctx)
        {
            // "you may have target creature … block ~ this combat if able.
            // if you do, untap that creature" (provoke, CR 702.39a).
            a
        } else if let Some(a) = clause_full(&mut Cur::new(action), ctx) {
            a
        } else {
            // "you may discard a card or sacrifice a land. if you do, draw two
            // cards" (Highway Robbery): either action, chosen as it resolves
            // (CR 608.2c). Offered one after the other: the first, or if
            // declined the second, each followed by the same result.
            ctx.targets.truncate(mark);
            let (a, b) = action.split_once(" or ")?;
            let a = clause_full(&mut Cur::new(a), ctx)?;
            let b = clause_full(&mut Cur::new(b), ctx)?;
            ctx.sacrificed_fx |= matches!(a, Effect::Sacrifice { .. });
            ctx.sacrificed_fx |= matches!(b, Effect::Sacrifice { .. });
            let then = effect_text(then, ctx)?;
            return Some(Effect::IfDoes {
                who: PlayerRef::You,
                action: Box::new(a),
                then: Box::new(then.clone()),
                otherwise: Some(Box::new(Effect::IfDoes {
                    who: PlayerRef::You,
                    action: Box::new(b),
                    then: Box::new(then),
                    otherwise: None,
                })),
            });
        };
        ctx.sacrificed_fx |= matches!(action, Effect::Sacrifice { .. });
        let then = effect_text(then, ctx)?;
        return Some(Effect::IfDoes {
            who: PlayerRef::You,
            action: Box::new(action),
            then: Box::new(then),
            otherwise: None,
        });
    }
    // "discard a card. if you do, draw a card" (Shadow of the Goblin): the
    // draw needs a card discarded (CR 608.2c).
    if let Some((action, then)) = text.split_once(". if you do, ")
        && action.starts_with("discard ")
    {
        let mark = ctx.targets.len();
        if let Some(
            discard @ Effect::Discard {
                who: PlayerRef::You,
                ..
            },
        ) = clause_full(&mut Cur::new(action), ctx)
            && let Some(then) = effect_text(then, ctx)
        {
            return Some(Effect::Seq(vec![
                discard,
                Effect::If {
                    condition: Condition::RememberedMatches {
                        name: "discarded".into(),
                        filter: ObjectFilter::default(),
                    },
                    then: Box::new(then),
                    otherwise: None,
                },
            ]));
        }
        ctx.targets.truncate(mark);
    }
    // "reveal the top card of your library and put that card into your
    // hand[. you lose life equal to its mana value]" (Dark Confidant; CR
    // 701.20a). The life loss reads the card before it moves: nothing
    // happens in between, so its mana value is the same.
    if let Some(rest) =
        text.strip_prefix("reveal the top card of your library and put that card into your hand")
        && (rest.is_empty() || rest == ". you lose life equal to its mana value")
    {
        let top = || ObjectSet::TopOfLibrary {
            owner: PlayerRef::You,
            count: Quantity::Fixed(1),
        };
        let mut seq = vec![Effect::Reveal(top())];
        if !rest.is_empty() {
            seq.push(Effect::LoseLife {
                who: PlayerRef::You,
                amount: Quantity::Expr(QuantityExpr::TopOfLibraryManaValue(PlayerRef::You)),
            });
        }
        seq.push(Effect::Move {
            what: top(),
            to: Destination::Hand,
            under_owners: false,
        });
        return Some(Effect::Seq(seq));
    }
    // "Take an extra turn after this one" (CR 500.7), with Final Fortune's
    // "At the beginning of that turn's end step, you lose the game".
    if text == "target player takes an extra turn after this one" {
        let t = ctx.add(TargetSpec {
            what: TargetKind::Player(PlayerRel::Any),
            up_to: None,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        });
        return Some(Effect::ExtraTurn {
            who: PlayerRef::Target(t),
            at_end: None,
            skip_untap: false,
            unpreventable: false,
        });
    }
    match text {
        "take an extra turn after this one" => {
            return Some(Effect::ExtraTurn {
                who: PlayerRef::You,
                at_end: None,
                skip_untap: false,
                unpreventable: false,
            });
        }
        "take an extra turn after this one. skip the untap step of that turn" => {
            return Some(Effect::ExtraTurn {
                who: PlayerRef::You,
                at_end: None,
                skip_untap: true,
                unpreventable: false,
            });
        }
        "take an extra turn after this one. during that turn, damage can't be prevented" => {
            return Some(Effect::ExtraTurn {
                who: PlayerRef::You,
                at_end: None,
                skip_untap: false,
                unpreventable: true,
            });
        }
        "take an extra turn after this one. during that turn, damage can't be prevented. at the beginning of that turn's end step, you lose the game" =>
        {
            return Some(Effect::ExtraTurn {
                who: PlayerRef::You,
                at_end: Some(Box::new(Effect::LoseGame(PlayerRef::You))),
                skip_untap: false,
                unpreventable: true,
            });
        }
        "take an extra turn after this one. at the beginning of that turn's end step, you lose the game" =>
        {
            return Some(Effect::ExtraTurn {
                who: PlayerRef::You,
                at_end: Some(Box::new(Effect::LoseGame(PlayerRef::You))),
                skip_untap: false,
                unpreventable: false,
            });
        }
        _ => {}
    }
    let mut effects: Vec<Effect> = Vec::new();
    // "It gains haste and \"When this token dies, draw a card.\" Sacrifice
    // it …" (Jaxis): the quote's closing period ends the sentence.
    let sentences = text.split(". ").flat_map(|s| {
        match s
            .starts_with("it gains haste and \"")
            .then(|| s.split_once(".\" "))
            .flatten()
        {
            Some((a, b)) => vec![&s[..=a.len() + 1], b],
            None => vec![s],
        }
    });
    for sentence in sentences {
        // "until end of turn, creatures you control gain trample and get
        // +x/+x, where x is …" (Overwhelming Stampede) is the same as with
        // "until end of turn" after the effect (CR 611.2a).
        let hoisted = hoist_until_eot(sentence);
        let sentence = hoisted.as_deref().unwrap_or(sentence);
        // "gains trample and gets +x/+x" is "gets +x/+x and gains trample".
        let swapped = swap_gain_get(sentence);
        let sentence = swapped.as_deref().unwrap_or(sentence);
        // "search your library for a creature card, reveal it, then shuffle
        // and put that card on top" (Worldly Tutor; CR 701.24a): one search.
        if let Some(e) = tutor_to_top(sentence, ctx) {
            effects.push(e?);
            continue;
        }
        if let Some(e) = may_search_then_shuffle(sentence, ctx) {
            effects.push(e?);
            continue;
        }
        // "Choose a creature type. Destroy all creatures that aren't of the
        // chosen type" (Kindred Dominance; CR 608.2d).
        if sentence == "choose a creature type" {
            effects.push(Effect::Choose {
                what: ChoiceSpec::CreatureType,
                store: "chosen_type".into(),
            });
            continue;
        }
        // "~ becomes the creature type of your choice until end of turn"
        // (Mistform Wall; CR 205.1b, 608.2d).
        if let Some(who) =
            sentence.strip_suffix(" becomes the creature type of your choice until end of turn")
            && let Some(what) = match who {
                "~" => Some(ObjectSet::One(ObjectRef::This)),
                "enchanted creature" => Some(ObjectSet::One(ObjectRef::AttachedTo)),
                _ => None,
            }
        {
            effects.push(Effect::Choose {
                what: ChoiceSpec::CreatureType,
                store: "become_type".into(),
            });
            effects.push(Effect::BecomeChosenCreatureType {
                what,
                store: "become_type".into(),
            });
            continue;
        }
        // "Choose a creature type. Each creature you control becomes that
        // type until end of turn" (Mistform Wakecaster).
        if sentence == "each creature you control becomes that type until end of turn"
            && matches!(
                effects.last(),
                Some(Effect::Choose {
                    what: ChoiceSpec::CreatureType,
                    ..
                })
            )
        {
            effects.push(Effect::BecomeChosenCreatureType {
                what: ObjectSet::All(ObjectFilter {
                    types: vec!["creature".into()],
                    controller: PlayerRel::You,
                    ..ObjectFilter::default()
                }),
                store: "chosen_type".into(),
            });
            continue;
        }
        // "If that creature would die this turn, exile it instead" (CR 614.1a).
        if (sentence == "if that creature would die this turn, exile it instead"
            || sentence == "if that creature or planeswalker would die this turn, exile it instead"
            || sentence == "if it would die this turn, exile it instead"
            // "… dealt damage this way" (Yamabushi's Flame): the target, if
            // it's a creature (a player target is no object).
            || sentence
                == "if a creature dealt damage this way would die this turn, exile it instead"
            || sentence
                == "if a permanent dealt damage this way would die this turn, exile it instead")
            && let Some(t) = ctx.last()
        {
            effects.push(Effect::ExileIfDiesThisTurn(ObjectSet::One(
                ObjectRef::Target(t),
            )));
            continue;
        }
        // "~ deals 3 damage to each creature. If a creature dealt damage this
        // way would die this turn, exile it instead" (Anger of the Gods; CR
        // 614.1a): the creatures that were dealt damage (CR 120.10).
        if sentence == "if a creature dealt damage this way would die this turn, exile it instead"
            && ctx.last().is_none()
            && matches!(effects.last(), Some(Effect::DealDamage { .. }))
        {
            effects.push(Effect::ExileIfDiesThisTurn(ObjectSet::One(
                ObjectRef::Remembered("damaged".into()),
            )));
            continue;
        }
        // "that creature gets -13/-13 until end of turn instead if a creature
        // died this turn" (Tragic Slip): the condition after "instead".
        let trailing;
        let sentence = match sentence.split_once(" instead if ") {
            Some((body, cond)) if !cond.contains(", ") && !body.starts_with("if ") => {
                trailing = format!("if {cond}, {body} instead");
                trailing.as_str()
            }
            _ => sentence,
        };
        // "If this spell was kicked, [effect] (instead)" (CR 702.33d), "if
        // you're the monarch, … instead" and the like (CR 608.2c).
        if let Some((cond, rest)) = sentence
            .strip_prefix("if ")
            .and_then(|r| r.split_once(", "))
            && let Some(cond) = instead_condition(cond, ctx)
            && (rest.ends_with(" instead")
                || rest.starts_with("instead ")
                || matches!(
                    cond,
                    Condition::Kicked
                        | Condition::Bargained
                        | Condition::GiftPromised
                        | Condition::CastFromGraveyard
                        | Condition::RememberedMatches { .. }
                        // "if you have a full party" (Coveted Prize).
                        | Condition::AtLeast(Quantity::Expr(QuantityExpr::PartySize(_)), _)
                )
                || (ctx.spell
                    // Metalcraft in a spell (Dispatch): checked as it resolves.
                    && matches!(cond, Condition::AtLeast(Quantity::Expr(QuantityExpr::Count(_)), _))
                    && rest.ends_with(" that creature")))
        {
            conditional_sentence(cond, rest, ctx, &mut effects)?;
            continue;
        }
        // "Create a token that's a copy of ... Exile it at the beginning of
        // the next end step": after a token creation, "it" is that token.
        let rewritten;
        let sentence = match token_it_sentence(sentence, &effects) {
            Some(s) => {
                rewritten = s;
                rewritten.as_str()
            }
            None => sentence,
        };
        // "that token gains haste and \"when this token dies, draw a card.\""
        // (Jaxis): no duration, so both last (CR 611.2a).
        if let Some(inner) = sentence
            .strip_prefix("that token gains haste and \"")
            .and_then(|r| r.strip_suffix('"'))
        {
            let token = ObjectSet::One(ObjectRef::Remembered("token".into()));
            effects.push(Effect::Seq(vec![
                Effect::GainKeywordForever {
                    what: token.clone(),
                    keyword: Keyword::Haste,
                },
                Effect::GainAbility {
                    what: token,
                    ability: Box::new(quoted_token_ability(inner)?),
                    permanent: true,
                },
            ]));
            continue;
        }
        // "For as long as that card remains exiled, you may play it"
        // (Hoarding Broodlord): the card a search just exiled.
        if sentence == "for as long as that card remains exiled, you may play it"
            && effects.iter().any(|e| {
                serde_json::to_string(e).is_ok_and(|j| j.contains(r#""remember":"searched""#))
            })
        {
            effects.push(Effect::MayPlay {
                what: ObjectSet::One(ObjectRef::Remembered("searched".into())),
                lands: true,
                any_mana: false,
                while_exiled: true,
                until_next_turn: false,
                until_end_step: false,
                free: false,
                only: None,
                owner_draws: false,
                until_another_exiled: false,
                if_control: None,
            });
            continue;
        }
        // "Destroy all creatures. They can't be regenerated" (CR 701.19c).
        if sentence == "they can't be regenerated"
            || sentence == "it can't be regenerated"
            || sentence == "a creature destroyed this way can't be regenerated"
        {
            match effects.pop() {
                Some(Effect::Destroy(w)) => effects.push(Effect::DestroyNoRegen(w)),
                _ => return None,
            }
            continue;
        }
        // "[effect] for as long as ~ remains tapped" (CR 611.2b): the effect
        // as if "until end of turn", lasting while the source stays tapped.
        if let Some(e) = while_tapped(sentence, ctx) {
            effects.push(e);
            continue;
        }
        if sentence.contains(", where x is ") {
            effects.push(where_x(sentence, ctx)?);
            continue;
        }
        // "At the beginning of the next end step, return that card to the
        // battlefield under its owner's control. If it entered under your
        // control, put a +1/+1 counter on ~" (Phelia): part of that delayed
        // trigger, asked about the returned target (CR 603.7, 400.7j).
        if let Some(rest) = sentence.strip_prefix("if it entered under your control, ")
            && let Some(Effect::Delayed { effect, .. }) = effects.last()
            && let Effect::Move {
                what: ObjectSet::One(ObjectRef::Target(t)),
                to: Destination::Battlefield,
                ..
            } = effect.as_ref()
        {
            let t = *t;
            let then = clause_with_and(rest, ctx)?;
            if let Some(Effect::Delayed { effect, .. }) = effects.last_mut() {
                let back = std::mem::replace(effect.as_mut(), Effect::Seq(Vec::new()));
                **effect = Effect::Seq(vec![
                    back,
                    Effect::If {
                        condition: Condition::TargetMatches {
                            target: t,
                            filter: ObjectFilter {
                                controller: PlayerRel::You,
                                ..ObjectFilter::default()
                            },
                        },
                        then: Box::new(then),
                        otherwise: None,
                    },
                ]);
            }
            continue;
        }
        if let Some(e) = sentence_effect(sentence, ctx) {
            effects.push(e);
            continue;
        }
        for clause in sentence.split(", then ") {
            let clause = clause.trim_start_matches("then ");
            // "search …, put it into your hand, shuffle, then discard a card
            // at random" (Reckless Handling; CR 701.24a).
            if let Some(head) = clause
                .strip_suffix(", shuffle")
                .filter(|h| h.starts_with("search your library for "))
            {
                effects.push(clause_with_and(head, ctx)?);
                effects.push(Effect::Shuffle(PlayerRef::You));
                continue;
            }
            // "target player draws three cards, then discards three cards"
            // (Cephalid Coliseum): the drawing player discards (CR 701.9a).
            if let Some(rest) = clause.strip_prefix("discards ")
                && let Some(Effect::Draw { who, .. }) = effects.last()
                && *who != PlayerRef::You
            {
                let who = who.clone();
                let mut c = Cur::new(rest);
                let n = draw_amount(&mut c).filter(|_| c.s.is_empty())?;
                effects.push(Effect::Discard {
                    who,
                    what: DiscardSpec::Chosen {
                        count: Quantity::Fixed(n),
                        filter: ObjectFilter::default(),
                    },
                });
                continue;
            }
            // "target player scries x, then draws a card" (Kozilek's
            // Command): the scrying player draws (CR 701.22a).
            if let Some(rest) = clause.strip_prefix("draws ")
                && let Some(Effect::Scry { who, .. }) = effects.last()
                && *who != PlayerRef::You
            {
                let who = who.clone();
                let mut c = Cur::new(rest);
                let n = draw_amount(&mut c).filter(|_| c.s.is_empty())?;
                effects.push(Effect::Draw {
                    who,
                    amount: Quantity::Fixed(n),
                });
                continue;
            }
            effects.push(clause_with_and(clause, ctx)?);
        }
    }
    // A later "that token" names the tokens the last creation made.
    let refers = |e: &Effect| {
        serde_json::to_string(e).is_ok_and(|j| j.contains(r#"{"remembered":"token"}"#))
    };
    if let Some(i) = effects.iter().position(refers) {
        match effects[..i]
            .iter_mut()
            .rev()
            .find(|e| creates_token(e))
            .map(|e| match e {
                Effect::WithX { effect, .. } => &mut **effect,
                e => e,
            }) {
            Some(
                Effect::CreateToken { remember, .. } | Effect::CreateTokenCopy { remember, .. },
            ) => *remember = Some("token".into()),
            _ => return None,
        }
    }
    Some(if effects.len() == 1 {
        effects.remove(0)
    } else {
        Effect::Seq(effects)
    })
}

/// "[effect]. When you do, [if condition,] [effect]": a reflexive triggered
/// ability (CR 603.12) with its own targets, chosen as it's put on the
/// stack. After "you may [effect]", it triggers only if the player did.
#[inline(never)]
fn reflexive(text: &str, ctx: &mut Ctx) -> Option<Effect> {
    let (head, tail) = text.split_once(". when you do, ")?;
    let first = effect_text(head, ctx)?;
    // A named character's pronoun is the source (Ajani: "he deals").
    let tail = tail
        .strip_prefix("he ")
        .or_else(|| tail.strip_prefix("she "))
        .map_or_else(|| tail.to_owned(), |r| format!("~ {r}"));
    let mut rctx = Ctx {
        spell: false,
        ..Ctx::default()
    };
    let (condition, body) = match tail
        .strip_prefix("if ")
        .and_then(|r| r.split_once(", "))
        .and_then(|(cond, after)| Some((activation_condition(cond)?, after)))
    {
        Some((c, after)) => (Some(c), after.to_owned()),
        None => (None, tail),
    };
    let body = body
        .strip_prefix("he ")
        .or_else(|| body.strip_prefix("she "))
        .map_or_else(|| body.clone(), |r| format!("~ {r}"));
    let mut effect = effect_text(&body, &mut rctx)?;
    // "the sacrificed creature" in the reflexive ability is the object its
    // event moved (CR 603.12): the engine hands it over as `became`.
    let json = serde_json::to_string(&effect).unwrap_or_default();
    let mut fixed = json.replace(
        r#"{"remembered":"sacrificed"}"#,
        r#"{"remembered":"became"}"#,
    );
    // "Return target creature card … to the battlefield. When you do, it
    // fights …" (Back for More): "it" is the returned permanent, a new
    // object (CR 400.7) the engine hands over as `became`, not the spell.
    if body.starts_with("it ")
        && matches!(
            &first,
            Effect::Move {
                what: ObjectSet::One(ObjectRef::Target(0)),
                to: Destination::Battlefield,
                ..
            }
        )
    {
        fixed = fixed.replace(r#":"this""#, r#":{"remembered":"became"}"#);
    }
    if fixed != json {
        effect = serde_json::from_str(&fixed).unwrap_or(effect);
    }
    let trigger = Effect::Reflexive(Box::new(Ability::Triggered(TriggeredAbility {
        trigger: Trigger::AnyOf(Vec::new()),
        condition,
        targets: rctx.targets,
        effect,
        resolves_anyway: false,
        once_each_turn: false,
        one_or_more: false,
    })));
    Some(match first {
        Effect::May(x) => Effect::May(Box::new(Effect::Seq(vec![*x, trigger]))),
        other => Effect::Seq(vec![other, trigger]),
    })
}

/// Dargo's line: "as an additional cost to cast ~, you may sacrifice any
/// number of [permanents]. ~ costs {N} less to cast for each permanent
/// sacrificed this way[ and {M} less to cast for each other [permanent]
/// you've sacrificed this turn]". The sacrifice count is X (CR 107.3a).
#[inline(never)]
fn sacrifice_any_number(line: &str, lint: bool) -> Option<(CostPart, Quantity)> {
    let rest = line
        .trim_end_matches('.')
        .strip_prefix("as an additional cost to cast ~, you may sacrifice any number of ")?;
    let (what, reduce) = rest.split_once(". ~ costs {")?;
    let what = what.replace(" and/or ", " or ");
    let mut c = Cur::new(&what);
    let (mut f, true) = filter(&mut c)? else {
        return None;
    };
    if !c.done() || f.controller != PlayerRel::Any {
        return None;
    }
    f.controller = PlayerRel::You;
    let (n, tail) = reduce.split_once("} less to cast for each ")?;
    let n: i64 = n.parse().ok().filter(|n| *n >= 1)?;
    let tail = tail
        .strip_prefix("permanent sacrificed this way")
        .or_else(|| tail.strip_prefix("creature sacrificed this way"))
        .or_else(|| tail.strip_prefix("artifact sacrificed this way"))?;
    let per = Quantity::Expr(QuantityExpr::Times(
        Box::new(Quantity::Expr(QuantityExpr::X)),
        n,
    ));
    let (reduction, other) = if tail.is_empty() {
        (per, None)
    } else {
        let t = tail.strip_prefix(" and {")?;
        let (m, t) = t.split_once("} less to cast for each other ")?;
        let m: i64 = m.parse().ok().filter(|m| *m >= 1)?;
        let kinds = t.strip_suffix(" you've sacrificed this turn")?;
        let types: Vec<String> = kinds.split(" or ").map(str::to_owned).collect();
        if !types.iter().all(|t| {
            [
                "artifact",
                "creature",
                "enchantment",
                "land",
                "planeswalker",
                "battle",
            ]
            .contains(&t.as_str())
        }) {
            return None;
        }
        (
            Quantity::Expr(QuantityExpr::Sum(vec![
                per,
                Quantity::Expr(QuantityExpr::Times(
                    Box::new(Quantity::Expr(QuantityExpr::SacrificedThisTurn(
                        types.clone(),
                    ))),
                    m,
                )),
            ])),
            Some((m, types)),
        )
    };
    let cost = CostPart::Sacrifice(ObjectSet::ChosenFrom {
        who: PlayerRef::You,
        zone: ZoneName::Battlefield,
        filter: f.clone(),
        count: Quantity::Expr(QuantityExpr::X),
    });
    if lint {
        let mut g = f;
        g.controller = PlayerRel::Any;
        let noun = rest
            .split_once("} less to cast for each ")
            .and_then(|(_, t)| t.split_once(" sacrificed this way"))
            .map_or("permanent", |(w, _)| w);
        let rendered = format!(
            "as an additional cost to cast ~, you may sacrifice any number of {}. ~ costs {{{n}}} less to cast for each {noun} sacrificed this way{}",
            crate::render::filter_phrase(&g, true),
            other.map_or(String::new(), |(m, types)| format!(
                " and {{{m}}} less to cast for each other {} you've sacrificed this turn",
                types.join(" or ")
            ))
        );
        if !crate::render::matches(&rendered, line) {
            return None;
        }
    }
    Some((cost, reduction))
}

/// "Each opponent chooses an artifact, a creature, an enchantment, and a
/// planeswalker from among the nonland permanents they control, then
/// sacrifices the rest" (Ajani, Cataclysmic Gearhulk); "each player chooses
/// from among the permanents they control an artifact, a creature, an
/// enchantment, and a land, then sacrifices the rest" (Cataclysm). CR 701.21a.
#[inline(never)]
fn keep_one_of_each(s: &str) -> Option<Effect> {
    let (players, rest) = if let Some(r) = s.strip_prefix("each opponent chooses ") {
        (PlayerRel::Opponent, r)
    } else {
        (PlayerRel::Any, s.strip_prefix("each player chooses ")?)
    };
    let rest = rest.strip_suffix(", then sacrifices the rest")?;
    let (list, nonland) =
        if let Some(l) = rest.strip_suffix(" from among the nonland permanents they control") {
            (l, true)
        } else {
            (
                rest.strip_prefix("from among the permanents they control ")?,
                false,
            )
        };
    let items: Vec<&str> = list
        .split(", ")
        .map(|x| x.strip_prefix("and ").unwrap_or(x))
        .collect();
    if items.len() < 2 {
        return None;
    }
    let mut types = Vec::new();
    for item in items {
        let t = item
            .strip_prefix("an ")
            .or_else(|| item.strip_prefix("a "))?;
        if ![
            "artifact",
            "creature",
            "enchantment",
            "planeswalker",
            "land",
            "battle",
        ]
        .contains(&t)
        {
            return None;
        }
        types.push(t.to_owned());
    }
    let among = ObjectFilter {
        not_types: if nonland {
            vec!["land".into()]
        } else {
            Vec::new()
        },
        ..ObjectFilter::default()
    };
    Some(Effect::Seq(vec![
        Effect::ForEachPlayer {
            players,
            effect: Box::new(Effect::KeepOneOfEach {
                who: PlayerRef::Each,
                types,
                among: among.clone(),
                remember: "kept".into(),
            }),
        },
        Effect::ForEachPlayer {
            players,
            effect: Box::new(Effect::Sacrifice {
                who: PlayerRef::Each,
                what: ObjectSet::All(ObjectFilter {
                    not_remembered: Some("kept".into()),
                    ..among
                }),
            }),
        },
    ]))
}

/// "you have a full party": four creatures in your party (CR 700.8c).
fn full_party() -> Condition {
    Condition::AtLeast(
        Quantity::Expr(QuantityExpr::PartySize(PlayerRef::You)),
        Quantity::Fixed(4),
    )
}

/// The condition of "if [condition], [effect] (instead)": how the spell was
/// cast (CR 702.33d, 702.166b, 702.174j), "you're the monarch", "five or
/// more mana was spent to cast that spell", or an intervening-if style one.
fn instead_condition(cond: &str, ctx: &Ctx) -> Option<Condition> {
    Some(match cond {
        "~ was kicked" => Condition::Kicked,
        "~ was bargained" => Condition::Bargained,
        "the gift was promised" => Condition::GiftPromised,
        "~ was cast from a graveyard" => Condition::CastFromGraveyard,
        "you're the monarch" => Condition::YouAreMonarch,
        "you have a full party" => full_party(),
        _ => {
            // "if it has unearth" (Meticulous Excavation): the last target
            // has that keyword ability.
            if let Some(word) = cond.strip_prefix("it has ")
                && let Some(k) = keyword_named(word)
            {
                return Some(Condition::TargetMatches {
                    target: ctx.last()?,
                    filter: ObjectFilter {
                        with_keyword: vec![k],
                        ..ObjectFilter::default()
                    },
                });
            }
            // "if an artifact card was discarded this way" (Reckless
            // Handling): any card the effect's discard put away matches.
            if let Some(what) = cond
                .strip_prefix("a ")
                .or_else(|| cond.strip_prefix("an "))
                .and_then(|r| r.strip_suffix(" card was discarded this way"))
            {
                let mut c = Cur::new(what);
                let (filter, false) = filter(&mut c)? else {
                    return None;
                };
                return c.done().then_some(Condition::RememberedMatches {
                    name: "discarded".into(),
                    filter,
                });
            }
            // "if another Desert was returned this way" (Arid Archway): any
            // permanent this effect returned to hand matches.
            if let Some(what) = cond.strip_suffix(" was returned this way") {
                let mut c = Cur::new(what);
                let (filter, false) = filter(&mut c)? else {
                    return None;
                };
                return c.done().then_some(Condition::RememberedMatches {
                    name: "returned".into(),
                    filter,
                });
            }
            // "if five or more mana was spent to cast that spell" (opus).
            if ctx.trigger
                && let Some(rest) = cond.strip_suffix(" or more mana was spent to cast that spell")
            {
                let n = Cur::new(rest).number()?;
                return Some(Condition::AtLeast(
                    Quantity::Expr(QuantityExpr::ManaSpentToCast(ObjectRef::Triggering)),
                    Quantity::Fixed(n),
                ));
            }
            return activation_condition(cond);
        }
    })
}

/// A keyword ability named without its cost ("unearth"): a costed keyword
/// gets a placeholder `{0}` cost (filters match keywords by kind).
pub(crate) fn keyword_named(word: &str) -> Option<Keyword> {
    let mut c = Cur::new(word);
    if let Some(k) = keyword(&mut c)
        && c.done()
    {
        return Some(k);
    }
    let costed = format!("{word} {{0}}");
    let mut c = Cur::new(&costed);
    keyword(&mut c).filter(|_| c.done())
}

/// "if [condition], [effect]": the effect only if the condition holds; with
/// "instead", in place of the sentence before (CR 608.2c). Targets the
/// branch introduces are chosen only for a kicked spell or a promised gift
/// (CR 601.2c, 702.33d, 702.174m); any other condition with new targets
/// isn't supported. Out of [`effect_text`] to keep its stack frame small.
#[inline(never)]
fn conditional_sentence(
    cond: Condition,
    rest: &str,
    ctx: &mut Ctx,
    effects: &mut Vec<Effect>,
) -> Option<()> {
    let (body, instead) = match (rest.strip_prefix("instead "), rest.strip_suffix(" instead")) {
        (Some(b), _) | (None, Some(b)) => (b, true),
        (None, None) => (rest, false),
    };
    // "it (also) deals 4 damage to …": the spell deals it.
    let body = body
        .strip_prefix("it also deals ")
        .or_else(|| body.strip_prefix("it deals "))
        .map_or_else(|| body.to_owned(), |b| format!("~ deals {b}"));
    let mark = ctx.targets.len();
    // "~ deals 2 damage to any target. if ~ was kicked, it deals 4 damage
    // instead" (Burst Lightning): the same recipient, another amount.
    let same_recipient = match (
        body.strip_prefix("~ deals ")
            .and_then(|b| b.strip_suffix(" damage"))
            .and_then(|n| n.parse::<i64>().ok()),
        effects.last(),
    ) {
        (Some(n), Some(Effect::DealDamage { to, .. })) if instead => Some(Effect::DealDamage {
            to: to.clone(),
            amount: Quantity::Fixed(n),
        }),
        _ => None,
    };
    let then = match same_recipient {
        Some(e) => e,
        None => effect_text(&body, ctx)?,
    };
    if ctx.targets.len() > mark && !matches!(cond, Condition::Kicked | Condition::GiftPromised) {
        return None;
    }
    for t in &mut ctx.targets[mark..] {
        t.when = Some(cond.clone());
    }
    let otherwise = if instead {
        let first = effects.pop()?;
        // "exile target nonland permanent instead" (Tear Asunder): the
        // earlier target isn't chosen for a kicked spell; not supported yet.
        let later = crate::render::target_refs(&then);
        if ctx.targets.len() > mark
            && crate::render::target_refs(&first)
                .iter()
                .any(|i| !later.contains(i))
        {
            return None;
        }
        Some(Box::new(first))
    } else {
        None
    };
    effects.push(Effect::If {
        condition: cond,
        then: Box::new(then),
        otherwise,
    });
    Some(())
}

/// "look at target player's hand" (CR 402.3), "double target player's
/// life total" (CR 701.10d). Out of [`clause`] to keep its stack frame small.
#[inline(never)]
fn player_hand_or_life(c: &mut Cur, ctx: &mut Ctx) -> Option<Effect> {
    for (verb, tail, hand) in [
        ("look at ", "'s hand", true),
        ("double ", "'s life total", false),
    ] {
        let mark = ctx.targets.len();
        let mut probe = *c;
        if probe.lit(verb)
            && let Some(who) = player(&mut probe, ctx)
            && probe.lit(tail)
        {
            *c = probe;
            return Some(if hand {
                Effect::LookAtHand(who)
            } else {
                Effect::DoubleLifeTotal(who)
            });
        }
        ctx.targets.truncate(mark);
    }
    None
}

/// "permanents your opponents control lose hexproof and indestructible until
/// end of turn" (Shadowspear; layer 6, CR 613.1f). Out of [`clause`] to keep
/// its stack frame small.
#[inline(never)]
fn lose_keywords_eot(c: &mut Cur, ctx: &mut Ctx) -> Option<Effect> {
    let mark = ctx.targets.len();
    // "target creature loses all landwalk abilities until end of turn"
    // (Hammerheim): each basic landwalk, the ones the engine has (CR 702.14).
    let mut probe = *c;
    if let Some(what) = objects(&mut probe, ctx)
        && (probe.lit(" loses ") || probe.lit(" lose "))
        && probe.lit("all landwalk abilities until end of turn")
    {
        *c = probe;
        return Some(Effect::Seq(
            BASIC_LANDWALKS
                .iter()
                .map(|t| Effect::LoseKeyword {
                    what: what.clone(),
                    keyword: Keyword::Landwalk((*t).into()),
                })
                .collect(),
        ));
    }
    ctx.targets.truncate(mark);
    // "target creature loses all abilities [until end of turn]" (layer 6,
    // CR 613.1f).
    let mut probe = *c;
    if let Some(what) = objects(&mut probe, ctx)
        && (probe.lit(" loses all abilities") || probe.lit(" lose all abilities"))
    {
        let eot = probe.lit(" until end of turn");
        let rest = probe;
        if rest.done() || rest.s.starts_with(". ") || rest.s.starts_with('.') {
            *c = probe;
            return Some(Effect::LoseAllAbilities {
                what,
                permanent: !eot,
            });
        }
    }
    ctx.targets.truncate(mark);
    let mut probe = *c;
    if let Some(what) = objects(&mut probe, ctx)
        && (probe.lit(" loses ") || probe.lit(" lose "))
        && let Some(keywords) = keyword_list(&mut probe)
        && probe.lit(" until end of turn")
    {
        *c = probe;
        let mut all: Vec<Effect> = keywords
            .into_iter()
            .map(|keyword| Effect::LoseKeyword {
                what: what.clone(),
                keyword,
            })
            .collect();
        return Some(if all.len() == 1 {
            all.remove(0)
        } else {
            Effect::Seq(all)
        });
    }
    ctx.targets.truncate(mark);
    None
}

/// "put a +0/+1 counter or a +1/+0 counter on target creature" (Dwarven
/// Armorer): the controller chooses which as it resolves (CR 608.2d), one
/// target for both. Out of [`clause`] to keep its stack frame small.
#[inline(never)]
fn counter_or_counter(c: &mut Cur, ctx: &mut Ctx) -> Option<Effect> {
    let rest = c.s.strip_prefix("put a ")?;
    let (k1, rest) = rest.split_once(" counter or a ")?;
    let (k2, tail) = rest.split_once(" counter on ")?;
    let (mut a, mut b) = (Cur::new(k1), Cur::new(k2));
    let (Some(first), Some(second)) = (counter_kind(&mut a), counter_kind(&mut b)) else {
        return None;
    };
    if !a.done() || !b.done() {
        return None;
    }
    let mark = ctx.targets.len();
    let text = format!("put a {k1} counter on {tail}");
    let mut inner = Cur::new(&text);
    let Some(Effect::PutCounters {
        what,
        counter,
        amount,
    }) = clause(&mut inner, ctx)
    else {
        ctx.targets.truncate(mark);
        return None;
    };
    let left = inner.s.len();
    if counter != first || left > tail.len() {
        ctx.targets.truncate(mark);
        return None;
    }
    c.s = &c.s[c.s.len() - left..];
    Some(Effect::IfDoes {
        who: PlayerRef::You,
        action: Box::new(Effect::PutCounters {
            what: what.clone(),
            counter: first,
            amount: amount.clone(),
        }),
        then: Box::new(Effect::Seq(Vec::new())),
        otherwise: Some(Box::new(Effect::PutCounters {
            what,
            counter: second,
            amount,
        })),
    })
}

/// "draw up to two cards": choose 0 to N, then draw that many (CR 121.1).
#[inline(never)]
fn draw_up_to(c: &mut Cur) -> Option<Effect> {
    let mut probe = *c;
    if !probe.lit("draw up to ") {
        return None;
    }
    let n = probe.number()?;
    if !(probe.lit(" cards") || (n == 1 && probe.lit(" card"))) {
        return None;
    }
    *c = probe;
    Some(Effect::Seq(vec![
        Effect::Choose {
            what: ChoiceSpec::Number { min: 0, max: n },
            store: "draw_up_to".into(),
        },
        Effect::Draw {
            who: PlayerRef::You,
            amount: Quantity::Expr(QuantityExpr::Var("draw_up_to".into())),
        },
    ]))
}

/// "exchange control of ~ and target nonland permanent", "exchange control
/// of target artifact you control and target artifact an opponent controls"
/// (CR 701.12a). Out of [`clause`] to keep its stack frame small.
#[inline(never)]
fn exchange_control(c: &mut Cur, ctx: &mut Ctx) -> Option<Effect> {
    let one = |c: &mut Cur, ctx: &mut Ctx| -> Option<ObjectRef> {
        if c.lit("~") {
            Some(ObjectRef::This)
        } else {
            target(c, ctx).map(ObjectRef::Target)
        }
    };
    // "two target creatures": two slots, the second different from the
    // first (one "target" instance, CR 115.3, 601.2c).
    let mut probe = *c;
    if probe.lit("two target ")
        && let Some((f, true)) = filter(&mut probe)
    {
        *c = probe;
        let spec = |different_from| TargetSpec {
            what: TargetKind::Object(f.clone()),
            up_to: None,
            when: None,
            different_from,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        };
        let a = ctx.add(spec(None));
        let b = ctx.add(spec(Some(a)));
        return Some(Effect::ExchangeControl {
            a: ObjectRef::Target(a),
            b: ObjectRef::Target(b),
            otherwise: None,
        });
    }
    let a = one(c, ctx)?;
    if !c.lit(" and ") {
        return None;
    }
    let b = one(c, ctx)?;
    if a == b {
        return None;
    }
    Some(Effect::ExchangeControl {
        a,
        b,
        otherwise: None,
    })
}

/// "you may search your library for a basic land card, put it onto the
/// battlefield tapped, then shuffle": the shuffle is part of what you may
/// do (CR 701.24a), not done when the search is declined. `None` if the
/// sentence isn't one. Out of [`effect_text`] to keep its frame small.
#[inline(never)]
fn may_search_then_shuffle(sentence: &str, ctx: &mut Ctx) -> Option<Option<Effect>> {
    let body = sentence
        .strip_prefix("you may ")?
        .strip_suffix(", then shuffle")?;
    if !body.starts_with("search your library for ") {
        return None;
    }
    // Not a plain search: the general reading handles it.
    let Some(search @ Effect::Search { .. }) = clause_with_and(body, ctx) else {
        return None;
    };
    Some(Some(Effect::May(Box::new(Effect::Seq(vec![
        search,
        Effect::Shuffle(PlayerRef::You),
    ])))))
}

/// "look at the top seven cards of your library. then you may sacrifice a
/// creature. if you do, you may put a creature card with mana value x or
/// less from among those cards onto the battlefield, where x is 1 plus the
/// sacrificed creature's mana value. put the rest on the bottom of your
/// library in a random order" (Birthing Ritual).
#[inline(never)]
fn look_then_sacrifice(text: &str, ctx: &mut Ctx) -> Option<Effect> {
    let mut c = Cur::new(text.strip_prefix("look at the top ")?);
    let n = c.number()?;
    if !c.lit(" cards of your library. then you may sacrifice a ") {
        return None;
    }
    let (what, rest) = c.s.split_once(". if you do, you may put a ")?;
    let mut w = Cur::new(what);
    let (sac, false) = filter(&mut w)? else {
        return None;
    };
    if !w.done() {
        return None;
    }
    let (card, rest) = rest.split_once(
        " with mana value x or less from among those cards onto the battlefield, where x is ",
    )?;
    let q = rest.strip_suffix(". put the rest on the bottom of your library in a random order")?;
    let mut k = Cur::new(card);
    let (mut take, false) = filter(&mut k)? else {
        return None;
    };
    if !k.done() {
        return None;
    }
    take.max_mana_value_x = true;
    let mut qc = Cur::new(q);
    let x = equal_qty(&mut qc, ctx)?;
    if !qc.done() {
        return None;
    }
    let count = Quantity::Fixed(n);
    let look = |take: Option<TakeSpec>| Effect::LookAtTop {
        who: PlayerRef::You,
        count: count.clone(),
        take,
        rest: RestOrder::BottomRandom,
    };
    Some(Effect::Seq(vec![
        Effect::LookAtCards(ObjectSet::TopOfLibrary {
            owner: PlayerRef::You,
            count: count.clone(),
        }),
        Effect::IfDoes {
            who: PlayerRef::You,
            action: Box::new(Effect::Sacrifice {
                who: PlayerRef::You,
                what: ObjectSet::ChosenFrom {
                    who: PlayerRef::You,
                    zone: ZoneName::Battlefield,
                    filter: sac,
                    count: Quantity::Fixed(1),
                },
            }),
            then: Box::new(Effect::WithX {
                x,
                effect: Box::new(look(Some(TakeSpec {
                    filter: take,
                    up_to: 1,
                    to: Destination::Battlefield,
                    remember: None,
                    exactly: false,
                }))),
            }),
            otherwise: Some(Box::new(look(None))),
        },
    ]))
}

/// "put a creature card exiled with ~ onto the battlefield under your
/// control with a finality counter on it. it gains haste. sacrifice it at
/// the beginning of the next end step" (Emperor of Bones; CR 607.2a,
/// 122.1h).
#[inline(never)]
fn put_exiled_with(text: &str) -> Option<Effect> {
    let rest = text
        .strip_prefix("put a ")
        .or_else(|| text.strip_prefix("put an "))?;
    let (what, tail) = rest.split_once(" exiled with ~ onto the battlefield under your control")?;
    let mut c = Cur::new(what);
    let (mut filter, false) = filter(&mut c)? else {
        return None;
    };
    if !c.done() {
        return None;
    }
    filter.remembered = Some("exiled".into());
    let put = ObjectRef::Remembered("put_onto_battlefield".into());
    let tail = tail.strip_prefix(" with a finality counter on it")?;
    if tail != ". it gains haste. sacrifice it at the beginning of the next end step" {
        return None;
    }
    Some(Effect::Seq(vec![
        Effect::MoveWithCounters {
            what: ObjectSet::ChosenFrom {
                who: PlayerRef::You,
                zone: ZoneName::Exile,
                filter,
                count: Quantity::Fixed(1),
            },
            to: Destination::Battlefield,
            under_owners: false,
            counter: CounterKind::Finality,
            amount: Quantity::Fixed(1),
        },
        Effect::GainKeywordForever {
            what: ObjectSet::One(put.clone()),
            keyword: Keyword::Haste,
        },
        Effect::Delayed {
            at: Trigger::BeginningOf {
                step: StepName::End,
                whose: PlayerRel::Any,
            },
            effect: Box::new(Effect::Sacrifice {
                who: PlayerRef::You,
                what: ObjectSet::One(put),
            }),
            about: None,
        },
    ]))
}

/// "reveal cards from the top of your library until you reveal an elf or
/// elemental card. put that card into your hand and the rest on the bottom
/// of your library in a random order" (CR 701.20a), and Nissa's "[effect].
/// then if this is the second time this ability has resolved this turn,
/// [that]".
#[inline(never)]
fn reveal_until_text(text: &str, ctx: &mut Ctx) -> Option<Effect> {
    for (word, n) in [("second", 2), ("third", 3), ("fourth", 4)] {
        let mark =
            format!(". then if this is the {word} time this ability has resolved this turn, ");
        if let Some((head, tail)) = text.split_once(mark.as_str()) {
            let first = effect_text(head, ctx)?;
            let then = effect_text(tail, ctx)?;
            return Some(Effect::Seq(vec![
                first,
                Effect::If {
                    condition: Condition::ResolvedThisTurn(n),
                    then: Box::new(then),
                    otherwise: None,
                },
            ]));
        }
    }
    let rest = text.strip_prefix("reveal cards from the top of your library until you reveal ")?;
    let (what, tail) = rest.split_once(". ")?;
    if tail
        != "put that card into your hand and the rest on the bottom of your library in a random order"
    {
        return None;
    }
    let mut c = Cur::new(what);
    if !(c.lit("a ") || c.lit("an ")) {
        return None;
    }
    let (filter, false) = filter(&mut c)? else {
        return None;
    };
    if !c.done() {
        return None;
    }
    Some(Effect::RevealUntil {
        who: PlayerRef::You,
        filter,
        found_to: Destination::Hand,
        rest_to: Destination::BottomOfLibrary,
    })
}

/// "search your library for a creature card, reveal it, then shuffle and
/// put that card on top": `None` if the sentence isn't one. Out of
/// [`effect_text`] to keep its stack frame small.
#[inline(never)]
fn tutor_to_top(sentence: &str, ctx: &mut Ctx) -> Option<Option<Effect>> {
    // "you may search …" (Merrow Harbinger): an optional search (CR 701.23a).
    let (may, sentence) = match sentence.strip_prefix("you may ") {
        Some(rest) => (true, rest),
        None => (false, sentence),
    };
    let head = sentence.strip_suffix(", then shuffle and put that card on top")?;
    if !head.starts_with("search your library for ") {
        return None;
    }
    let text = format!("{head}, put it on top of your library");
    Some(clause_with_and(&text, ctx).map(|e| if may { Effect::May(Box::new(e)) } else { e }))
}

/// "exile it / sacrifice it at the beginning of the next end step" right
/// after a token creation: "it" is the token (Kiki-Jiki, Flameshadow
/// Conjuring), read as "that token".
fn token_it_sentence(sentence: &str, effects: &[Effect]) -> Option<String> {
    if !matches!(effects.last(), Some(Effect::GainKeywordForever { .. }))
        && !effects.last().is_some_and(creates_token)
        && !granted_to_token(effects.last())
        || !effects.iter().any(creates_token)
    {
        return None;
    }
    // "create x tokens that are copies of …. They gain haste. Exile them at
    // the beginning of the next end step" (Rionya): "they" and "them" are
    // the tokens.
    if effects.iter().any(|e| {
        matches!(e, Effect::WithX { effect, .. }
            if matches!(**effect, Effect::CreateTokenCopy { count: Some(_), .. }))
    }) {
        if sentence == "they gain haste" {
            return Some("those tokens gain haste".into());
        }
        if sentence == "exile them at the beginning of the next end step" {
            return Some("exile those tokens at the beginning of the next end step".into());
        }
    }
    // "It gains haste [until end of turn]" right after a token copy is
    // created (Molten Duplication, Orthion): "it" is the token, not the
    // copied creature (CR 111.10, 707.2).
    if matches!(effects.last(), Some(Effect::CreateTokenCopy { .. }))
        && let Some(rest) = sentence.strip_prefix("it gains haste")
        && (rest.is_empty() || rest == " until end of turn" || rest.starts_with(" and \""))
    {
        return Some(format!("that token gains haste{rest}"));
    }
    // "Create a 0/0 … Fractal creature token. Put three +1/+1 counters on
    // it" (Additive Evolution): "it" is the token just created, not this
    // object (CR 111.1, 608.2c).
    if effects.last().is_some_and(creates_token)
        && let Some(counters) = sentence
            .strip_prefix("put ")
            .and_then(|r| r.strip_suffix(" on it"))
        && counters.contains(" counter")
    {
        return Some(format!("put {counters} on that token"));
    }
    for verb in ["exile", "sacrifice"] {
        if let Some(rest) = sentence
            .strip_prefix(verb)
            .and_then(|r| r.strip_prefix(" it at the beginning of the next end step"))
            && rest.is_empty()
        {
            return Some(format!(
                "{verb} that token at the beginning of the next end step"
            ));
        }
    }
    None
}

/// "[~ deals N damage divided as you choose among any number of] targets /
/// target creatures [and/or planeswalkers]": up to N targets, each dealt at
/// least 1 (CR 601.2d), the division announced as it's cast or put on the
/// stack (CR 603.3d).
fn divided_damage(c: &mut Cur, ctx: &mut Ctx, n: i64, most: i64) -> Option<Effect> {
    let what = if c.lit("targets") {
        TargetKind::Any
    } else if c.lit("target creatures and/or planeswalkers") {
        TargetKind::Object(ObjectFilter {
            types: vec!["creature".into(), "planeswalker".into()],
            ..ObjectFilter::default()
        })
    } else if c.lit("target creatures") {
        TargetKind::Object(ObjectFilter {
            types: vec!["creature".into()],
            ..ObjectFilter::default()
        })
    } else {
        return None;
    };
    let slot = u8::try_from(ctx.targets.len()).ok()?;
    ctx.targets.push(TargetSpec {
        what,
        up_to: Some(u32::try_from(most).ok()?),
        when: None,
        different_from: None,
        same_zone: false,
        distinct_mana_values: false,
        count_x: false,
        at_least: Some(1),
    });
    Some(Effect::DealDividedDamage {
        slot,
        amount: Quantity::Fixed(n),
        most: (most != n).then(|| u32::try_from(most).ok()).flatten(),
    })
}

/// A token creation: "create …", or "create x tokens …, where x is …".
fn creates_token(e: &Effect) -> bool {
    match e {
        Effect::CreateToken { .. } | Effect::CreateTokenCopy { .. } => true,
        Effect::WithX { effect, .. } => matches!(**effect, Effect::CreateTokenCopy { .. }),
        _ => false,
    }
}

/// "that token gains haste [until end of turn] [and \"…\"]": a grant to the
/// token just created.
fn granted_to_token(e: Option<&Effect>) -> bool {
    let token =
        |w: &ObjectSet| matches!(w, ObjectSet::One(ObjectRef::Remembered(n)) if n == "token");
    match e {
        Some(Effect::GainKeyword { what, .. }) => token(what),
        Some(Effect::Seq(v)) => matches!(v.first(), Some(Effect::GainKeywordForever { what, .. }) if token(what))
            && v.iter().skip(1).all(
                |e| matches!(e, Effect::GainAbility { what, permanent: true, .. } if token(what)),
            ),
        _ => false,
    }
}

/// "gain control of target creature for as long as ~ remains tapped",
/// "for as long as ~ remains tapped, target creature gets +1/+1": the effect
/// read with "until end of turn", wrapped in [`Effect::WhileSourceTapped`].
fn while_tapped(sentence: &str, ctx: &mut Ctx) -> Option<Effect> {
    const TAIL: [(&str, bool, bool); 3] = [
        (
            " for as long as you control ~ and ~ remains tapped",
            true,
            false,
        ),
        (" for as long as ~ remains tapped", false, false),
        // Yuffie: "gain control of target noncreature artifact for as long
        // as you control ~".
        (" for as long as you control ~", true, true),
    ];
    let (body, control, control_only) = TAIL
        .iter()
        .find_map(|(t, c, o)| sentence.strip_suffix(t).map(|b| (b.to_owned(), *c, *o)))
        .or_else(|| {
            sentence
                .strip_prefix("for as long as ~ remains tapped, ")
                .map(|b| (b.to_owned(), false, false))
        })?;
    if control_only && !body.starts_with("gain control of ") {
        return None;
    }
    let body = match body.strip_prefix("that creature ") {
        Some(rest) => format!("it {rest}"),
        None => body,
    };
    let inner = if let Some(head) =
        body.strip_suffix(" doesn't untap during its controller's untap step")
    {
        format!("{head} doesn't untap during its controller's next untap step")
    } else {
        format!(
            "{} until end of turn",
            body.replacen(" and has ", " and gains ", 1)
        )
    };
    let mark = ctx.targets.len();
    let mut c = Cur::new(&inner);
    match clause(&mut c, ctx) {
        Some(e) if c.done() => Some(Effect::WhileSourceTapped {
            effect: Box::new(e),
            control,
            control_only,
        }),
        _ => {
            ctx.targets.truncate(mark);
            None
        }
    }
}

/// "Target player reveals their hand. You choose a nonland card from it.
/// That player discards that card." and what follows ("You lose 2 life").
fn hand_attack<'a>(text: &'a str, ctx: &mut Ctx) -> Option<(Effect, &'a str)> {
    let mark = ctx.targets.len();
    let mut c = Cur::new(text);
    let Some(t) = target(&mut c, ctx) else {
        ctx.targets.truncate(mark);
        return None;
    };
    let player = matches!(
        ctx.targets.get(usize::from(t)).map(|s| &s.what),
        Some(TargetKind::Player(_))
    );
    let ok = player && c.lit(" reveals their hand. you choose ") && (c.lit("a ") || c.lit("an "));
    let fail = |ctx: &mut Ctx| {
        ctx.targets.truncate(mark);
        None
    };
    let Some((mut f, false)) = ok.then(|| filter(&mut c)).flatten() else {
        return fail(ctx);
    };
    if !c.lit(" from it") {
        return fail(ctx);
    }
    // Inquisition: "… from it with mana value 3 or less".
    let mut probe = c;
    if probe.lit(" with mana value ")
        && let Some(n) = probe.number().and_then(|n| u32::try_from(n).ok())
        && probe.lit(" or less")
    {
        f.max_mana_value = Some(n);
        c = probe;
    }
    if !c.lit(". that player discards that card") {
        return fail(ctx);
    }
    let rest = c.s.strip_prefix(". ").unwrap_or(c.s);
    Some((
        Effect::Discard {
            who: PlayerRef::Target(t),
            what: DiscardSpec::YouChoose { filter: f },
        },
        rest,
    ))
}

/// "Exile the top two cards of your library. Until the end of your next
/// turn, you may play those cards" (impulse draw; CR 601.2, 305.1).
#[inline(never)]
fn impulse(text: &str, ctx: &mut Ctx) -> Option<Effect> {
    // "you may exile that many cards …" (Virtue of Courage).
    if let Some(rest) = text.strip_prefix("you may ") {
        return impulse(rest, ctx).map(|e| Effect::May(Box::new(e)));
    }
    let (head, tail) = text.split_once(". ")?;
    let mark = ctx.targets.len();
    let mut owner = PlayerRef::You;
    // "of your library", "of target player's library".
    let library = |c: &mut Cur, ctx: &mut Ctx, owner: &mut PlayerRef| -> bool {
        if c.lit("your library") {
            return true;
        }
        let save = *c;
        if let Some(t) = target(c, ctx)
            && matches!(
                ctx.targets.get(usize::from(t)).map(|s| &s.what),
                Some(TargetKind::Player(_))
            )
            && c.lit("'s library")
        {
            *owner = PlayerRef::Target(t);
            return true;
        }
        *c = save;
        false
    };
    let (n, count) = if head == "exile that many cards from the top of your library" {
        (2, Quantity::Expr(QuantityExpr::TriggeringAmount))
    } else {
        let mut c = Cur::new(head);
        let r = if c.lit("exile cards equal to ") {
            // "exile cards equal to its mana value from the top of target
            // player's library" (Rakdos, the Muscle).
            let q = equal_qty(&mut c, ctx);
            match q {
                Some(q) if c.lit(" from the top of ") && library(&mut c, ctx, &mut owner) => {
                    Some((2, q))
                }
                _ => None,
            }
        } else if c.lit("exile the top ") {
            if c.lit("card of ") {
                library(&mut c, ctx, &mut owner).then_some((1, Quantity::Fixed(1)))
            } else {
                match c.number() {
                    Some(n) if n > 1 && c.lit(" cards of ") && library(&mut c, ctx, &mut owner) => {
                        Some((n, Quantity::Fixed(n)))
                    }
                    _ => None,
                }
            }
        } else {
            None
        };
        match r {
            Some(r) if c.done() => r,
            _ => {
                ctx.targets.truncate(mark);
                return None;
            }
        }
    };
    let object = if n == 1 {
        ["that card", "it"]
    } else {
        ["those cards", "them"]
    };
    // "…, and mana of any type can be spent to cast those spells".
    let (tail, any_mana) = match tail
        .strip_suffix(", and mana of any type can be spent to cast those spells")
        .or_else(|| tail.strip_suffix(", and mana of any type can be spent to cast that spell"))
    {
        Some(t) => (t, true),
        None => (tail, false),
    };
    // "… you may play that card without paying its mana cost" (Mind's
    // Desire; CR 118.9).
    let (tail, free) = match tail
        .strip_suffix(" without paying its mana cost")
        .or_else(|| tail.strip_suffix(" without paying their mana costs"))
    {
        Some(t) => (t, true),
        None => (tail, false),
    };
    // "you may play it until you exile another card with ~" (Unstable Amulet).
    let (tail, until_another_exiled) = match tail
        .strip_suffix(" until you exile another card with ~")
        .and_then(|r| r.strip_prefix("you may play "))
    {
        Some(rest) if n == 1 => (rest, true),
        _ => (tail, false),
    };
    let parsed = if until_another_exiled {
        Some((tail, false, false))
    } else if let Some(rest) = tail.strip_prefix("until the end of your next turn, you may play ") {
        Some((rest, true, false))
    } else if let Some(rest) = tail.strip_prefix("until your next end step, you may play ") {
        Some((rest, false, true))
    } else {
        tail.strip_prefix("you may play ")
            .and_then(|r| r.strip_suffix(" this turn"))
            .or_else(|| tail.strip_prefix("until end of turn, you may play "))
            .map(|r| (r, false, false))
    };
    let Some((rest, until_next_turn, until_end_step)) = parsed else {
        ctx.targets.truncate(mark);
        return None;
    };
    if !object.contains(&rest) {
        ctx.targets.truncate(mark);
        return None;
    }
    Some(Effect::Seq(vec![
        Effect::Exile {
            what: ObjectSet::TopOfLibrary { owner, count },
            face_down: false,
            remember: Some("impulse".into()),
        },
        Effect::MayPlay {
            what: ObjectSet::One(ObjectRef::Remembered("impulse".into())),
            lands: true,
            any_mana,
            while_exiled: false,
            until_next_turn,
            until_end_step,
            free,
            only: None,
            owner_draws: false,
            until_another_exiled,
            if_control: None,
        },
    ]))
}

/// Valakut Awakening's effect text.
pub(crate) const VALAKUT_AWAKENING: &str = "put any number of cards from your hand on the bottom of your library, then draw that many cards plus one";

/// Valakut Awakening: any number of cards from the hand to the bottom of the
/// library, then that many cards plus one drawn.
pub(crate) const WINDS: &str = "discard all the cards in your hand, then draw that many cards";

/// Tolarian Winds: discard the hand, then draw one card per card discarded.
pub(crate) fn winds() -> Effect {
    Effect::Seq(vec![
        Effect::Discard {
            who: PlayerRef::You,
            what: DiscardSpec::Hand,
        },
        Effect::Draw {
            who: PlayerRef::You,
            amount: Quantity::Expr(QuantityExpr::NumberRemembered("discarded".into())),
        },
    ])
}

pub(crate) fn valakut_awakening() -> Effect {
    Effect::Seq(vec![
        Effect::MoveCards {
            who: PlayerRef::You,
            from: ZoneName::Hand,
            count: Quantity::Fixed(0),
            to: Destination::BottomOfLibrary,
            any_number: Some("put".into()),
        },
        Effect::Draw {
            who: PlayerRef::You,
            amount: Quantity::Expr(QuantityExpr::Plus(
                Box::new(Quantity::Expr(QuantityExpr::Var("put".into()))),
                1,
            )),
        },
    ])
}

/// Glimpse the Impossible's delayed end-step sentence.
pub(crate) const GLIMPSE_TAIL: &str = ". at the beginning of the next end step, if any of those cards remain exiled, put them into your graveyard, then create a 0/1 colorless eldrazi spawn creature token for each card put into your graveyard this way. those tokens have \"sacrifice ~: add {c}.\"";
/// The token Glimpse the Impossible creates, in the "with" wording.
const GLIMPSE_TOKEN: &str =
    "create a 0/1 colorless eldrazi spawn creature token with \"sacrifice ~: add {c}.\"";

/// Hellkite Courser's effect: "you may put a commander you own from the
/// command zone onto the battlefield. It gains haste. Return it to the
/// command zone at the beginning of the next end step."
pub(crate) fn hellkite_commander() -> Effect {
    let it = || ObjectSet::One(ObjectRef::Remembered("commander".into()));
    Effect::May(Box::new(Effect::Seq(vec![
        Effect::ChooseOneOf {
            what: ObjectSet::All(ObjectFilter {
                commander: true,
                owner: PlayerRel::You,
                zone: Some(ZoneName::Command),
                ..ObjectFilter::default()
            }),
            remember: "commander".into(),
        },
        Effect::Move {
            what: it(),
            to: Destination::Battlefield,
            under_owners: false,
        },
        Effect::GainKeywordForever {
            what: it(),
            keyword: Keyword::Haste,
        },
        Effect::Delayed {
            at: Trigger::BeginningOf {
                step: StepName::End,
                whose: PlayerRel::Any,
            },
            // The delayed trigger keeps this effect's context (CR 603.7a, 603.7c).
            effect: Box::new(Effect::Move {
                what: it(),
                to: Destination::CommandZone,
                under_owners: false,
            }),
            about: None,
        },
    ])))
}

/// Sentences read whole: "its controller may search their library for a
/// basic land card, put it onto the battlefield, then shuffle" (Path to
/// Exile, Ghost Quarter) and "each player shuffles their hand and graveyard
/// into their library, then draws seven cards" (Timetwister).
/// "create a royal role token attached to target creature you control"
/// (CR 111.10j–r).
/// "create your choice of a blood token, a clue token, or a food token"
/// (Transmutation Font): predefined tokens only (CR 111.10).
fn create_token_choice(text: &str) -> Option<Effect> {
    let rest = text
        .trim_end_matches('.')
        .strip_prefix("create your choice of ")?;
    let mut names = Vec::new();
    for part in rest.split(", ") {
        let part = part.strip_prefix("or ").unwrap_or(part);
        let mut words = part.split(" or ");
        for item in words.by_ref() {
            let item = item
                .strip_prefix("a ")
                .or_else(|| item.strip_prefix("an "))?
                .strip_suffix(" token")?;
            if !["treasure", "clue", "food", "blood", "gold", "powerstone"].contains(&item) {
                return None;
            }
            let mut cap = item.to_owned();
            cap[..1].make_ascii_uppercase();
            names.push(TokenSpec::Predefined(cap));
        }
    }
    (names.len() >= 2).then_some(Effect::CreateTokenChoice(names))
}

fn create_role(text: &str, ctx: &mut Ctx) -> Option<Effect> {
    let text = text.trim_end_matches('.');
    if let Some(rest) = text
        .strip_prefix("create a ")
        .or_else(|| text.strip_prefix("create an "))
        && let Some((role, on)) = rest.split_once(" role token attached to ")
        && !role.is_empty()
        && role.chars().all(|ch| ch.is_ascii_lowercase() || ch == ' ')
    {
        let role = role
            .split(' ')
            .map(|w| {
                let mut ch = w.chars();
                ch.next()
                    .map(|f| f.to_uppercase().chain(ch).collect::<String>())
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(" ");
        let that = on == "that creature" || on == "it";
        let on = if that {
            ObjectRef::Target(ctx.last()?)
        } else {
            let mut c = Cur::new(on);
            let slot = target(&mut c, ctx)?;
            if !c.done() {
                return None;
            }
            ObjectRef::Target(slot)
        };
        return Some(Effect::CreateRole {
            role: format!("{role} Role"),
            on,
            that,
        });
    }
    None
}

fn sentence_effect(s: &str, ctx: &mut Ctx) -> Option<Effect> {
    if let Some(e) = create_role(s, ctx) {
        return Some(e);
    }
    if let Some(e) = create_token_choice(s) {
        return Some(e);
    }
    // "each creature that convoked ~ connives" (Lethal Scheme; CR 701.50c).
    if let Some(what) = s
        .trim_end_matches('.')
        .strip_prefix("each ")
        .and_then(|t| t.strip_suffix(" connives"))
    {
        let f = if what == "creature that convoked ~" {
            ObjectFilter {
                types: vec!["creature".into()],
                convoked: true,
                ..ObjectFilter::default()
            }
        } else {
            let mut c = Cur::new(what);
            match filter(&mut c) {
                Some((f, false)) if c.done() => f,
                _ => return None,
            }
        };
        return Some(Effect::ForEachObject {
            what: ObjectSet::All(f),
            effect: Box::new(crate::ir::connive(ObjectRef::Remembered(
                "each_object".into(),
            ))),
        });
    }
    if let Some(e) = keep_one_of_each(s) {
        return Some(e);
    }
    // "[you may] exile ~, then return him to the battlefield transformed
    // under his owner's control" (CR 712.14a; Ajani, Nacatl Pariah): one
    // sentence, before the ", then" split.
    let (may, body) = match s.strip_prefix("you may ") {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    for (pronoun, possessive) in [("it", "its"), ("him", "his"), ("her", "her")] {
        if body
            == format!(
                "exile ~, then return {pronoun} to the battlefield transformed under {possessive} owner's control"
            )
        {
            let e = Effect::Seq(vec![
                Effect::Exile {
                    what: ObjectSet::One(ObjectRef::This),
                    face_down: false,
                    remember: None,
                },
                Effect::ReturnTransformed(ObjectSet::One(ObjectRef::This)),
            ]);
            return Some(if may { Effect::May(Box::new(e)) } else { e });
        }
    }
    // "if there are no depletion counters on ~, sacrifice it".
    if let Some(rest) = s.strip_prefix("if there are no ") {
        let mut c = Cur::new(rest);
        let counter = counter_kind(&mut c)?;
        let then = c.s.strip_prefix(" counters on ~, ")?;
        let then = clause_with_and(then, ctx)?;
        return Some(Effect::If {
            condition: Condition::Not(Box::new(Condition::AtLeast(
                Quantity::Expr(QuantityExpr::CountersOn {
                    what: ObjectRef::This,
                    counter,
                }),
                Quantity::Fixed(1),
            ))),
            then: Box::new(then),
            otherwise: None,
        });
    }
    // Spell mastery and the like: "if there are two or more instant and/or
    // sorcery cards in your graveyard, [effect]" (CR 608.2c).
    if let Some(rest) = s.strip_prefix("if there are ") {
        let mut c = Cur::new(rest);
        let n = c.number()?;
        if !c.lit(" or more ") {
            return None;
        }
        let (mut f, true) = filter(&mut c)? else {
            return None;
        };
        let then = c.s.strip_prefix(" in your graveyard, ")?;
        f.zone = Some(ZoneName::Graveyard);
        f.owner = PlayerRel::You;
        let then = clause_with_and(then, ctx)?;
        return Some(Effect::If {
            condition: Condition::AtLeast(
                Quantity::Expr(QuantityExpr::Count(f)),
                Quantity::Fixed(n),
            ),
            then: Box::new(then),
            otherwise: None,
        });
    }
    // "exile target creature you control, then return it to the battlefield
    // under its owner's control" (Ephemerate; CR 400.7).
    if let Some(rest) = s.strip_prefix("exile ") {
        // "…, then return it to the battlefield tapped under its owner's
        // control" (Eldrazi Confluence).
        if let Some(head) = rest
            .strip_suffix(", then return it to the battlefield tapped under its owner's control")
        {
            let mark = ctx.targets.len();
            let mut c = Cur::new(head);
            if let Some(what @ ObjectSet::One(_)) = objects(&mut c, ctx)
                && c.done()
            {
                return Some(Effect::FlickerTapped(what));
            }
            ctx.targets.truncate(mark);
        }
        for tail in [
            ", then return it to the battlefield under its owner's control",
            ", then return that card to the battlefield under its owner's control",
            ", then return those cards to the battlefield under their owners' control",
            ", then return them to the battlefield under their owners' control",
        ] {
            if let Some(head) = rest.strip_suffix(tail) {
                let mark = ctx.targets.len();
                let mut c = Cur::new(head);
                if let Some(what) = objects(&mut c, ctx)
                    && c.done()
                {
                    return Some(Effect::Flicker(what));
                }
                ctx.targets.truncate(mark);
            }
        }
        // "exile it, then return that card to its owner's hand" (Meticulous
        // Excavation: an unearthed permanent is exiled before it would
        // otherwise leave, CR 702.84a, then the card returns from exile).
        for tail in [
            ", then return that card to its owner's hand",
            ", then return it to its owner's hand",
        ] {
            if let Some(head) = rest.strip_suffix(tail) {
                let mark = ctx.targets.len();
                let mut c = Cur::new(head);
                if let Some(what) = objects(&mut c, ctx)
                    && c.done()
                {
                    return Some(Effect::Seq(vec![
                        Effect::Exile {
                            what,
                            face_down: false,
                            remember: Some("exiled_to_hand".into()),
                        },
                        Effect::Move {
                            what: ObjectSet::One(ObjectRef::Remembered("exiled_to_hand".into())),
                            to: Destination::Hand,
                            under_owners: false,
                        },
                    ]));
                }
                ctx.targets.truncate(mark);
            }
        }
        for tail in [
            ", then return that card to the battlefield under your control",
            ", then return it to the battlefield under your control",
            ", then return those cards to the battlefield under your control",
        ] {
            if let Some(head) = rest.strip_suffix(tail) {
                let mark = ctx.targets.len();
                let mut c = Cur::new(head);
                if let Some(what) = objects(&mut c, ctx)
                    && c.done()
                {
                    return Some(Effect::FlickerYours(what));
                }
                ctx.targets.truncate(mark);
            }
        }
    }
    // "its controller may search their library for a basic land card, put it
    // onto the battlefield, then shuffle" (Path to Exile); "that player may
    // search their library for a noncreature artifact card, …" (Arcum
    // Dagsson; CR 701.23a).
    if let Some((card, rest)) = s
        .strip_prefix("its controller may search their library for ")
        .or_else(|| s.strip_prefix("that player may search their library for "))
        .and_then(|r| r.split_once(" card, put it onto the battlefield"))
    {
        let to = match rest {
            ", then shuffle" => Destination::Battlefield,
            " tapped, then shuffle" => Destination::BattlefieldTapped,
            _ => return None,
        };
        let mut c = Cur::new(card);
        if !(c.lit("a ") || c.lit("an ")) {
            return None;
        }
        let (filter, false) = filter(&mut c)? else {
            return None;
        };
        if !c.done() || filter.zone.is_some() || filter.controller != PlayerRel::Any {
            return None;
        }
        let who = PlayerRef::ControllerOf(ObjectRef::Target(ctx.last()?));
        return Some(Effect::IfDoes {
            who: who.clone(),
            action: Box::new(Effect::Search {
                who: who.clone(),
                filter,
                count: Quantity::Fixed(1),
                to,
                reveal: false,
                max_mana_value: None,
                graveyard: false,
                rest_to: None,
                remember: None,
                up_to: false,
                different_names: false,
                split: None,
                library: None,
                hold: false,
                min_mana_value: None,
            }),
            then: Box::new(Effect::Shuffle(who)),
            otherwise: None,
        });
    }
    if let Some(rest) = s.strip_prefix(
        "each player shuffles their hand and graveyard into their library, then draws ",
    ) {
        let mut c = Cur::new(rest);
        let n = c.number()?;
        if !(c.lit(" cards") && c.done()) {
            return None;
        }
        let zone = |zone| Effect::Move {
            what: ObjectSet::Zone {
                owner: PlayerRef::Each,
                zone,
            },
            to: Destination::TopOfLibrary,
            under_owners: false,
        };
        return Some(Effect::Seq(vec![
            Effect::ForEachPlayer {
                players: PlayerRel::Any,
                effect: Box::new(Effect::Seq(vec![
                    zone(ZoneName::Hand),
                    zone(ZoneName::Graveyard),
                    Effect::Shuffle(PlayerRef::Each),
                ])),
            },
            Effect::ForEachPlayer {
                players: PlayerRel::Any,
                effect: Box::new(Effect::Draw {
                    who: PlayerRef::Each,
                    amount: Quantity::Fixed(n),
                }),
            },
        ]));
    }
    // "each player discards their hand, then draws seven cards" (Wheel of
    // Fortune): every player discards, then every player draws (CR 101.4).
    if let Some(rest) = s.strip_prefix("each player discards their hand, then draws ") {
        let mut c = Cur::new(rest);
        let n = draw_amount(&mut c)?;
        if !c.done() {
            return None;
        }
        return Some(Effect::Seq(vec![
            Effect::ForEachPlayer {
                players: PlayerRel::Any,
                effect: Box::new(Effect::Discard {
                    who: PlayerRef::Each,
                    what: DiscardSpec::Hand,
                }),
            },
            Effect::ForEachPlayer {
                players: PlayerRel::Any,
                effect: Box::new(Effect::Draw {
                    who: PlayerRef::Each,
                    amount: Quantity::Fixed(n),
                }),
            },
        ]));
    }
    // "each player shuffles their graveyard into their library" (Survive;
    // CR 701.24a).
    if s == "each player shuffles their graveyard into their library" {
        return Some(Effect::ForEachPlayer {
            players: PlayerRel::Any,
            effect: Box::new(crate::ir::shuffle_graveyard_into_library(PlayerRef::Each)),
        });
    }
    None
}

/// A land (or "~") becoming a creature until end of turn (manlands; CR
/// 305.7, 613.1d-e, 613.4b). Kept out of [`clause`] to keep its stack frame
/// small (the parser recurses through it).
#[inline(never)]
fn becomes_creature(c: &mut Cur, ctx: &mut Ctx) -> Option<Effect> {
    // "~ becomes a 2/2 creature with all creature types until end of turn"
    // (Mutavault; CR 205.3m): read without the phrase, then flagged. The
    // phrase comes before the rest, so the rest is a suffix of both texts.
    const ALL: &str = " creature with all creature types until end of turn";
    if let Some(pos) = c.s.find(ALL) {
        let text = format!(
            "{} creature until end of turn{}",
            &c.s[..pos],
            &c.s[pos + ALL.len()..]
        );
        let mut inner = Cur::new(&text);
        let mut e = becomes_creature(&mut inner, ctx)?;
        let first = match &mut e {
            Effect::Seq(v) => v.first_mut(),
            other => Some(other),
        };
        let Some(Effect::Become {
            all_creature_types,
            add_subtypes,
            ..
        }) = first
        else {
            return None;
        };
        if !add_subtypes.is_empty() {
            return None;
        }
        *all_creature_types = true;
        let rest = inner.s.len();
        if rest > c.s.len() - pos - ALL.len() {
            return None;
        }
        c.s = &c.s[c.s.len() - rest..];
        return Some(e);
    }
    // "until end of turn, ~ becomes a 3/2 blue and black Elemental
    // creature. it's still a land" (Creeping Tar Pit), "target land you
    // control becomes a 3/3 Elemental creature with haste until end of
    // turn" (Llanowar Loamspeaker).
    let mark = ctx.targets.len();
    let mut probe = *c;
    let prefixed = probe.lit("until end of turn, ");
    // "becomes an x/x …, where x is …" (Destiny Spinner): read the body
    // as "0/0 …" and take the base power and toughness from X.
    let mut x_pt = false;
    let body_text: String;
    if let Some(what) = objects(&mut probe, ctx)
        && (probe.lit(" becomes a ") || probe.lit(" becomes an "))
        && let Some(mut body) = (if probe.lit("x/x ") {
            x_pt = true;
            body_text = format!("0/0 {}", probe.s);
            Some(Cur::new(&body_text))
        } else {
            Some(probe)
        })
        && let Some(TokenSpec::Creature {
            power,
            toughness,
            colors,
            subtypes,
            keywords,
            types,
            ..
        }) = creature_token_body(&mut body)
        && let Some(rest) = probe.s.get(probe.s.len() - body.s.len()..)
        && {
            probe.s = rest;
            prefixed || probe.lit(" until end of turn")
        }
        && (matches!(what, ObjectSet::One(ObjectRef::This))
            || probe.s.starts_with(". it's still a land"))
    {
        probe.lit(". it's still a land");
        *c = probe;
        let mut add_types = types;
        add_types.push("creature".into());
        let becomes = Effect::Become {
            what: what.clone(),
            base_pt: Some([power, toughness]),
            add_subtypes: subtypes,
            add_types,
            remove_types: Vec::new(),
            permanent: false,
            colors: if colors.is_empty() {
                None
            } else {
                Some(colors.parse().ok()?)
            },
            x_pt,
            all_creature_types: false,
        };
        if keywords.is_empty() {
            return Some(becomes);
        }
        let mut all = vec![becomes];
        all.extend(keywords.into_iter().map(|keyword| Effect::GainKeyword {
            what: what.clone(),
            keyword,
        }));
        return Some(Effect::Seq(all));
    }
    ctx.targets.truncate(mark);
    None
}

/// Phrasings read by rewriting them (outside [`effect_text`] to keep its
/// recursive stack frame small):
/// - "that player may pay {2}. if the player doesn't, you create a treasure
///   token" (Smothering Tithe): the effect unless that player pays (CR 118.12);
/// - "for each land you control, create a treasure token" (Brass's Bounty):
///   "create a treasure token for each land you control".
#[inline(never)]
fn reordered_effect(text: &str, ctx: &mut Ctx) -> Option<Effect> {
    // "~ deals 1 damage to target creature unless that creature's controller
    // has ~ deal 2 damage to them" (Dwarven Scorcher): that player chooses
    // (CR 608.2d); if they do, the first effect doesn't happen.
    if let Some((head, tail)) = text.split_once(" unless ")
        && let Some(rest) = tail
            .strip_prefix("that creature's controller has ~ deal ")
            .or_else(|| tail.strip_prefix("its controller has ~ deal "))
        && let Some(n) = rest
            .strip_suffix(" damage to them")
            .and_then(|n| n.parse::<i64>().ok())
    {
        let mark = ctx.targets.len();
        let effect = effect_text(head, ctx)?;
        if ctx.targets.len() != mark + 1 {
            ctx.targets.truncate(mark);
            return None;
        }
        let who = PlayerRef::ControllerOf(ObjectRef::Target(u8::try_from(mark).ok()?));
        return Some(Effect::IfDoes {
            who: who.clone(),
            action: Box::new(Effect::DealDamage {
                to: Recipient::Player(who),
                amount: Quantity::Fixed(n),
            }),
            then: Box::new(Effect::Seq(Vec::new())),
            otherwise: Some(Box::new(effect)),
        });
    }
    if let Some(rest) = text.strip_prefix("that player may pay ")
        && let Some((cost, then)) = rest
            .split_once(". if the player doesn't, ")
            .or_else(|| rest.split_once(". if they don't, "))
        && let Some(cost) = cost_list(&format!("{{{}", cost.strip_prefix('{')?))
            .filter(|c| c.iter().all(|p| matches!(p, CostPart::Mana(_))))
    {
        let effect = effect_text(then, ctx)?;
        return Some(Effect::Unless {
            payer: PlayerRef::Triggering,
            cost,
            effect: Box::new(effect),
        });
    }
    if let Some(rest) = text.strip_prefix("for each ")
        && let Some((what, eff)) = rest.split_once(", create ")
        && !eff.contains(". ")
        && !what.contains(", ")
    {
        return effect_text(
            &format!("create {} for each {what}", eff.trim_end_matches('.')),
            ctx,
        );
    }
    None
}

/// "Look at the top N cards of your library. Put M of them into your hand
/// and the rest on the bottom of your library in any order" (Stock Up).
/// ". it gains indestructible until end of turn" between the take and the
/// rest (Winota): an effect on the taken card, remembered as "taken".
/// `Some(None)` when there's no such sentence.
fn look_taken_then(c: &mut Cur) -> Option<Option<Effect>> {
    let Some(body) = c.s.strip_prefix(". it ") else {
        return Some(None);
    };
    let end = body.find(". put the rest")?;
    // Parsed about ~, then pointed at the taken card.
    let e = effect_text(&format!("~ {}", &body[..end]), &mut Ctx::default())?;
    let json = serde_json::to_string(&e).ok()?;
    let this = r#"{"one":"this"}"#;
    if json.matches(this).count() != 1 || json.matches("\"this\"").count() != 1 {
        return None;
    }
    let e = serde_json::from_str(&json.replace(this, r#"{"one":{"remembered":"taken"}}"#)).ok()?;
    c.s = &body[end..];
    Some(Some(e))
}

fn look_put_rest(text: &str) -> Option<Effect> {
    let mut c = Cur::new(text);
    // "reveal the top four cards of your library. you may put a permanent
    // card from among them into your hand. put the rest into your
    // graveyard" (Malevolent Rumble; CR 701.20a).
    if c.lit("reveal the top ") {
        let count = Quantity::Fixed(c.number()?);
        if !c.lit(" cards of your library. you may put ") || !(c.lit("a ") || c.lit("an ")) {
            return None;
        }
        let (filter, false) = filter(&mut c)? else {
            return None;
        };
        if !c.lit(" from among them into your hand. put the rest into your graveyard") || !c.done()
        {
            return None;
        }
        return Some(Effect::Seq(vec![
            Effect::Reveal(ObjectSet::TopOfLibrary {
                owner: PlayerRef::You,
                count: count.clone(),
            }),
            Effect::LookAtTop {
                who: PlayerRef::You,
                count,
                take: Some(TakeSpec {
                    filter,
                    up_to: 1,
                    to: Destination::Hand,
                    remember: None,
                    exactly: false,
                }),
                rest: RestOrder::Graveyard,
            },
        ]));
    }
    if !c.lit("look at the top ") {
        return None;
    }
    // "the top x cards" (Heroes' Podium).
    let count = if c.word("x") {
        Quantity::Expr(QuantityExpr::X)
    } else {
        Quantity::Fixed(c.number()?)
    };
    // "you may reveal a creature card from among them and put it into your
    // hand", "you may put a land card from among them onto the battlefield
    // [tapped]"; "put the rest on the bottom of your library in a random
    // order".
    let mut probe = c;
    let reveal = probe.lit(" cards of your library. you may reveal ");
    if (reveal || probe.lit(" cards of your library. you may put "))
        && (probe.lit("a ") || probe.lit("an "))
        && let Some((filter, false)) = filter(&mut probe)
        && probe.lit(" from among them ")
        && let Some(to) = if reveal {
            probe
                .lit("and put it into your hand")
                .then_some(Destination::Hand)
        } else if probe.lit("onto the battlefield tapped and attacking") {
            Some(Destination::BattlefieldAttacking)
        } else if probe.lit("onto the battlefield tapped") {
            Some(Destination::BattlefieldTapped)
        } else if probe.lit("onto the battlefield") {
            Some(Destination::Battlefield)
        } else {
            None
        }
        && let Some(then) = look_taken_then(&mut probe)
        && (probe.lit(". put the rest on the bottom of your library in ")
            || probe.lit(". put the rest of the cards on the bottom of your library in "))
    {
        let rest = if probe.lit("any order") {
            RestOrder::BottomAnyOrder
        } else if probe.lit("a random order") {
            RestOrder::BottomRandom
        } else {
            return None;
        };
        if !probe.done() {
            return None;
        }
        let look = Effect::LookAtTop {
            who: PlayerRef::You,
            count,
            take: Some(TakeSpec {
                filter,
                up_to: 1,
                to,
                remember: then.is_some().then(|| "taken".into()),
                exactly: false,
            }),
            rest,
        };
        return Some(match then {
            Some(then) => Effect::Seq(vec![look, then]),
            None => look,
        });
    }
    // "put any number of land cards from among them onto the battlefield
    // tapped, then shuffle" (Famished Worldsire).
    {
        let mut p = c;
        if p.lit(" cards of your library. put any number of ")
            && let Some((filter, true)) = filter(&mut p)
            && p.lit(" from among them ")
            && let Some(to) = if p.lit("onto the battlefield tapped") {
                Some(Destination::BattlefieldTapped)
            } else if p.lit("onto the battlefield") {
                Some(Destination::Battlefield)
            } else if p.lit("into your hand") {
                Some(Destination::Hand)
            } else {
                None
            }
            && p.lit(", then shuffle")
            && p.done()
        {
            return Some(Effect::LookAtTop {
                who: PlayerRef::You,
                count,
                take: Some(TakeSpec {
                    filter,
                    up_to: u32::MAX,
                    to,
                    remember: None,
                    exactly: false,
                }),
                rest: RestOrder::Shuffle,
            });
        }
    }
    // "look at the top three cards of your library, then put them back in
    // any order" (Halimar Depths; CR 401.4).
    if (c.lit(" cards of your library, then put them back in any order")
        || c.lit(" cards of your library. put them back in any order"))
        && c.done()
    {
        return Some(Effect::LookAtTop {
            who: PlayerRef::You,
            count,
            take: None,
            rest: RestOrder::TopAnyOrder,
        });
    }
    if !c.lit(" cards of your library. put ") {
        return None;
    }
    let m = u32::try_from(c.number()?).ok()?;
    // "put two of them into your hand and the rest into your graveyard"
    // (Strategic Planning).
    if c.lit(" of them into your hand and the rest into your graveyard") && c.done() {
        return Some(Effect::LookAtTop {
            who: PlayerRef::You,
            count,
            take: Some(TakeSpec {
                filter: ObjectFilter::default(),
                up_to: m,
                to: Destination::Hand,
                remember: None,
                exactly: true,
            }),
            rest: RestOrder::Graveyard,
        });
    }
    // "put one of them on top of your library and the rest on the bottom of
    // your library in any order" (Cream of the Crop).
    if (c.lit(" of them on top of your library and the rest on the bottom of your library in ")
        || c.lit(
            " of those cards on top of your library and the rest on the bottom of your library in ",
        ))
        && c.lit("any order")
        && c.done()
    {
        return Some(Effect::LookAtTop {
            who: PlayerRef::You,
            count,
            take: Some(TakeSpec {
                filter: ObjectFilter::default(),
                up_to: m,
                to: Destination::TopOfLibrary,
                remember: None,
                exactly: true,
            }),
            rest: RestOrder::BottomAnyOrder,
        });
    }
    // "put one of them into your hand and the other on the bottom of your
    // library" (Sleight of Hand): one card left, so no order to choose.
    if c.lit(" of them into your hand and the other on the bottom of your library") {
        if count != Quantity::Fixed(i64::from(m) + 1) || !c.done() {
            return None;
        }
        return Some(Effect::LookAtTop {
            who: PlayerRef::You,
            count,
            take: Some(TakeSpec {
                filter: ObjectFilter::default(),
                up_to: m,
                to: Destination::Hand,
                remember: None,
                exactly: true,
            }),
            rest: RestOrder::BottomAnyOrder,
        });
    }
    if !c.lit(" of them into your hand and the rest on the bottom of your library in ") {
        return None;
    }
    let rest = if c.lit("any order") {
        RestOrder::BottomAnyOrder
    } else if c.lit("a random order") {
        RestOrder::BottomRandom
    } else {
        return None;
    };
    c.done().then_some(Effect::LookAtTop {
        who: PlayerRef::You,
        count,
        take: Some(TakeSpec {
            filter: ObjectFilter::default(),
            up_to: m,
            to: Destination::Hand,
            remember: None,
            exactly: true,
        }),
        rest,
    })
}

fn clause_with_and(clause: &str, ctx: &mut Ctx) -> Option<Effect> {
    // "at the beginning of the next end step, sacrifice it" (CR 603.7a).
    if let Some(rest) = clause.strip_prefix("at the beginning of the next end step, ") {
        let e = clause_with_and(rest, ctx)?;
        return Some(Effect::Delayed {
            at: Trigger::BeginningOf {
                step: StepName::End,
                whose: PlayerRel::Any,
            },
            effect: Box::new(e),
            about: None,
        });
    }
    // "draw a card at the beginning of the next turn's upkeep": a delayed
    // triggered ability (CR 603.7a).
    for (suffix, step) in [
        (
            " at the beginning of the next turn's upkeep",
            StepName::Upkeep,
        ),
        (" at the beginning of the next end step", StepName::End),
    ] {
        if let Some(head) = clause.strip_suffix(suffix) {
            let e = clause_with_and(head, ctx)?;
            return Some(Effect::Delayed {
                at: Trigger::BeginningOf {
                    step,
                    whose: PlayerRel::Any,
                },
                effect: Box::new(e),
                about: None,
            });
        }
    }
    let mut c = Cur::new(clause);
    if let Some(e) = clause_full(&mut c, ctx) {
        return Some(e);
    }
    // "you draw two cards and lose 2 life": split once on " and " with the subject carried over.
    let (a, b) = clause.split_once(" and ")?;
    let first = clause_full(&mut Cur::new(a), ctx)?;
    let subject = if a.starts_with("you ") {
        "you "
    } else if a.starts_with("~ gets ") && b.starts_with("deals ") {
        "~ "
    } else {
        ""
    };
    let second = clause_full(&mut Cur::new(&format!("{subject}{b}")), ctx)?;
    Some(Effect::Seq(vec![first, second]))
}

fn clause_full(c: &mut Cur, ctx: &mut Ctx) -> Option<Effect> {
    // "… and you untap all lands you control": "you" before an imperative.
    if let Some(rest) = c.s.strip_prefix("you ")
        && [
            "untap ",
            "tap ",
            "sacrifice ",
            "exile ",
            "return ",
            "create ",
            "put ",
            "search ",
            "scry ",
            "surveil ",
            "mill ",
            "destroy ",
            "amass ",
        ]
        .iter()
        .any(|v| rest.starts_with(v))
    {
        c.s = rest;
    }
    let mark = ctx.targets.len();
    let mut probe = *c;
    match clause(&mut probe, ctx) {
        Some(e) if probe.done() => {
            *c = probe;
            Some(e)
        }
        // A failed parse leaves no target slots behind.
        _ => {
            ctx.targets.truncate(mark);
            None
        }
    }
}

fn clause(c: &mut Cur, ctx: &mut Ctx) -> Option<Effect> {
    if let Some(e) = counter_or_counter(c, ctx) {
        return Some(e);
    }
    // CR 701.54a.
    if c.s == "the ring tempts you" {
        c.s = "";
        return Some(Effect::RingTemptsYou);
    }
    // "[effect] at end of combat" (CR 511.2): a delayed trigger.
    if let Some(head) = c.s.strip_suffix(" at end of combat") {
        // "whenever ~ attacks or blocks, remove a +1/+1 counter from it at
        // end of combat" (Clockwork Beetle): "it" is ~.
        let mut p = Cur::new(head);
        if p.lit("remove a ")
            && let Some(counter) = counter_kind(&mut p)
            && (p.s == " counter from ~"
                || (p.s == " counter from it"
                    && ctx.trigger
                    && !ctx.about_other
                    && !ctx.attached_it))
        {
            c.s = "";
            return Some(Effect::Delayed {
                at: Trigger::BeginningOf {
                    step: StepName::EndOfCombat,
                    whose: PlayerRel::Any,
                },
                effect: Box::new(Effect::RemoveCounters {
                    what: ObjectSet::One(ObjectRef::This),
                    counter,
                    amount: Quantity::Fixed(1),
                }),
                about: None,
            });
        }
        let mut p = Cur::new(head);
        if let Some(e) = clause(&mut p, ctx)
            && p.done()
        {
            c.s = "";
            return Some(Effect::Delayed {
                at: Trigger::BeginningOf {
                    step: StepName::EndOfCombat,
                    whose: PlayerRel::Any,
                },
                effect: Box::new(e),
                about: None,
            });
        }
    }
    // "convert ~" / "convert it" (CR 701.28a).
    if c.s == "convert ~" || c.s == "convert it" {
        c.s = "";
        return Some(Effect::Convert(ObjectSet::One(ObjectRef::This)));
    }
    // "that token attacks this combat if able" (Howlsquad Heavy; CR 508.1d).
    for tail in [
        " attacks this combat if able",
        " attack this combat if able",
    ] {
        if let Some(head) = c.s.strip_suffix(tail) {
            let mut p = Cur::new(head);
            if let Some(what) = objects(&mut p, ctx)
                && p.done()
            {
                c.s = "";
                return Some(Effect::AttackThisCombatIfAble(what));
            }
        }
    }
    // "you may cast a spell with mana value 5 or less from your hand without
    // paying its mana cost" (Rishkar's Expertise; CR 118.9).
    if let Some(rest) = c.s.strip_prefix("you may cast ")
        && let Some(body) = rest.strip_suffix(" from your hand without paying its mana cost")
    {
        let body = body.replacen(" spell", " card", 1);
        let mut p = Cur::new(&body);
        p.number()?;
        p.lit(" ");
        if let Some((f, false)) = filter(&mut p)
            && p.done()
            && f.zone.is_none()
        {
            c.s = "";
            return Some(Effect::May(Box::new(Effect::Cast {
                what: ObjectSet::ChosenFrom {
                    who: PlayerRef::You,
                    zone: ZoneName::Hand,
                    filter: f,
                    count: Quantity::Fixed(1),
                },
                without_paying: true,
            })));
        }
    }
    // "~ gains all activated abilities of target creature until end of turn".
    let mark = ctx.targets.len();
    let mut probe = *c;
    if probe.lit("~ gains all activated abilities of ")
        && let Some(t) = target(&mut probe, ctx)
        && probe.lit(" until end of turn")
    {
        *c = probe;
        return Some(Effect::GainActivatedAbilitiesOf {
            what: ObjectSet::One(ObjectRef::This),
            from: ObjectRef::Target(t),
        });
    }
    ctx.targets.truncate(mark);
    // "~ connives" (CR 701.50a); "when ~ enters, it connives".
    if c.lit("~ connives") || (ctx.targets.is_empty() && !ctx.about_other && c.lit("it connives")) {
        return Some(crate::ir::connive(ObjectRef::This));
    }
    if c.lit("note the type of mana spent to pay this activation cost") {
        return Some(Effect::NoteManaSpent("noted".into()));
    }
    // A permission, not an optional action (Explore; CR 305.2).
    if c.lit("you may play an additional land this turn") {
        return Some(Effect::PlayerRule {
            who: PlayerRef::You,
            rule: PlayerRuleKind::AdditionalLands(1),
            until_end_of_turn: true,
            for_rest_of_game: false,
        });
    }
    if c.lit("you may ") {
        // "you may have it deal 2 damage to target creature", "you may have
        // target creature get -1/-1 until end of turn": the clause with its
        // verb inflected.
        if let Some(rest) = c.s.strip_prefix("have ")
            && let Some(text) = inflect_first_verb(rest)
        {
            let mut t = Cur::new(&text);
            let e = clause(&mut t, ctx)?;
            if !c.s.ends_with(t.s) {
                return None;
            }
            c.s = &c.s[c.s.len() - t.s.len()..];
            return Some(Effect::May(Box::new(e)));
        }
        // "you may untap it and remove it from combat": both parts are
        // optional together.
        let mark = ctx.targets.len();
        let mut probe = *c;
        let whole = clause(&mut probe, ctx).is_some() && probe.done();
        ctx.targets.truncate(mark);
        if !whole
            && c.s.contains(" and ")
            && let Some(e @ Effect::Seq(_)) = clause_with_and(c.s, ctx)
        {
            c.s = &c.s[c.s.len()..];
            return Some(Effect::May(Box::new(e)));
        }
        ctx.targets.truncate(mark);
        return clause(c, ctx).map(|e| Effect::May(Box::new(e)));
    }
    // "[you may] gain 2 life" (the subject is the "you" before "may").
    let mut probe = *c;
    if (probe.lit("gain ") || probe.lit("lose "))
        && let Some(amount) = x_or_number(&mut probe)
        && probe.lit(" life")
    {
        let gain = c.s.starts_with("gain ");
        *c = probe;
        return Some(if gain {
            Effect::GainLife {
                who: PlayerRef::You,
                amount,
            }
        } else {
            Effect::LoseLife {
                who: PlayerRef::You,
                amount,
            }
        });
    }
    // "put target creature card from a graveyard onto the battlefield under
    // your control" (CR 110.2a).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if probe.lit("put ")
        && let Some(what) = objects(&mut probe, ctx)
        && probe.lit(" onto the battlefield under your control")
    {
        let from_graveyard = matches!(&what, ObjectSet::One(ObjectRef::Target(i))
        if matches!(ctx.targets.get(usize::from(*i)).map(|s| &s.what),
            Some(TargetKind::Object(f)) if f.zone == Some(ZoneName::Graveyard)));
        if from_graveyard {
            *c = probe;
            return Some(Effect::Move {
                what,
                to: Destination::Battlefield,
                under_owners: false,
            });
        }
    }
    ctx.targets.truncate(mark);
    // "put a creature card from your hand onto the battlefield" (Elvish
    // Piper); "… with mana value equal to [amount] from your hand …" (Aether
    // Vial, worked out as it resolves).
    let mut probe = *c;
    if probe.lit("put ")
        && (probe.lit("a ") || probe.lit("an "))
        && let Some((mut f, false)) = filter(&mut probe)
        && (!probe.lit(" with mana value equal to ") || {
            f.mana_value_is = equal_qty(&mut probe, ctx).map(Box::new);
            f.mana_value_is.is_some()
        })
        && probe.lit(" from your hand onto the battlefield")
    {
        let to = if probe.lit(" tapped") {
            Destination::BattlefieldTapped
        } else {
            Destination::Battlefield
        };
        *c = probe;
        return Some(Effect::Move {
            what: ObjectSet::ChosenFrom {
                who: PlayerRef::You,
                zone: ZoneName::Hand,
                filter: f,
                count: Quantity::Fixed(1),
            },
            to,
            under_owners: false,
        });
    }
    // "return a land card from your graveyard to the battlefield tapped"
    // (Blossoming Tortoise): not a target, chosen as it resolves (CR 608.2d).
    let mut probe = *c;
    if probe.lit("return ")
        && (probe.lit("a ") || probe.lit("an "))
        && let Some((f, false)) = filter(&mut probe)
        && f.zone.is_none()
        && probe.lit(" from your graveyard to ")
    {
        let to = if probe.lit("the battlefield tapped") {
            Some(Destination::BattlefieldTapped)
        } else if probe.lit("the battlefield") {
            Some(Destination::Battlefield)
        } else if probe.lit("your hand") {
            Some(Destination::Hand)
        } else {
            None
        };
        if let Some(to) = to {
            *c = probe;
            return Some(Effect::Move {
                what: ObjectSet::ChosenFrom {
                    who: PlayerRef::You,
                    zone: ZoneName::Graveyard,
                    filter: f,
                    count: Quantity::Fixed(1),
                },
                to,
                under_owners: false,
            });
        }
    }
    // "return all nontoken creatures to their owners' hands" (CR 400.7).
    // "return all nonland permanents target player controls to their
    // owner's hand" (River's Rebuke).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if probe.lit("return all ")
        && let Some((f, true)) = filter(&mut probe)
        && f.zone.is_none()
    {
        let who = controlled_by(&mut probe, ctx, &f);
        if probe.lit(" to their owners' hands") || probe.lit(" to their owner's hand") {
            *c = probe;
            return Some(Effect::Move {
                what: match who {
                    Some(who) => ObjectSet::ControlledBy { who, filter: f },
                    None => ObjectSet::All(f),
                },
                to: Destination::Hand,
                under_owners: false,
            });
        }
        ctx.targets.truncate(mark);
    }
    // "return the exiled card to the battlefield under its owner's control".
    let mark = ctx.targets.len();
    let mut probe = *c;
    if probe.lit("return ")
        && let Some(what) = objects(&mut probe, ctx)
        && probe.lit(" to the battlefield under ")
        && (probe.lit("its owner's control")
            || probe.lit("their owner's control")
            || probe.lit("their owners' control"))
    {
        // "whenever a creature dies, return it": the card it became in the
        // graveyard (CR 400.7e).
        let what = match what {
            ObjectSet::One(ObjectRef::Triggering) if ctx.trigger => {
                ObjectSet::One(ObjectRef::Remembered("became".into()))
            }
            w => w,
        };
        // "… with a flying counter on it" (Luminous Broodmoth; CR 122.6).
        let mut with = probe;
        if with.lit(" with ") {
            let amount = if with.lit("a ") || with.lit("an ") {
                Some(1)
            } else {
                with.number()
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|_| with.lit(" "))
            };
            if let Some(amount) = amount
                && let Some(counter) = counter_kind(&mut with)
                && with.lit(if amount == 1 {
                    " counter on it"
                } else {
                    " counters on it"
                })
            {
                *c = with;
                return Some(Effect::MoveWithCounters {
                    what,
                    to: Destination::Battlefield,
                    under_owners: true,
                    counter,
                    amount: Quantity::Fixed(i64::from(amount)),
                });
            }
        }
        *c = probe;
        return Some(Effect::Move {
            what,
            to: Destination::Battlefield,
            under_owners: true,
        });
    }
    ctx.targets.truncate(mark);
    // "when enchanted creature dies, return that card to the battlefield
    // under your control" (False Demise): the card it became (CR 400.7).
    if ctx.trigger
        && ctx.about_other
        && ctx.targets.is_empty()
        && c.lit("return that card to the battlefield under your control")
    {
        return Some(Effect::Move {
            what: ObjectSet::One(ObjectRef::Remembered("became".into())),
            to: Destination::Battlefield,
            under_owners: false,
        });
    }
    // "when enchanted creature dies, return that card to its owner's hand"
    // (Demonic Vigor): the card it became (CR 400.7).
    if ctx.trigger
        && ctx.about_other
        && ctx.targets.is_empty()
        && c.lit("return that card to its owner's hand")
    {
        return Some(Effect::Move {
            what: ObjectSet::One(ObjectRef::Remembered("became".into())),
            to: Destination::Hand,
            under_owners: false,
        });
    }
    // "each player returns all black and all red creature cards from their
    // graveyard to the battlefield" (Balthor): one move of every such card
    // in every graveyard, each under its owner's control (CR 101.4).
    if let Some(rest) = c.s.strip_prefix("each player returns all ")
        && let Some(i) = rest.find(" from their graveyard to the battlefield")
    {
        let phrase = rest[..i].replace(" and all ", " or ");
        let mut fc = Cur::new(&phrase);
        if let Some((mut f, true)) = filter(&mut fc)
            && fc.s.is_empty()
        {
            f.zone = Some(ZoneName::Graveyard);
            c.s = &rest[i + " from their graveyard to the battlefield".len()..];
            return Some(Effect::Move {
                what: ObjectSet::All(f),
                to: Destination::Battlefield,
                under_owners: true,
            });
        }
    }
    // "each player puts a creature card from their graveyard onto the
    // battlefield" (Exhume): each player in turn order chooses one of their
    // own cards (CR 101.4), which enters under their control.
    let mut probe = *c;
    if probe.lit("each player puts ")
        && (probe.lit("a ") || probe.lit("an "))
        && let Some((f, false)) = filter(&mut probe)
        && f.zone.is_none()
        && probe.lit(" from their graveyard onto the battlefield")
    {
        *c = probe;
        return Some(Effect::ForEachPlayer {
            players: PlayerRel::Any,
            effect: Box::new(Effect::Move {
                what: ObjectSet::ChosenFrom {
                    who: PlayerRef::Each,
                    zone: ZoneName::Graveyard,
                    filter: f,
                    count: Quantity::Fixed(1),
                },
                to: Destination::Battlefield,
                under_owners: true,
            }),
        });
    }
    // "put all creature cards from all graveyards onto the battlefield under
    // your control" (Rise of the Dark Realms), "… under their owners'
    // control" (Living Death's kin).
    let mut probe = *c;
    if (probe.lit("return all ") || probe.lit("put all "))
        && let Some((mut f, true)) = filter(&mut probe)
        && probe.lit(" from all graveyards ")
        && (probe.lit("to the battlefield under ") || probe.lit("onto the battlefield under "))
        && let Some(under_owners) = if probe.lit("your control") {
            Some(false)
        } else if probe.lit("their owners' control") {
            Some(true)
        } else {
            None
        }
    {
        f.zone = Some(ZoneName::Graveyard);
        *c = probe;
        return Some(Effect::Move {
            what: ObjectSet::All(f),
            to: Destination::Battlefield,
            under_owners,
        });
    }
    // "return all land cards from your graveyard to the battlefield [tapped]".
    let mut probe = *c;
    if probe.lit("return all ")
        && let Some((mut f, true)) = filter(&mut probe)
        && let Some(hand) = if probe.lit(" from your graveyard to the battlefield") {
            Some(false)
        } else if probe.lit(" from your graveyard to your hand") {
            Some(true)
        } else {
            None
        }
    {
        let to = if hand {
            Destination::Hand
        } else if probe.lit(" tapped") {
            Destination::BattlefieldTapped
        } else {
            Destination::Battlefield
        };
        f.zone = Some(ZoneName::Graveyard);
        f.owner = PlayerRel::You;
        *c = probe;
        return Some(Effect::Move {
            what: ObjectSet::All(f),
            to,
            under_owners: false,
        });
    }
    // "put target card from your graveyard on the bottom of your library",
    // "… on top of your library" (Academy Ruins).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if probe.lit("put ")
        && let Some(what) = objects(&mut probe, ctx)
        && let Some(to) = if probe.lit(" on the bottom of your library")
            || probe.lit(" on the bottom of its owner's library")
        {
            // A card goes to its owner's library (CR 400.3).
            Some(Destination::BottomOfLibrary)
        } else if probe.lit(" on top of your library")
            || probe.lit(" on top of its owner's library")
        {
            Some(Destination::TopOfLibrary)
        } else {
            None
        }
    {
        *c = probe;
        return Some(Effect::Move {
            what,
            to,
            under_owners: false,
        });
    }
    ctx.targets.truncate(mark);
    // "the owner of target nonland permanent puts it on their choice of the
    // top or bottom of their library" (Moonsnare Prototype; CR 401.4): the
    // owner chooses the bottom, or else it goes on top.
    let mark = ctx.targets.len();
    let mut probe = *c;
    let slot = if probe.lit("the owner of ")
        && let Some(ObjectSet::One(ObjectRef::Target(t))) = objects(&mut probe, ctx)
        && probe.lit(" puts it on their choice of the top or bottom of their library")
    {
        Some(t)
    } else {
        // "target creature's owner puts it on …" (Misleading Motes).
        ctx.targets.truncate(mark);
        probe = *c;
        target(&mut probe, ctx).filter(|_| {
            probe.lit("'s owner puts it on their choice of the top or bottom of their library")
        })
    };
    if let Some(t) = slot {
        let what = ObjectSet::One(ObjectRef::Target(t));
        *c = probe;
        let to = |to| Effect::Move {
            what: what.clone(),
            to,
            under_owners: false,
        };
        return Some(Effect::IfDoes {
            who: PlayerRef::OwnerOf(ObjectRef::Target(t)),
            action: Box::new(to(Destination::BottomOfLibrary)),
            then: Box::new(Effect::Seq(Vec::new())),
            otherwise: Some(Box::new(to(Destination::TopOfLibrary))),
        });
    }
    ctx.targets.truncate(mark);
    // "target player shuffles their graveyard into their library" (Feldon's
    // Cane), "shuffle your graveyard into your library" (CR 701.24a).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if ctx.trigger
        && !ctx.about_other
        && ctx.targets.is_empty()
        && probe.lit("shuffle it into its owner's library")
    {
        *c = probe;
        return Some(crate::ir::shuffle_this_into_library());
    }
    let who = if probe.lit("shuffle your graveyard into your library") {
        Some(PlayerRef::You)
    } else if probe.lit("its owner shuffles their graveyard into their library") {
        // Emrakul, the Aeons Torn: the card's owner, wherever it went.
        Some(PlayerRef::OwnerOf(ObjectRef::This))
    } else if let Some(p @ PlayerRef::Target(_)) = player(&mut probe, ctx)
        && probe.lit(" shuffles their graveyard into their library")
    {
        Some(p)
    } else {
        None
    };
    if let Some(who) = who {
        *c = probe;
        return Some(crate::ir::shuffle_graveyard_into_library(who));
    }
    ctx.targets.truncate(mark);
    // "target player exiles a card from their graveyard" (Scrabbling Claws;
    // CR 608.2d: that player chooses the card).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if let Some(p @ PlayerRef::Target(_)) = player(&mut probe, ctx)
        && (probe.lit(" exiles a card from their graveyard")
            || probe.s == " exiles a card from their hand"
            || probe.s.starts_with(" exiles a card from their hand."))
    {
        // "target opponent exiles a card from their hand" (Skullcap Snail).
        let zone = if probe.lit(" exiles a card from their hand") {
            ZoneName::Hand
        } else {
            ZoneName::Graveyard
        };
        *c = probe;
        return Some(Effect::Exile {
            what: ObjectSet::ChosenFrom {
                who: p,
                zone,
                filter: ObjectFilter::default(),
                count: Quantity::Fixed(1),
            },
            face_down: false,
            remember: None,
        });
    }
    ctx.targets.truncate(mark);
    // "shuffle up to three target cards from your graveyard into your
    // library" (Memory's Journey; CR 701.24a).
    let mut probe = *c;
    if probe.lit("shuffle ")
        && let Some(what @ ObjectSet::One(ObjectRef::Target(_))) = objects(&mut probe, ctx)
        && ctx.targets.len() == mark + 1
        && matches!(&ctx.targets[mark].what,
            TargetKind::Object(f) if f.zone == Some(ZoneName::Graveyard))
        && probe.lit(" into your library")
    {
        *c = probe;
        return Some(Effect::Seq(vec![
            Effect::Move {
                what,
                to: Destination::TopOfLibrary,
                under_owners: false,
            },
            Effect::Shuffle(PlayerRef::You),
        ]));
    }
    ctx.targets.truncate(mark);
    // "target player shuffles up to three target cards from their graveyard
    // into their library" (Memory's Journey's own wording; CR 701.24a).
    // The cards are in that player's graveyard: owned by slot N's player.
    let mut probe = *c;
    if let Some(p @ PlayerRef::Target(_)) = player(&mut probe, ctx)
        && ctx.targets.len() == mark + 1
        && probe.lit(" shuffles ")
        && let Some(i) = probe.s.find(" from their graveyard into their library")
        && let cards = format!("{} from your graveyard", &probe.s[..i])
        && let mut inner = Cur::new(&cards)
        && let Some(what @ ObjectSet::One(ObjectRef::Target(_))) = objects(&mut inner, ctx)
        && inner.s.is_empty()
        && ctx.targets.len() == mark + 2
        && let TargetKind::Object(f) = &mut ctx.targets[mark + 1].what
        && f.zone == Some(ZoneName::Graveyard)
        && (f.owner == PlayerRel::You || f.controller == PlayerRel::You)
    {
        f.owner = PlayerRel::Any;
        f.controller = PlayerRel::Any;
        f.owner_controls_target = u8::try_from(mark).ok();
        probe.s = &probe.s[i + " from their graveyard into their library".len()..];
        *c = probe;
        return Some(Effect::Seq(vec![
            Effect::Move {
                what,
                to: Destination::TopOfLibrary,
                under_owners: true,
            },
            Effect::Shuffle(p),
        ]));
    }
    ctx.targets.truncate(mark);
    // "put target creature on top of its owner's library" (CR 401.4).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if probe.lit("put ")
        && let Some(what) = objects(&mut probe, ctx)
        && probe.lit(" on top of its owner's library")
    {
        *c = probe;
        return Some(Effect::Move {
            what,
            to: Destination::TopOfLibrary,
            under_owners: false,
        });
    }
    ctx.targets.truncate(mark);
    // "put target creature into its owner's library second from the top"
    // (Chronostutter; CR 401.7).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if probe.lit("put ")
        && let Some(what) = objects(&mut probe, ctx)
        && probe.lit(" into its owner's library second from the top")
    {
        *c = probe;
        return Some(Effect::Move {
            what,
            to: Destination::SecondFromTop,
            under_owners: false,
        });
    }
    ctx.targets.truncate(mark);
    // "~ deals x damage divided as you choose among any number of target
    // creatures" (Fire Covenant): the division is chosen as it's cast, at
    // least 1 to each target, so there are at most that many (CR 601.2d).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if probe.lit("~ deals ")
        && let Some(amount) = if probe.word("x") {
            Some(Quantity::Expr(QuantityExpr::X))
        } else {
            probe.number().map(Quantity::Fixed)
        }
        && probe.lit(" damage divided as you choose among any number of target ")
        && let Some((f, true)) = filter(&mut probe)
        && f.zone.is_none()
        && probe.done()
    {
        *c = probe;
        let slot = ctx.add(TargetSpec {
            what: TargetKind::Object(f),
            up_to: Some(u32::MAX),
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        });
        return Some(Effect::DealDividedDamage {
            slot,
            amount,
            most: None,
        });
    }
    ctx.targets.truncate(mark);
    // "whenever ~ deals combat damage to an opponent, it deals that much
    // damage to each other opponent" (Grenzo's Ruffians; CR 120.3).
    let mut probe = *c;
    if ctx.trigger
        && ctx.targets.is_empty()
        && (probe.lit("it deals that much damage to each other opponent")
            || probe.lit("~ deals that much damage to each other opponent"))
    {
        *c = probe;
        return Some(damage_each_other_opponent());
    }
    // "whenever a creature you control attacks, that creature deals 1 damage
    // to each opponent" (Ingris): the attacker is the source (CR 120.2b).
    let mut probe = *c;
    if ctx.trigger
        && probe.lit("that creature deals ")
        && let Some(n) = probe.number()
        && probe.lit(" damage to each opponent")
    {
        *c = probe;
        return Some(Effect::ForEachPlayer {
            players: PlayerRel::Opponent,
            effect: Box::new(Effect::DealDamageFrom {
                from: ObjectRef::Triggering,
                to: Recipient::Player(PlayerRef::Each),
                amount: Quantity::Fixed(n),
            }),
        });
    }
    // "target creature can't block ~ this turn" (Spin Engine; CR 509.1b).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if let Some(blockers) = objects(&mut probe, ctx) {
        if probe.lit(" can't block ~ this turn") {
            *c = probe;
            return Some(Effect::CantBlockThisTurn {
                blockers,
                attacker: ObjectRef::This,
            });
        }
        // "target creature attacks this turn if able" (Into the Fray; CR 508.1d).
        if probe.lit(" attacks this turn if able") || probe.lit(" attack this turn if able") {
            *c = probe;
            return Some(Effect::AttackThisTurnIfAble(blockers));
        }
        // "… block ~ this combat if able" (provoke; CR 702.39a).
        if probe.lit(" blocks ~ this combat if able") {
            *c = probe;
            return Some(Effect::BlocksThisCombatIfAble {
                blockers,
                attacker: ObjectRef::This,
            });
        }
        // "target creature blocks ~ this turn if able" (CR 509.1c).
        if probe.lit(" blocks ~ this turn if able") {
            *c = probe;
            return Some(Effect::BlocksThisTurnIfAble {
                blockers,
                attacker: ObjectRef::This,
            });
        }
    }
    ctx.targets.truncate(mark);
    // "whenever equipped creature is dealt damage, it deals that much damage
    // to any target" (Blazing Sunsteel): the triggering creature is the
    // source (CR 120.3).
    if ctx.trigger
        && ctx.about_other
        && ctx.targets.is_empty()
        && let Some(rest) = c.s.strip_prefix("it deals that much damage to ")
    {
        let text = format!("~ deals that much damage to {rest}");
        let mut inner = Cur::new(&text);
        if let Some(Effect::DealDamage { to, amount }) = clause(&mut inner, ctx) {
            let used = text.len() - inner.s.len() - "~ deals that much damage to ".len();
            c.s = &rest[used..];
            return Some(Effect::DealDamageFrom {
                from: ObjectRef::Triggering,
                to,
                amount,
            });
        }
        return None;
    }
    if c.lit("~ deals ") || (ctx.targets.is_empty() && c.lit("it deals ")) {
        // "~ deals damage to target creature equal to the number of lands
        // you control" (Rumbling Rockslide; CR 120.3).
        let mut late = *c;
        if late.lit("damage to ") {
            let mark = ctx.targets.len();
            if let Some(t) = target(&mut late, ctx)
                && late.lit(" equal to ")
                && let Some(q) = equal_qty(&mut late, ctx)
            {
                *c = late;
                return Some(Effect::DealDamage {
                    to: Recipient::Target(t),
                    amount: q,
                });
            }
            ctx.targets.truncate(mark);
        }
        let amount = if c.lit("damage equal to ") {
            let q = equal_qty(c, ctx)?;
            if !c.lit(" to ") {
                return None;
            }
            q
        } else {
            // "~ deals X damage" (CR 107.3).
            let q = if c.word("x") {
                Quantity::Expr(QuantityExpr::X)
            } else if ctx.trigger && c.lit("that much") {
                // "whenever ~ is dealt damage, it deals that much damage"
                // (Brash Taunter): the triggering amount.
                Quantity::Expr(QuantityExpr::TriggeringAmount)
            } else {
                Quantity::Fixed(c.number()?)
            };
            // "~ deals 8 damage divided as you choose among any number of
            // target creatures and/or planeswalkers" (CR 601.2d).
            if let Quantity::Fixed(n) = q
                && c.lit(" damage divided as you choose among any number of ")
            {
                return divided_damage(c, ctx, n, n);
            }
            // "… among one or two targets" (Fire // Ice), "… among one, two,
            // or three targets" (Arc Lightning): at most that many targets.
            if let Quantity::Fixed(n) = q {
                let most = if c.lit(" damage divided as you choose among one or two ") {
                    Some(2)
                } else if c.lit(" damage divided as you choose among one, two, or three ") {
                    Some(3)
                } else {
                    None
                };
                if let Some(most) = most {
                    let mut e = divided_damage(c, ctx, n, most.min(n))?;
                    if let Effect::DealDividedDamage { most: m, .. } = &mut e {
                        *m = u32::try_from(most).ok();
                    }
                    return Some(e);
                }
            }
            if !c.lit(" damage to ") {
                return None;
            }
            q
        };
        if c.lit("each creature without flying") {
            return Some(Effect::DealDamage {
                to: Recipient::Each(ObjectFilter {
                    types: vec!["creature".into()],
                    without_keyword: vec![Keyword::Flying],
                    ..ObjectFilter::default()
                }),
                amount: amount.clone(),
            });
        }
        // "~ deals 1 damage to each creature and each player"; "… each
        // creature with flying and each player" (Hurricane; CR 120.3).
        let flying = c.lit("each creature with flying and each player");
        if flying || c.lit("each creature and each player") {
            return Some(Effect::Seq(vec![
                Effect::DealDamage {
                    to: Recipient::Each(ObjectFilter {
                        types: vec!["creature".into()],
                        with_keyword: if flying {
                            vec![Keyword::Flying]
                        } else {
                            Vec::new()
                        },
                        ..ObjectFilter::default()
                    }),
                    amount: amount.clone(),
                },
                Effect::ForEachPlayer {
                    players: PlayerRel::Any,
                    effect: Box::new(Effect::DealDamage {
                        to: Recipient::Player(PlayerRef::Each),
                        amount: amount.clone(),
                    }),
                },
            ]));
        }
        // "~ deals 1 damage to each opponent and each creature and
        // planeswalker they control" (End the Festivities; CR 120.2b).
        if c.lit("each opponent and each creature and planeswalker they control") {
            return Some(Effect::Seq(vec![
                Effect::ForEachPlayer {
                    players: PlayerRel::Opponent,
                    effect: Box::new(Effect::DealDamage {
                        to: Recipient::Player(PlayerRef::Each),
                        amount: amount.clone(),
                    }),
                },
                Effect::DealDamage {
                    to: Recipient::Each(ObjectFilter {
                        types: vec!["creature".into(), "planeswalker".into()],
                        controller: PlayerRel::Opponent,
                        ..ObjectFilter::default()
                    }),
                    amount,
                },
            ]));
        }
        if c.lit("each opponent") {
            return Some(Effect::ForEachPlayer {
                players: PlayerRel::Opponent,
                effect: Box::new(Effect::DealDamage {
                    to: Recipient::Player(PlayerRef::Each),
                    amount: amount.clone(),
                }),
            });
        }
        // "~ deals 3 damage to each creature [you don't control]".
        let mut each = *c;
        if each.lit("each ")
            && let Some((f, false)) = filter(&mut each)
            && f.zone.is_none()
            && !f.this
            && !f.attached
        {
            *c = each;
            // "each creature target player controls" (Ashling's Command).
            if let Some(who) = controlled_by(c, ctx, &f) {
                return Some(Effect::DealDamage {
                    to: Recipient::Set(ObjectSet::ControlledBy { who, filter: f }),
                    amount,
                });
            }
            return Some(Effect::DealDamage {
                to: Recipient::Each(f),
                amount,
            });
        }
        if c.lit("you") {
            return Some(Effect::DealDamage {
                to: Recipient::Player(PlayerRef::You),
                amount: amount.clone(),
            });
        }
        // "at the beginning of each player's upkeep, ~ deals 1 damage to
        // that player" (the triggering player).
        if ctx.trigger && (c.lit("that player") || c.word("them")) {
            return Some(Effect::DealDamage {
                to: Recipient::Player(PlayerRef::Triggering),
                amount: amount.clone(),
            });
        }
        // "~ deals 1 damage to that creature" (the triggering creature).
        if ctx.trigger
            && ctx.targets.is_empty()
            && !c.s.starts_with("that creature's")
            && (c.lit("that creature") || c.lit("that permanent"))
        {
            return Some(Effect::DealDamage {
                to: Recipient::Object(ObjectRef::Triggering),
                amount: amount.clone(),
            });
        }
        // "destroy target land. ~ deals 2 damage to that land's controller"
        // (Melt Terrain).
        let mut probe = *c;
        if probe.s.starts_with("that ")
            && let Some(who @ PlayerRef::ControllerOf(ObjectRef::Target(_))) =
                player(&mut probe, ctx)
        {
            *c = probe;
            return Some(Effect::DealDamage {
                to: Recipient::Player(who),
                amount: amount.clone(),
            });
        }
        // "destroy target creature. ~ deals 2 damage to that creature's
        // controller" (Consign to the Pit): the target's controller.
        if !ctx.trigger
            && let Some(last) = ctx.targets.len().checked_sub(1)
            && c.lit("that creature's controller")
        {
            return Some(Effect::DealDamage {
                to: Recipient::Player(PlayerRef::ControllerOf(ObjectRef::Target(
                    u8::try_from(last).ok()?,
                ))),
                amount: amount.clone(),
            });
        }
        // "whenever enchanted creature becomes tapped, ~ deals 2 damage to
        // that creature's controller" (Insolence): the triggering creature's.
        if ctx.trigger
            && ctx.about_other
            && ctx.targets.is_empty()
            && c.lit("that creature's controller")
        {
            return Some(Effect::DealDamage {
                to: Recipient::Player(PlayerRef::ControllerOf(ObjectRef::Triggering)),
                amount: amount.clone(),
            });
        }
        let t = target(c, ctx)?;
        let first = Effect::DealDamage {
            to: Recipient::Target(t),
            amount: amount.clone(),
        };
        // "~ deals 2 damage to target creature and 2 damage to target
        // player or planeswalker" (Injury): two targets (CR 601.2c).
        let mut more = *c;
        if more.lit(" and ")
            && let Some(m) = more.number()
            && more.lit(" damage to ")
        {
            let mark = ctx.targets.len();
            // "~ deals 4 damage to target creature and 2 damage to that
            // creature's controller" (Chandra's Outrage).
            if more.lit("that creature's controller") {
                *c = more;
                return Some(Effect::Seq(vec![
                    first,
                    Effect::DealDamage {
                        to: Recipient::Player(PlayerRef::ControllerOf(ObjectRef::Target(t))),
                        amount: Quantity::Fixed(m),
                    },
                ]));
            }
            // "~ deals 2 damage to any target and 1 damage to any other
            // target" (Arc Trail): a second target, not the first one
            // (CR 115.3).
            if more.lit("any other target")
                && matches!(
                    ctx.targets.get(usize::from(t)).map(|s| &s.what),
                    Some(TargetKind::Any)
                )
            {
                let t2 = ctx.add(TargetSpec {
                    what: TargetKind::Any,
                    up_to: None,
                    when: None,
                    different_from: Some(t),
                    same_zone: false,
                    distinct_mana_values: false,
                    count_x: false,
                    at_least: None,
                });
                *c = more;
                return Some(Effect::Seq(vec![
                    first,
                    Effect::DealDamage {
                        to: Recipient::Target(t2),
                        amount: Quantity::Fixed(m),
                    },
                ]));
            }
            if let Some(t2) = target(&mut more, ctx) {
                *c = more;
                return Some(Effect::Seq(vec![
                    first,
                    Effect::DealDamage {
                        to: Recipient::Target(t2),
                        amount: Quantity::Fixed(m),
                    },
                ]));
            }
            ctx.targets.truncate(mark);
        }
        return Some(first);
    }
    if let Some(e) = player_hand_or_life(c, ctx) {
        return Some(e);
    }
    // "exile all graveyards" (Scavenger Grounds), "exile each opponent's
    // graveyard": each player's graveyard in turn (CR 406.3, 101.4).
    for (text, players) in [
        ("exile all graveyards", PlayerRel::Any),
        ("exile each opponent's graveyard", PlayerRel::Opponent),
    ] {
        if c.lit(text) {
            return Some(Effect::ForEachPlayer {
                players,
                effect: Box::new(Effect::Exile {
                    what: ObjectSet::Zone {
                        owner: PlayerRef::Each,
                        zone: ZoneName::Graveyard,
                    },
                    face_down: false,
                    remember: None,
                }),
            });
        }
    }
    // "exile target player's graveyard" (CR 406.3).
    if c.lit("exile target player's graveyard")
        || c.lit("exile all cards from target player's graveyard")
    {
        let t = ctx.add(TargetSpec {
            what: TargetKind::Player(PlayerRel::Any),
            up_to: None,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        });
        return Some(Effect::Exile {
            what: ObjectSet::Zone {
                owner: PlayerRef::Target(t),
                zone: ZoneName::Graveyard,
            },
            face_down: false,
            remember: None,
        });
    }
    // "target player sacrifices a creature of their choice", "each opponent
    // sacrifices two creatures of their choice" (CR 701.21a).
    let mark = ctx.targets.len();
    let mut probe = *c;
    let each = if probe.lit("each opponent ") || probe.lit("each other player ") {
        // CR 102.3: in free-for-all play every other player is an opponent.
        Some(PlayerRel::Opponent)
    } else if probe.lit("each player ") {
        Some(PlayerRel::Any)
    } else {
        None
    };
    let who = match each {
        Some(_) => Some(PlayerRef::Each),
        None => player(&mut probe, ctx).filter(|p| *p != PlayerRef::You && probe.lit(" ")),
    };
    if let Some(who) = who
        && probe.lit("sacrifices ")
        && let Some(n) = probe.number()
    {
        probe.lit(" ");
        if let Some((f, plural)) = filter(&mut probe)
            && plural == (n != 1)
            && f.zone.is_none()
            && !f.this
        {
            probe.lit(" of their choice");
            // "each opponent sacrifices a permanent of their choice unless
            // they pay {1}" (Rishadan Cutpurse; CR 118.12): each chooses
            // whether to pay.
            let unless = match probe.s.strip_prefix(" unless they pay ") {
                Some(cost) if each.is_some() => {
                    let cost = cost_list(cost)
                        .filter(|c| c.iter().all(|p| matches!(p, CostPart::Mana(_))))?;
                    probe.s = "";
                    Some(cost)
                }
                _ => None,
            };
            *c = probe;
            let e = Effect::Sacrifice {
                who: who.clone(),
                what: ObjectSet::ChosenFrom {
                    who,
                    zone: ZoneName::Battlefield,
                    filter: f,
                    count: Quantity::Fixed(n),
                },
            };
            let e = match unless {
                Some(cost) => Effect::Unless {
                    payer: PlayerRef::Each,
                    cost,
                    effect: Box::new(e),
                },
                None => e,
            };
            return Some(match each {
                Some(players) => Effect::ForEachPlayer {
                    players,
                    effect: Box::new(e),
                },
                None => e,
            });
        }
    }
    ctx.targets.truncate(mark);
    // "sacrifice two lands" (CR 701.21a).
    let mut probe = *c;
    if probe.lit("sacrifice ")
        && let Some(n) = probe
            .number()
            .or_else(|| probe.s.starts_with("another ").then_some(1))
    {
        probe.lit(" ");
        if let Some((f, plural)) = filter(&mut probe)
            && plural == (n != 1)
        {
            *c = probe;
            return Some(Effect::Sacrifice {
                who: PlayerRef::You,
                what: ObjectSet::ChosenFrom {
                    who: PlayerRef::You,
                    zone: ZoneName::Battlefield,
                    filter: f,
                    count: Quantity::Fixed(n),
                },
            });
        }
    }
    if c.lit("destroy ") {
        // "destroy all artifacts, creatures, and enchantments" (Nevinyrral's
        // Disk; CR 701.8a): one filter for each listed kind.
        if let Some(rest) = c.s.strip_prefix("all ")
            && rest.contains(", ")
        {
            let end = rest.find('.').unwrap_or(rest.len());
            if let Some(f) = plural_group(&rest[..end]) {
                c.s = &rest[end..];
                return Some(Effect::Destroy(ObjectSet::All(f)));
            }
        }
        let what = objects(c, ctx)?;
        // "destroy ~ unless you pay {1}" (The Tabernacle at Pendrell Vale's
        // granted ability; CR 118.12).
        let mut probe = *c;
        if what == ObjectSet::One(ObjectRef::This)
            && probe.lit(" unless you pay ")
            && let Some(m) = probe.mana()
        {
            *c = probe;
            return Some(Effect::Unless {
                payer: PlayerRef::You,
                cost: vec![CostPart::Mana(m)],
                effect: Box::new(Effect::Destroy(what)),
            });
        }
        // "destroy target creature and target land" (Spiteful Blow): two
        // targets (CR 701.8a). Nothing can happen between the two
        // destructions during the resolution (CR 608.2), so in order is
        // the same as at once.
        let mut probe = *c;
        let mark = ctx.targets.len();
        if matches!(what, ObjectSet::One(ObjectRef::Target(_)))
            && probe.lit(" and ")
            && probe.s.starts_with("target ")
            && let Some(second @ ObjectSet::One(ObjectRef::Target(_))) = objects(&mut probe, ctx)
        {
            *c = probe;
            return Some(Effect::Seq(vec![
                Effect::Destroy(what),
                Effect::Destroy(second),
            ]));
        }
        ctx.targets.truncate(mark);
        return Some(Effect::Destroy(what));
    }
    // "change a target of target spell or ability to ~" (Spellskite).
    if c.lit("change a target of ") {
        let t = target(c, ctx)?;
        return c.lit(" to ~").then_some(Effect::ChangeATargetTo {
            what: ObjectRef::Target(t),
            to: ObjectRef::This,
        });
    }
    // "that creature is black and is a nightmare in addition to its other
    // creature types" (Chainer): for as long as it's on the battlefield
    // (layers 4 and 5, CR 205.1b, 105.3, 611.2a).
    // "~ becomes colorless until end of turn" (Raging Spirit; layer 5,
    // CR 105.2c, 613.1e).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if let Some(what) = objects(&mut probe, ctx)
        && probe.lit(" becomes colorless until end of turn")
    {
        *c = probe;
        return Some(Effect::Become {
            what,
            base_pt: None,
            add_subtypes: Vec::new(),
            add_types: Vec::new(),
            remove_types: Vec::new(),
            permanent: false,
            colors: Some(kiln_types::Colors::COLORLESS),
            x_pt: false,
            all_creature_types: false,
        });
    }
    ctx.targets.truncate(mark);
    let mut probe = *c;
    if let Some(what) = objects(&mut probe, ctx)
        && probe.lit(" is ")
        && let Some(i) = COLORS.iter().position(|(w, _)| probe.word(w))
        && (probe.lit(" and is a ") || probe.lit(" and is an "))
        && let Some((sub, false)) = creature_type(&mut probe)
        && probe.lit(" in addition to its other creature types")
        && let Ok(colors) = COLORS[i].1.parse()
    {
        *c = probe;
        return Some(Effect::Become {
            what,
            base_pt: None,
            add_subtypes: vec![sub],
            add_types: Vec::new(),
            remove_types: Vec::new(),
            permanent: true,
            colors: Some(colors),
            x_pt: false,
            all_creature_types: false,
        });
    }
    ctx.targets.truncate(mark);
    // "… onto the battlefield under your control. It's a Phyrexian in
    // addition to its other types" (Portal to Phyrexia): the target, for as
    // long as it's on the battlefield (CR 205.1b, 611.2a).
    let mut probe = *c;
    if (probe.lit("it's a ") || probe.lit("it's an "))
        && let Some(t) = ctx.last()
        && let Some((sub, false)) = creature_type(&mut probe)
        && probe.lit(" in addition to its other types")
    {
        *c = probe;
        return Some(Effect::Become {
            what: ObjectSet::One(ObjectRef::Target(t)),
            base_pt: None,
            add_subtypes: vec![sub],
            add_types: Vec::new(),
            remove_types: Vec::new(),
            permanent: true,
            colors: None,
            x_pt: false,
            all_creature_types: false,
        });
    }
    // "target nonland permanent becomes an artifact in addition to its other
    // types until end of turn" (CR 205.1b).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if let Some(what) = objects(&mut probe, ctx)
        && (probe.lit(" becomes an ") || probe.lit(" becomes a "))
        && let Some(t) = TYPES.iter().find(|t| probe.word(t))
        && probe.lit(" in addition to its other types until end of turn")
    {
        *c = probe;
        return Some(Effect::Become {
            what,
            base_pt: None,
            add_subtypes: Vec::new(),
            add_types: vec![(*t).into()],
            remove_types: Vec::new(),
            permanent: false,
            colors: None,
            x_pt: false,
            all_creature_types: false,
        });
    }
    ctx.targets.truncate(mark);
    // "artifacts you control become artifact creatures with base power and
    // toughness 5/5 until end of turn" (Tezzeret the Seeker; CR 613.1d,
    // 613.4b).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if let Some(what @ ObjectSet::All(_)) = objects(&mut probe, ctx)
        && probe.lit(" become artifact creatures with base power and toughness ")
        && let Some((p, t)) = probe.s.split_once('/').and_then(|(p, rest)| {
            let t = rest.split(' ').next()?;
            Some((p.parse::<i32>().ok()?, t.parse::<i32>().ok()?))
        })
    {
        let len = format!("{p}/{t}").len();
        probe.s = &probe.s[len..];
        if probe.lit(" until end of turn") {
            *c = probe;
            return Some(Effect::Become {
                what,
                base_pt: Some([p, t]),
                add_subtypes: Vec::new(),
                add_types: vec!["artifact".into(), "creature".into()],
                remove_types: Vec::new(),
                permanent: false,
                colors: None,
                x_pt: false,
                all_creature_types: false,
            });
        }
    }
    ctx.targets.truncate(mark);
    // "target creature has base power and toughness 4/4 until end of turn"
    // (Square Up; CR 613.4b).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if let Some(what) = objects(&mut probe, ctx)
        && (probe.lit(" has base power and toughness ")
            || probe.lit(" have base power and toughness "))
        && let Some((p, t)) = probe.s.split_once('/').and_then(|(p, rest)| {
            let t = rest.split(' ').next()?;
            Some((p.parse::<i32>().ok()?, t.parse::<i32>().ok()?))
        })
    {
        let len = format!("{p}/{t}").len();
        probe.s = &probe.s[len..];
        if probe.lit(" until end of turn") {
            *c = probe;
            return Some(Effect::Become {
                what,
                base_pt: Some([p, t]),
                add_subtypes: Vec::new(),
                add_types: Vec::new(),
                remove_types: Vec::new(),
                permanent: false,
                colors: None,
                x_pt: false,
                all_creature_types: false,
            });
        }
    }
    ctx.targets.truncate(mark);
    // "~ becomes a 2/2 Assembly-Worker artifact creature until end of turn.
    // It's still a land." (CR 305.7, 613.1d).
    if let Some(e) = becomes_creature(c, ctx) {
        return Some(e);
    }
    // "you get {E}{E}" (CR 107.14).
    if c.lit("you get ") {
        let mut n = 0;
        while c.lit("{e}") {
            n += 1;
        }
        c.s = c.s.trim_end();
        return (n > 0).then_some(Effect::GainEnergy {
            who: PlayerRef::You,
            amount: Quantity::Fixed(n),
        });
    }
    // "attach it to target creature you control" (CR 701.3a).
    if c.lit("attach ~ to ") || c.lit("attach it to ") {
        let t = target(c, ctx)?;
        return Some(Effect::Attach {
            what: None,
            to: ObjectRef::Target(t),
            bound: false,
        });
    }
    // "attach an Equipment you control to ~" (Yuffie): one chosen as it
    // resolves, not targeted (CR 608.2d, 701.3a).
    {
        let mut p = *c;
        if p.lit("attach ")
            && (p.lit("an ") || p.lit("a "))
            && let Some((f, false)) = filter(&mut p)
            && f.controller == PlayerRel::You
            && f.subtypes == ["Equipment"]
            && p.lit(" to ~")
        {
            *c = p;
            return Some(Effect::Seq(vec![
                Effect::ChooseOneOf {
                    what: ObjectSet::All(f),
                    remember: "attach".into(),
                },
                Effect::Attach {
                    what: Some(ObjectRef::Remembered("attach".into())),
                    to: ObjectRef::This,
                    bound: false,
                },
            ]));
        }
    }
    // "target artifact creature's controller sacrifices it" (Arcum Dagsson;
    // CR 701.21a).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if probe.s.starts_with("target ")
        && let Some(t) = target(&mut probe, ctx)
        && probe.lit("'s controller sacrifices it")
    {
        *c = probe;
        return Some(Effect::Sacrifice {
            who: PlayerRef::ControllerOf(ObjectRef::Target(t)),
            what: ObjectSet::One(ObjectRef::Target(t)),
        });
    }
    ctx.targets.truncate(mark);
    // "sacrifice that token at the beginning of the next end step": what
    // the effect created (Kiki-Jiki).
    if c.lit("sacrifice that token") || c.lit("sacrifice those tokens") {
        return Some(Effect::Sacrifice {
            who: PlayerRef::You,
            what: ObjectSet::One(ObjectRef::Remembered("token".into())),
        });
    }
    // "… return target creature card …. at the beginning of the next end
    // step, sacrifice it": the target (Apprentice Necromancer).
    if !ctx.targets.is_empty() && !ctx.about_other && c.lit("sacrifice it") {
        return ctx.last().map(|t| Effect::Sacrifice {
            who: PlayerRef::You,
            what: ObjectSet::One(ObjectRef::Target(t)),
        });
    }
    if c.lit("sacrifice ~") || (ctx.targets.is_empty() && !ctx.about_other && c.lit("sacrifice it"))
    {
        let e = Effect::Sacrifice {
            who: PlayerRef::You,
            what: ObjectSet::One(ObjectRef::This),
        };
        // "… unless you pay {2}" (CR 118.12).
        let mut probe = *c;
        if probe.lit(" unless you pay ")
            && let Some(m) = probe.mana()
        {
            *c = probe;
            return Some(Effect::Unless {
                payer: PlayerRef::You,
                cost: vec![CostPart::Mana(m)],
                effect: Box::new(e),
            });
        }
        // "sacrifice it unless {G} was spent to cast it" (Plaxmanta; CR
        // 601.2h, 400.7d): checked as it resolves.
        if let Some(rest) = c.s.strip_prefix(" unless {")
            && let Some((sym, tail)) = rest.split_once('}')
            && matches!(sym, "w" | "u" | "b" | "r" | "g" | "c")
            && let Some(tail) = tail.strip_prefix(" was spent to cast it")
        {
            c.s = tail;
            return Some(Effect::If {
                condition: Condition::Not(Box::new(Condition::AtLeast(
                    Quantity::Expr(QuantityExpr::ManaSpentOf {
                        what: ObjectRef::This,
                        mana: format!("{{{}}}", sym.to_uppercase()),
                    }),
                    Quantity::Fixed(1),
                ))),
                then: Box::new(e),
                otherwise: None,
            });
        }
        // "sacrifice it unless it escaped" (Ox of Agonas; CR 702.138d).
        let mut probe = *c;
        if probe.lit(" unless it escaped") {
            *c = probe;
            return Some(Effect::If {
                condition: Condition::Not(Box::new(Condition::Escaped)),
                then: Box::new(e),
                otherwise: None,
            });
        }
        // "… unless you discard a card [at random]" (Molten-Tail Masticore;
        // CR 118.12).
        let mut probe = *c;
        if probe.lit(" unless you discard ") {
            let end = probe.s.find('.').unwrap_or(probe.s.len());
            if let Some(cost) = cost_list(&format!("discard {}", &probe.s[..end]))
                .filter(|v| matches!(v.as_slice(), [CostPart::Discard(_)]))
            {
                c.s = &probe.s[end..];
                return Some(Effect::Unless {
                    payer: PlayerRef::You,
                    cost,
                    effect: Box::new(e),
                });
            }
        }
        // "… unless you return a non-Lair land you control to its owner's
        // hand" (Darigaaz's Caldera; CR 118.12).
        let mut probe = *c;
        if probe.lit(" unless you return ") {
            let end = probe.s.find('.').unwrap_or(probe.s.len());
            if let Some(cost) = cost_list(&format!("return {}", &probe.s[..end]))
                .filter(|v| matches!(v.as_slice(), [CostPart::ReturnToHand { .. }]))
            {
                c.s = &probe.s[end..];
                return Some(Effect::Unless {
                    payer: PlayerRef::You,
                    cost,
                    effect: Box::new(e),
                });
            }
        }
        return Some(e);
    }
    if c.lit("discard your hand") {
        return Some(Effect::Discard {
            who: PlayerRef::You,
            what: DiscardSpec::Hand,
        });
    }
    if c.lit("discard ") {
        let n = draw_amount(c)?;
        // "discard a card at random" (CR 701.9b).
        if c.lit(" at random") {
            return Some(Effect::Discard {
                who: PlayerRef::You,
                what: DiscardSpec::Random(Quantity::Fixed(n)),
            });
        }
        return Some(Effect::Discard {
            who: PlayerRef::You,
            what: DiscardSpec::Chosen {
                count: Quantity::Fixed(n),
                filter: ObjectFilter::default(),
            },
        });
    }
    // "support 2" (CR 701.41a): a +1/+1 counter on each of up to N other
    // target creatures ("other" excludes nothing for a spell).
    let mut p = *c;
    if p.lit("support ")
        && let Some(n) = p.number().and_then(|n| u32::try_from(n).ok())
        && n >= 2
        && p.done()
    {
        *c = p;
        let t = ctx.add(TargetSpec {
            what: TargetKind::Object(ObjectFilter {
                types: vec!["creature".into()],
                other: true,
                ..ObjectFilter::default()
            }),
            up_to: Some(n),
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        });
        return Some(Effect::PutCounters {
            what: ObjectSet::One(ObjectRef::Target(t)),
            counter: CounterKind::PlusOne,
            amount: Quantity::Fixed(1),
        });
    }
    // "put its counters on target creature you control" (Star Pupil; CR
    // 122.1): "its" is what "it" would be here.
    let mut its = *c;
    if its.lit("put its counters on ") {
        let mut q = Cur::new("put a +1/+1 counter on it");
        if let Some(Effect::PutCounters {
            what: ObjectSet::One(from),
            ..
        }) = clause(&mut q, ctx)
            && q.s.is_empty()
            && let Some(to) = objects(&mut its, ctx)
        {
            // "Whenever ~ or another creature you control dies, … put its
            // counters …" (Host of the Hereafter): the creature that died.
            let from = if ctx.about_either {
                ObjectRef::Triggering
            } else {
                from
            };
            *c = its;
            return Some(Effect::PutItsCounters { from, to });
        }
    }
    // "it endures 2" (CR 701.63a): its controller creates an N/N white
    // Spirit token unless they put N +1/+1 counters on it.
    let mut end = *c;
    let who = if end.lit("it endures ") {
        "it"
    } else if end.lit("~ endures ") {
        "~"
    } else {
        ""
    };
    if !who.is_empty()
        && let Some(n) = end.number().filter(|n| (1..=20).contains(n))
    {
        let text = format!("put {n} +1/+1 counters on {who}");
        let mut q = Cur::new(&text);
        if let Some(put) = clause(&mut q, ctx)
            && q.s.is_empty()
        {
            *c = end;
            return Some(endure(put, n as i32));
        }
    }
    // "whenever ~ deals combat damage to a player, put that many +1/+1
    // counters on it" (Westgate Regent): the damage dealt (CR 120.3).
    let mut probe = *c;
    if ctx.trigger
        && probe.lit("put that many ")
        && let Some(counter) = counter_kind(&mut probe)
        && probe.lit(" counters on ")
        && let Some(what) = objects(&mut probe, ctx)
    {
        *c = probe;
        return Some(Effect::PutCounters {
            what,
            counter,
            amount: Quantity::Expr(QuantityExpr::TriggeringAmount),
        });
    }
    if c.lit("put ") {
        let amount = c.number()?;
        c.lit(" ");
        let counter = counter_kind(c)?;
        // "put a flying counter, a first strike counter, and a lifelink
        // counter on that creature" (Abigale; CR 122.1b).
        if amount == 1 && !c.s.starts_with(" counters") {
            let mut more = Vec::new();
            let mut probe = *c;
            if probe.lit(" counter") {
                loop {
                    let mut q = probe;
                    if (q.lit(", and a ") || q.lit(" and a ") || q.lit(", a "))
                        && let Some(k) = counter_kind(&mut q)
                        && q.lit(" counter")
                    {
                        more.push(k);
                        probe = q;
                    } else {
                        break;
                    }
                }
            }
            if !more.is_empty() {
                if !probe.lit(" on ") {
                    return None;
                }
                *c = probe;
                let what = objects(c, ctx)?;
                return Some(Effect::Seq(
                    std::iter::once(counter)
                        .chain(more)
                        .map(|counter| Effect::PutCounters {
                            what: what.clone(),
                            counter,
                            amount: Quantity::Fixed(1),
                        })
                        .collect(),
                ));
            }
        }
        if !(c.lit(" counters on ") || c.lit(" counter on ")) {
            return None;
        }
        // "on each of up to two target creatures" (support, CR 701.41a).
        let each_of = c.lit("each of ");
        let what = objects(c, ctx)?;
        if each_of && !matches!(what, ObjectSet::One(ObjectRef::Target(_))) {
            return None;
        }
        return Some(Effect::PutCounters {
            what,
            counter,
            amount: Quantity::Fixed(amount),
        });
    }
    if c.lit("exile ") {
        let what = objects(c, ctx)?;
        // "exile target creature an opponent controls until ~ leaves the
        // battlefield" (CR 610.3).
        if c.lit(" until ~ leaves the battlefield") {
            return Some(Effect::ExileUntilSourceLeaves(what));
        }
        return Some(Effect::Exile {
            what,
            face_down: false,
            remember: None,
        });
    }
    if c.lit("tap or untap ") {
        return objects(c, ctx).map(Effect::TapOrUntap);
    }
    if c.lit("tap ") {
        return objects(c, ctx).map(Effect::Tap);
    }
    // "untap up to two lands" (untargeted); "untap up to two target
    // artifacts" is targeted (Tezzeret the Seeker), read below.
    let mut probe = *c;
    if probe.lit("untap up to ")
        && let Some(n) = probe.number().and_then(|n| u32::try_from(n).ok())
        && probe.lit(" ")
        && !probe.s.starts_with("target ")
    {
        *c = probe;
        let (filter, plural) = filter(c)?;
        return (plural == (n != 1)).then_some(Effect::UntapUpTo { filter, count: n });
    }
    if c.lit("untap ") {
        return objects(c, ctx).map(Effect::Untap);
    }
    // "remove it from combat" (Gustcloak Runner; CR 506.4).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if probe.lit("remove ")
        && let Some(what) = objects(&mut probe, ctx)
        && probe.lit(" from combat")
    {
        *c = probe;
        return Some(Effect::RemoveFromCombat(what));
    }
    ctx.targets.truncate(mark);
    // "return a land you control to its owner's hand" (not targeted).
    let mut probe = *c;
    // "return another permanent you control to its owner's hand".
    let another = probe.lit("return another ");
    if (another || probe.lit("return "))
        && let Some(n) = if another { Some(1) } else { probe.number() }
    {
        if !another {
            probe.lit(" ");
        }
        if let Some((mut f, plural)) = filter(&mut probe)
            && {
                f.other |= another;
                true
            }
            && plural == (n != 1)
            && f.controller == PlayerRel::You
            && (probe.lit(" to its owner's hand") || probe.lit(" to their owner's hand"))
        {
            *c = probe;
            return Some(Effect::Move {
                what: ObjectSet::ChosenFrom {
                    who: PlayerRef::You,
                    zone: ZoneName::Battlefield,
                    filter: f,
                    count: Quantity::Fixed(n),
                },
                to: Destination::Hand,
                under_owners: false,
            });
        }
    }
    if c.lit("return ") {
        let what = objects(c, ctx)?;
        // "return target creature card from your graveyard to the
        // battlefield": a card you own, so it enters under your control.
        if c.lit(" to the battlefield") {
            let from_your_graveyard = matches!(&what, ObjectSet::One(ObjectRef::Target(i))
                if matches!(ctx.targets.get(usize::from(*i)).map(|s| &s.what),
                    Some(TargetKind::Object(f)) if f.zone == Some(ZoneName::Graveyard) && f.owner == PlayerRel::You));
            return from_your_graveyard.then_some(Effect::Move {
                what,
                to: Destination::Battlefield,
                under_owners: false,
            });
        }
        if c.lit(" to its owner's hand") {
            ctx.owner_named = true;
        } else if !(c.lit(" to their owners' hands") || c.lit(" to your hand")) {
            return None;
        }
        return Some(Effect::Move {
            what,
            to: Destination::Hand,
            under_owners: false,
        });
    }
    // "after this phase, there is an additional combat phase" (CR 500.8): the
    // engine adds it right after the current combat (cards that say this
    // resolve during combat).
    // "you become the monarch" (CR 725.1).
    // "goad target creature", "goad all creatures you don't control" (CR
    // 701.15a).
    // "add an additional {G}" (a mana trigger's extra mana, CR 106.4).
    // "[that player adds] one mana of any type that land produced" (Mana
    // Flare, Vorinclex; CR 106.7: the type the trigger saw produced).
    for (phrase, to) in [
        ("add one mana of any type that land produced", None),
        (
            "that player adds one mana of any type that land produced",
            Some(PlayerRef::Triggering),
        ),
    ] {
        if c.lit(phrase) {
            return Some(Effect::AddMana {
                mana: ManaSpec::TypeProducedByTrigger,
                spend_only_on: None,
                for_abilities: false,
                also_abilities: false,
                uncounterable: false,
                to,
                keep_until_end_of_turn: false,
            });
        }
    }
    if c.lit("exchange control of ") {
        return exchange_control(c, ctx);
    }
    if let Some(e) = draw_up_to(c) {
        return Some(e);
    }
    // "create a token that's a copy of target creature you control[, except
    // it isn't legendary]" (CR 707.2, 707.9b, 111.10).
    // "create x tokens that are copies of another target creature you
    // control" (Rionya; X from "where x is …", CR 707.2).
    let mut probe = *c;
    if probe.lit("create ") {
        let count = if probe.lit("x") {
            Some(Quantity::Expr(QuantityExpr::X))
        } else {
            probe.number().filter(|n| *n > 1).map(Quantity::Fixed)
        };
        if let Some(count) = count
            && probe.lit(" tokens that are copies of ")
        {
            *c = probe;
            let of = objects(c, ctx)?;
            return Some(Effect::CreateTokenCopy {
                of,
                except: crate::ir::CopyExcept::default(),
                remember: None,
                controller: None,
                count: Some(count),
            });
        }
    }
    // "create an x/x green ooze creature token" (the X from "where x is",
    // `WithX`); "the exiled card's owner creates an x/x blue illusion
    // creature token" (Skyclave Apparition).
    let sized = [
        ("create an x/x ", PlayerRef::You),
        (
            "the exiled card's owner creates an x/x ",
            PlayerRef::OwnerOf(ObjectRef::Remembered("exiled".into())),
        ),
    ];
    for (prefix, controller) in sized {
        if let Some(rest) = c.s.strip_prefix(prefix) {
            let text = format!("create a 0/0 {rest}");
            let mut inner = Cur::new(&text);
            let Some(Effect::CreateToken {
                token,
                count: Quantity::Fixed(1),
                controller: PlayerRef::You,
                attacking: false,
                tapped: false,
                remember: None,
            }) = clause(&mut inner, &mut Ctx::default())
            else {
                return None;
            };
            c.s = &rest[rest.len() - inner.s.len()..];
            return Some(Effect::CreateTokenSized {
                token,
                size: Quantity::Expr(QuantityExpr::X),
                controller,
            });
        }
    }
    // "sacrifice any number of lands" (Scapeshift; CR 701.21a).
    let mut probe = *c;
    if probe.lit("sacrifice any number of ")
        && let Some((f, true)) = filter(&mut probe)
        && matches!(f.controller, PlayerRel::Any | PlayerRel::You)
    {
        *c = probe;
        return Some(Effect::SacrificeAnyNumber(ObjectFilter {
            controller: PlayerRel::You,
            ..f
        }));
    }
    // "if you put a cave onto the battlefield this way, you gain 4 life"
    // (Spelunking): what the effect before put onto the battlefield.
    let mut probe = *c;
    if probe.lit("if you put a ")
        && let Some((f, false)) = filter(&mut probe)
        && probe.lit(" onto the battlefield this way, ")
    {
        *c = probe;
        let then = clause_full(c, ctx)?;
        return Some(Effect::If {
            condition: Condition::RememberedMatches {
                name: "put_onto_battlefield".into(),
                filter: ObjectFilter {
                    zone: Some(ZoneName::Battlefield),
                    ..f
                },
            },
            then: Box::new(then),
            otherwise: None,
        });
    }
    // "[you may] have ~ become a copy of another target creature you control
    // until end of turn, except its name is ~" (Gogo, Mysterious Mime; CR
    // 707.2, 707.9b, 611.2a).
    if c.lit("have ~ become a copy of ") {
        let of = objects(c, ctx)?;
        let permanent = !c.lit(" until end of turn");
        let keep_name = c.lit(", except its name is ~");
        return Some(Effect::BecomeCopy {
            what: ObjectSet::One(ObjectRef::This),
            of,
            permanent,
            except: crate::ir::CopyExcept {
                keep_name,
                ..crate::ir::CopyExcept::default()
            },
        });
    }
    // "~ and that creature each get +2/+0 and gain haste until end of turn
    // and attack this turn if able" (Gogo; CR 613.4c, 508.1d).
    let mut probe = *c;
    if probe.lit("~ and that creature each get ")
        && let Some(t) = ctx.last()
        && let Some((p, tough)) = pt_mod(&mut probe)
    {
        let both = [
            ObjectSet::One(ObjectRef::This),
            ObjectSet::One(ObjectRef::Target(t)),
        ];
        let mut seq: Vec<Effect> = both
            .iter()
            .map(|w| Effect::Pump {
                what: w.clone(),
                power: Quantity::Fixed(i64::from(p)),
                toughness: Quantity::Fixed(i64::from(tough)),
            })
            .collect();
        if probe.lit(" and gain haste") {
            seq.extend(both.iter().map(|w| Effect::GainKeyword {
                what: w.clone(),
                keyword: Keyword::Haste,
            }));
        }
        if !probe.lit(" until end of turn") {
            return None;
        }
        if probe.lit(" and attack this turn if able") {
            seq.extend(both.iter().cloned().map(Effect::AttackThisTurnIfAble));
        }
        *c = probe;
        return Some(Effect::Seq(seq));
    }
    if c.lit("create a token that's a copy of ") {
        let of = objects(c, ctx)?;
        // CR 707.9a, 707.9b: the exceptions become copiable values.
        let not_legendary = c.lit(", except it isn't legendary")
            || c.lit(", except the token isn't legendary")
            || c.lit(", except it's not legendary");
        let haste = !not_legendary && c.lit(", except it has haste");
        let mut abilities = if haste {
            vec![Ability::Keyword(Keyword::Haste)]
        } else {
            Vec::new()
        };
        // "except it has haste and \"at the beginning of the end step,
        // sacrifice this token.\"" (Electroduplicate; CR 707.9a): a quoted
        // ability the copy has, with "this token" the token itself.
        if haste && let Some(rest) = c.s.strip_prefix(" and \"") {
            let (inner, after) = rest.split_once('"')?;
            abilities.push(quoted_token_ability(inner)?);
            c.s = after;
        }
        // "except it's a 4/4 black zombie" (Lazotep Quarry; CR 707.9b,
        // 205.1a: the Zombie type replaces its creature types).
        if !not_legendary && !haste {
            let mut probe = *c;
            if probe.lit(", except it's a ")
                && let Some((p, tough)) = pt_mod_plain(&mut probe)
                && probe.lit(" ")
                && let Some((color, rest)) = probe.s.split_once(' ')
                && let Some(letter) = match color {
                    "white" => Some("W"),
                    "blue" => Some("U"),
                    "black" => Some("B"),
                    "red" => Some("R"),
                    "green" => Some("G"),
                    _ => None,
                }
                && let Some(word) = rest.split(['.', ',', ' ']).next()
                && is_creature_type_word(word)
            {
                c.s = &rest[word.len()..];
                let mut sub = word.to_owned();
                if let Some(f) = sub.get_mut(0..1) {
                    f.make_ascii_uppercase();
                }
                return Some(Effect::CreateTokenCopy {
                    count: None,
                    controller: None,
                    of,
                    except: crate::ir::CopyExcept {
                        base_pt: Some([p, tough]),
                        colors: Some(letter.into()),
                        subtypes: vec![sub],
                        set_creature_types: true,
                        ..crate::ir::CopyExcept::default()
                    },
                    remember: None,
                });
            }
        }
        // "except it's an artifact in addition to its other types" (Molten
        // Duplication; CR 707.9b).
        let mut types = Vec::new();
        if !not_legendary && !haste {
            let mut probe = *c;
            if (probe.lit(", except it's an ") || probe.lit(", except it's a "))
                && let Some((word, rest)) = probe.s.split_once(' ')
                && matches!(word, "artifact" | "enchantment")
                && let Some(rest) = rest.strip_prefix("in addition to its other types")
            {
                types.push(word.to_owned());
                c.s = rest;
            }
        }
        return Some(Effect::CreateTokenCopy {
            count: None,
            controller: None,
            of,
            except: crate::ir::CopyExcept {
                not_legendary,
                abilities,
                types,
                ..crate::ir::CopyExcept::default()
            },
            remember: None,
        });
    }
    // "its controller adds an additional {g}" (Fertile Ground): the player
    // who tapped the enchanted land for mana (CR 605.1b, 106.12a).
    if ctx.trigger && c.lit("its controller adds an additional ") {
        let mana = mana_spec(c)?;
        return Some(Effect::AddMana {
            mana,
            spend_only_on: None,
            for_abilities: false,
            also_abilities: false,
            uncounterable: false,
            to: Some(PlayerRef::Triggering),
            keep_until_end_of_turn: false,
        });
    }
    if c.lit("add an additional ") {
        let mana = mana_spec(c)?;
        return Some(Effect::AddMana {
            mana,
            spend_only_on: None,
            for_abilities: false,
            also_abilities: false,
            uncounterable: false,
            to: None,
            keep_until_end_of_turn: false,
        });
    }
    if c.lit("goad ") {
        return objects(c, ctx).map(Effect::Goad);
    }
    if c.lit("you become the monarch") {
        return Some(Effect::BecomeMonarch(PlayerRef::You));
    }
    if c.lit("after this phase, there is an additional combat phase") {
        return Some(Effect::AdditionalCombatPhase);
    }
    // CR 500.8, 505.1a.
    if c.lit(
        "after this main phase, there is an additional combat phase followed by an additional main phase",
    ) {
        return Some(Effect::AdditionalCombatAndMainAfterMain);
    }
    if c.lit("change the target of ") {
        let ObjectSet::One(r) = objects(c, ctx)? else {
            return None;
        };
        return Some(Effect::ChangeTarget(r));
    }
    if c.lit("counter ") {
        let what = objects(c, ctx)?;
        let mut probe = *c;
        if probe.lit(" unless its controller pays ") {
            let cost = probe.mana()?;
            // "… pays {1} for each card in your graveyard" (Countervailing
            // Winds; CR 118.12): the amount as the ability resolves.
            let mut each = probe;
            let cost = if each.lit(" for each ")
                && let Some(q) = for_each_qty(&mut each)
            {
                probe = each;
                CostPart::ManaRepeated {
                    mana: cost,
                    times: Quantity::Expr(q),
                }
            } else {
                CostPart::Mana(cost)
            };
            *c = probe;
            let t = ctx.last()?;
            return Some(Effect::Unless {
                payer: PlayerRef::ControllerOf(ObjectRef::Target(t)),
                cost: vec![cost],
                effect: Box::new(Effect::Counter(what)),
            });
        }
        return Some(Effect::Counter(what));
    }
    if c.lit("add ") {
        if c.lit("one mana of ~'s last noted type") {
            return Some(Effect::AddMana {
                mana: ManaSpec::NotedType("noted".into()),
                spend_only_on: None,
                for_abilities: false,
                also_abilities: false,
                uncounterable: false,
                to: None,
                keep_until_end_of_turn: false,
            });
        }
        return mana_spec(c).map(|mana| Effect::AddMana {
            mana,
            spend_only_on: None,
            for_abilities: false,
            also_abilities: false,
            uncounterable: false,
            to: None,
            keep_until_end_of_turn: false,
        });
    }
    // "flip a coin" (CR 705.1), its result used only by triggers.
    if c.lit("flip a coin") {
        return Some(Effect::FlipCoin {
            won: Box::new(Effect::Seq(Vec::new())),
            lost: Box::new(Effect::Seq(Vec::new())),
        });
    }
    if c.lit("shuffle your library") || c.word("shuffle") {
        return Some(Effect::Shuffle(PlayerRef::You));
    }
    if c.lit("scry ") {
        return c.number().map(|n| Effect::Scry {
            who: PlayerRef::You,
            amount: Quantity::Fixed(n),
        });
    }
    // "earthbend N" (CR 701.66a): a target land you control.
    if c.lit("earthbend ") {
        let n = c.number()?;
        let slot = ctx.add(TargetSpec {
            what: TargetKind::Object(ObjectFilter {
                types: vec!["land".into()],
                controller: PlayerRel::You,
                ..ObjectFilter::default()
            }),
            up_to: None,
            when: None,
            different_from: None,
            same_zone: false,
            distinct_mana_values: false,
            count_x: false,
            at_least: None,
        });
        return earthbend(slot, n);
    }
    if c.lit("surveil ") {
        return c.number().map(|n| Effect::Surveil {
            who: PlayerRef::You,
            amount: Quantity::Fixed(n),
        });
    }
    if c.lit("regenerate ") {
        return objects(c, ctx).map(Effect::Regenerate);
    }
    if c.lit("you gain that much life") || c.lit("gain that much life") {
        return Some(Effect::GainLife {
            who: PlayerRef::You,
            amount: Quantity::Expr(QuantityExpr::TriggeringAmount),
        });
    }
    if c.lit("draw that many cards") || c.lit("you draw that many cards") {
        return Some(Effect::Draw {
            who: PlayerRef::You,
            amount: Quantity::Expr(QuantityExpr::TriggeringAmount),
        });
    }
    if c.lit("draw cards equal to ") {
        return equal_qty(c, ctx).map(|amount| Effect::Draw {
            who: PlayerRef::You,
            amount,
        });
    }
    // "draw a card for each creature you control" (Shamanic Revelation).
    let mut probe = *c;
    if probe.lit("draw a card for each ")
        && let Some(q) = for_each_qty(&mut probe)
    {
        *c = probe;
        return Some(Effect::Draw {
            who: PlayerRef::You,
            amount: Quantity::Expr(q),
        });
    }
    // "you gain 4 life for each creature you control with power 4 or greater".
    let mut probe = *c;
    if (probe.lit("you gain ") || probe.lit("gain "))
        && let Some(n) = probe.number()
        && probe.lit(" life for each ")
        && let Some(q) = for_each_qty(&mut probe)
    {
        *c = probe;
        let count = Quantity::Expr(q);
        return Some(Effect::GainLife {
            who: PlayerRef::You,
            amount: if n == 1 {
                count
            } else {
                Quantity::Expr(QuantityExpr::Times(Box::new(count), n))
            },
        });
    }
    // "you and target opponent each draw a card" (Loran of the Third Path).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if probe.lit("you and ")
        && let Some(t) = target(&mut probe, ctx)
        && probe.lit(" each draw ")
        && let Some(n) = draw_amount(&mut probe)
    {
        *c = probe;
        let draw = |who| Effect::Draw {
            who,
            amount: Quantity::Fixed(n),
        };
        return Some(Effect::Seq(vec![
            draw(PlayerRef::You),
            draw(PlayerRef::Target(t)),
        ]));
    }
    ctx.targets.truncate(mark);
    // "you and target opponent each create a tapped powerstone token"
    // (Thran Spider; CR 111.2: each creates and controls its own token).
    let mut probe = *c;
    if probe.lit("you and ")
        && let Some(t) = target(&mut probe, ctx)
        && probe.lit(" each create ")
        && let Some(theirs) = others_create(probe.s, &PlayerRef::Target(t), ctx)
        && let Effect::CreateToken {
            token,
            count,
            tapped,
            ..
        } = &theirs
    {
        let mine = Effect::CreateToken {
            token: token.clone(),
            count: count.clone(),
            controller: PlayerRef::You,
            attacking: false,
            tapped: *tapped,
            remember: None,
        };
        c.s = "";
        return Some(Effect::Seq(vec![mine, theirs]));
    }
    ctx.targets.truncate(mark);
    // "target player can't play lands this turn" (Solfatara; CR 305.2b).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if let Some(who) = player(&mut probe, ctx)
        && probe.lit(" can't play lands this turn")
    {
        *c = probe;
        return Some(Effect::PlayerRule {
            who,
            rule: PlayerRuleKind::CantPlayLands,
            until_end_of_turn: true,
            for_rest_of_game: false,
        });
    }
    ctx.targets.truncate(mark);
    // "you may play an additional land this turn" (Explore; CR 305.2).
    if c.lit("you may play an additional land this turn") {
        return Some(Effect::PlayerRule {
            who: PlayerRef::You,
            rule: PlayerRuleKind::AdditionalLands(1),
            until_end_of_turn: true,
            for_rest_of_game: false,
        });
    }
    if c.lit("each player mills ") {
        let n = c.number()?;
        return (c.lit(" cards") || c.lit(" card")).then(|| Effect::ForEachPlayer {
            players: PlayerRel::Any,
            effect: Box::new(Effect::Mill {
                who: PlayerRef::Each,
                count: Quantity::Fixed(n),
                remember: None,
            }),
        });
    }
    if c.lit("draw x cards") {
        return Some(Effect::Draw {
            who: PlayerRef::You,
            amount: Quantity::Expr(QuantityExpr::X),
        });
    }
    if c.lit("draw ") {
        let n = draw_amount(c)?;
        let draw = Effect::Draw {
            who: PlayerRef::You,
            amount: Quantity::Fixed(n),
        };
        // "draw two cards and you lose 2 life" (Night's Whisper).
        let mut probe = *c;
        if (probe.lit(" and you lose ") || probe.lit(" and lose "))
            && let Some(m) = probe.number()
            && probe.lit(" life")
        {
            *c = probe;
            return Some(Effect::Seq(vec![
                draw,
                Effect::LoseLife {
                    who: PlayerRef::You,
                    amount: Quantity::Fixed(m),
                },
            ]));
        }
        return Some(draw);
    }
    // CR 104.2a, 104.3a.
    if c.lit("you win the game") {
        return Some(Effect::WinGame(PlayerRef::You));
    }
    if c.lit("you lose the game") {
        return Some(Effect::LoseGame(PlayerRef::You));
    }
    // "that player draws an additional card" (Howling Mine, CR 504.1).
    if c.lit("that player draws ") {
        let n = if c.lit("an additional card") {
            1
        } else if let Some(n) = {
            let mut p = *c;
            p.number()
                .filter(|_| p.lit(" additional cards"))
                .inspect(|_| *c = p)
        } {
            n
        } else {
            // "that player draws a card" (Horn of Greed).
            draw_amount(c)?
        };
        return Some(Effect::Draw {
            who: PlayerRef::Triggering,
            amount: Quantity::Fixed(n),
        });
    }
    // "each player draws a card and loses 1 life" (Stormfist Crusader).
    let mut probe = *c;
    if let Some(players) = if probe.lit("each player draws ") {
        Some(PlayerRel::Any)
    } else if probe.lit("each opponent draws ") {
        Some(PlayerRel::Opponent)
    } else {
        None
    } && let Some(d) = draw_amount(&mut probe)
        && probe.lit(" and loses ")
        && let Some(n) = probe.number()
        && probe.lit(" life")
    {
        *c = probe;
        return Some(Effect::ForEachPlayer {
            players,
            effect: Box::new(Effect::Seq(vec![
                Effect::Draw {
                    who: PlayerRef::Each,
                    amount: Quantity::Fixed(d),
                },
                Effect::LoseLife {
                    who: PlayerRef::Each,
                    amount: Quantity::Fixed(n),
                },
            ])),
        });
    }
    // "each opponent gets a poison counter" (CR 122.1f).
    if c.lit("each opponent gets ") {
        let n = c.number()?;
        if !(c.lit(" poison counters") || c.lit(" poison counter")) {
            return None;
        }
        return Some(Effect::ForEachPlayer {
            players: PlayerRel::Opponent,
            effect: Box::new(Effect::GetPoison {
                who: PlayerRef::Each,
                count: Quantity::Fixed(n),
            }),
        });
    }
    // "double the number of +1/+1 counters on ~" (CR 701.10e): put that many
    // more on it.
    let mut probe = *c;
    if probe.lit("double the number of ")
        && let Some(counter) = counter_kind(&mut probe)
        && probe.lit(" counters on ~")
    {
        *c = probe;
        return Some(Effect::PutCounters {
            what: ObjectSet::One(ObjectRef::This),
            counter,
            amount: Quantity::Expr(QuantityExpr::CountersOn {
                what: ObjectRef::This,
                counter,
            }),
        });
    }
    // "amass zombies 2" (CR 701.47a).
    let mut probe = *c;
    if probe.lit("amass ")
        && let Some((subtype, true)) = creature_type(&mut probe)
        && probe.lit(" ")
        && let Some(amount) = x_or_number(&mut probe)
    {
        *c = probe;
        return Some(Effect::Amass { subtype, amount });
    }
    // "adapt 2" (CR 701.46a).
    let mut probe = *c;
    if probe.lit("adapt ")
        && let Some(n) = probe.number()
        && let Ok(n) = u32::try_from(n)
    {
        *c = probe;
        return Some(Effect::Adapt(n));
    }
    if c.lit("each opponent loses ") {
        // "each opponent loses that much life" (Sanguine Bond's kin).
        let amount = if c.lit("that much") {
            Quantity::Expr(QuantityExpr::TriggeringAmount)
        } else {
            Quantity::Fixed(c.number()?)
        };
        return c.lit(" life").then(|| Effect::ForEachPlayer {
            players: PlayerRel::Opponent,
            effect: Box::new(Effect::LoseLife {
                who: PlayerRef::Each,
                amount,
            }),
        });
    }
    if c.lit("each opponent mills ") {
        let n = c.number()?;
        return (c.lit(" cards") || c.lit(" card")).then(|| Effect::ForEachPlayer {
            players: PlayerRel::Opponent,
            effect: Box::new(Effect::Mill {
                who: PlayerRef::Each,
                count: Quantity::Fixed(n),
                remember: None,
            }),
        });
    }
    if c.lit("each player loses ") {
        let n = c.number()?;
        return c.lit(" life").then(|| Effect::ForEachPlayer {
            players: PlayerRel::Any,
            effect: Box::new(Effect::LoseLife {
                who: PlayerRef::Each,
                amount: Quantity::Fixed(n),
            }),
        });
    }
    if c.lit("each opponent gains ") {
        let n = c.number()?;
        return c.lit(" life").then(|| Effect::ForEachPlayer {
            players: PlayerRel::Opponent,
            effect: Box::new(Effect::GainLife {
                who: PlayerRef::Each,
                amount: Quantity::Fixed(n),
            }),
        });
    }
    if c.lit("each opponent discards ") {
        let n = draw_amount(c)?;
        return Some(Effect::ForEachPlayer {
            players: PlayerRel::Opponent,
            effect: Box::new(Effect::Discard {
                who: PlayerRef::Each,
                what: DiscardSpec::Chosen {
                    count: Quantity::Fixed(n),
                    filter: ObjectFilter::default(),
                },
            }),
        });
    }
    if c.lit("each player discards ") {
        let n = draw_amount(c)?;
        return Some(Effect::ForEachPlayer {
            players: PlayerRel::Any,
            effect: Box::new(Effect::Discard {
                who: PlayerRef::Each,
                what: DiscardSpec::Chosen {
                    count: Quantity::Fixed(n),
                    filter: ObjectFilter::default(),
                },
            }),
        });
    }
    if c.lit("each player draws ") {
        let n = draw_amount(c)?;
        return Some(Effect::ForEachPlayer {
            players: PlayerRel::Any,
            effect: Box::new(Effect::Draw {
                who: PlayerRef::Each,
                amount: Quantity::Fixed(n),
            }),
        });
    }
    if c.lit("search your library for ") {
        return search(c);
    }
    if c.lit("create a number of ") || c.lit("you create a number of ") {
        return tokens_equal_to(c, ctx);
    }
    if c.lit("create ") || c.lit("you create ") {
        let x = c.word("x");
        let n = if x { 2 } else { c.number()? };
        if !c.lit(" ") {
            return None;
        }
        // "create thirteen tapped 2/2 black Zombie creature tokens".
        let tapped_token = c.lit("tapped ");
        // "a 1/1 white Soldier creature token [with flying]" (CR 111.4).
        let mut probe = *c;
        if let Some(token) = creature_token(&mut probe, n != 1) {
            // "… for each +1/+1 counter on ~" (Hangarback Walker), "… for
            // each creature you control".
            let mut count = if x {
                Quantity::Expr(QuantityExpr::X)
            } else {
                Quantity::Fixed(n)
            };
            if n == 1 {
                let mut each = probe;
                if each.lit(" for each +1/+1 counter on ~") {
                    count = Quantity::Expr(QuantityExpr::CountersOn {
                        what: ObjectRef::This,
                        counter: CounterKind::PlusOne,
                    });
                    probe = each;
                } else if each.lit(" for each ")
                    && let Some((f, false)) = filter(&mut each)
                {
                    count = Quantity::Expr(QuantityExpr::Count(f));
                    probe = each;
                }
            }
            // "… token that's tapped and attacking" (CR 508.4): its
            // controller chooses what it attacks.
            let attacking = !tapped_token
                && (probe.lit(" that's tapped and attacking")
                    || probe.lit(" that are tapped and attacking"));
            *c = probe;
            return Some(Effect::CreateToken {
                token,
                count,
                controller: PlayerRef::You,
                attacking,
                tapped: attacking || tapped_token,
                remember: None,
            });
        }
        let name = [
            "treasure",
            "clue",
            "food",
            "blood",
            "gold",
            "powerstone",
            "lander",
        ]
        .iter()
        .find(|t| c.word(t))?;
        // " tokens" first: " token" is its prefix.
        if !(c.lit(" tokens") || c.lit(" token")) {
            return None;
        }
        let mut cap = name.to_string();
        cap[..1].make_ascii_uppercase();
        // "create a Treasure token for each land you control" (Brass's
        // Bounty reads "for each land you control, create a Treasure token").
        let mut each = *c;
        let per = if n == 1
            && !x
            && each.lit(" for each ")
            && let Some((f, false)) = filter(&mut each)
            && f.zone.is_none()
        {
            *c = each;
            Some(f)
        } else {
            None
        };
        return Some(Effect::CreateToken {
            token: TokenSpec::Predefined(cap),
            count: if let Some(f) = per {
                Quantity::Expr(QuantityExpr::Count(f))
            } else if x {
                Quantity::Expr(QuantityExpr::X)
            } else {
                Quantity::Fixed(n)
            },
            controller: PlayerRef::You,
            attacking: false,
            // "create two tapped Treasure tokens" (CR 111.4).
            tapped: tapped_token,
            remember: None,
        });
    }
    if c.word("proliferate") {
        return Some(Effect::Proliferate);
    }
    // "bolster N" (CR 701.39a).
    let mut probe = *c;
    if probe.lit("bolster ")
        && let Some(n) = (if probe.word("x") {
            Some(Quantity::Expr(QuantityExpr::X))
        } else {
            probe.number().map(Quantity::Fixed)
        })
    {
        *c = probe;
        return Some(Effect::PutCounters {
            what: ObjectSet::ChosenFrom {
                who: PlayerRef::You,
                zone: ZoneName::Battlefield,
                filter: ObjectFilter {
                    types: vec!["creature".into()],
                    least_toughness: true,
                    ..ObjectFilter::default()
                },
                count: Quantity::Fixed(1),
            },
            counter: CounterKind::PlusOne,
            amount: n,
        });
    }
    // CR 701.48a.
    if c.word("learn") {
        return Some(Effect::Learn);
    }
    // "mill four cards" (CR 701.17a).
    let mut probe = *c;
    if probe.lit("mill ")
        && let Some(count) = x_or_number(&mut probe)
        && (probe.lit(" cards") || probe.lit(" card"))
    {
        *c = probe;
        return Some(Effect::Mill {
            who: PlayerRef::You,
            count,
            remember: None,
        });
    }
    let mark = ctx.targets.len();
    let mut probe = *c;
    if probe.lit("look at the top card of ")
        && let Some(t) = target(&mut probe, ctx)
        && probe.lit("'s library")
        && matches!(
            ctx.targets.get(usize::from(t)).map(|s| &s.what),
            Some(TargetKind::Player(_))
        )
    {
        *c = probe;
        return Some(Effect::LookAtTop {
            who: PlayerRef::Target(t),
            count: Quantity::Fixed(1),
            take: None,
            rest: RestOrder::TopAnyOrder,
        });
    }
    ctx.targets.truncate(mark);
    if c.lit("prevent all combat damage that would be dealt this turn") {
        return Some(Effect::PreventAllCombatDamage);
    }
    if c.lit("prevent all combat damage that would be dealt to players this turn") {
        return Some(Effect::PreventAllCombatDamageToPlayers);
    }
    // "prevent all combat damage that would be dealt by target attacking
    // creature this turn" (Restrain; CR 615.1a): the creature has the
    // prevention until end of turn.
    let mark = ctx.targets.len();
    let mut probe = *c;
    if probe.lit("prevent all combat damage that would be dealt by ")
        && probe.s.starts_with("target ")
        && let Some(t) = target(&mut probe, ctx)
        && probe.lit(" this turn")
    {
        *c = probe;
        return Some(Effect::GainAbility {
            what: ObjectSet::One(ObjectRef::Target(t)),
            ability: Box::new(Ability::Static(StaticAbility {
                effect: StaticEffect::Rule(RuleMod::PreventAllCombatDamageByThis),
                condition: None,
            })),
            permanent: false,
        });
    }
    ctx.targets.truncate(mark);
    // "untap target attacking creature. prevent all combat damage that
    // would be dealt to and dealt by that creature this turn" (Maze of Ith;
    // CR 615.1a): both preventions on the creature until end of turn.
    let mut probe = *c;
    if probe.lit(
        "prevent all combat damage that would be dealt to and dealt by that creature this turn",
    ) && let Some(last) = ctx.targets.len().checked_sub(1)
        && let Ok(t) = u8::try_from(last)
    {
        *c = probe;
        let grant = |rule| Effect::GainAbility {
            what: ObjectSet::One(ObjectRef::Target(t)),
            ability: Box::new(Ability::Static(StaticAbility {
                effect: StaticEffect::Rule(rule),
                condition: None,
            })),
            permanent: false,
        };
        return Some(Effect::Seq(vec![
            grant(RuleMod::PreventAllCombatDamageToThis),
            grant(RuleMod::PreventAllCombatDamageByThis),
        ]));
    }
    // "prevent all combat damage that would be dealt to and dealt by ~ this
    // turn" (Moonlight Geist; CR 615.1a): both preventions on itself.
    if c.lit("prevent all combat damage that would be dealt to and dealt by ~ this turn") {
        let grant = |rule| Effect::GainAbility {
            what: ObjectSet::One(ObjectRef::This),
            ability: Box::new(Ability::Static(StaticAbility {
                effect: StaticEffect::Rule(rule),
                condition: None,
            })),
            permanent: false,
        };
        return Some(Effect::Seq(vec![
            grant(RuleMod::PreventAllCombatDamageToThis),
            grant(RuleMod::PreventAllCombatDamageByThis),
        ]));
    }
    // "prevent the next 3 damage that would be dealt to any target this
    // turn", "prevent all damage that would be dealt to target creature this
    // turn" (CR 615.7).
    let mark = ctx.targets.len();
    let mut probe = *c;
    let amount = if probe.lit("prevent the next ") {
        probe
            .number()
            .filter(|_| probe.lit(" damage that would be dealt to "))
            .map(|n| Some(Quantity::Fixed(n)))
    } else if probe.lit("prevent all damage that would be dealt to ") {
        Some(None)
    } else {
        None
    };
    if let Some(amount) = amount
        && let Some(target) = target(&mut probe, ctx)
        && probe.lit(" this turn")
    {
        *c = probe;
        return Some(Effect::PreventDamage { target, amount });
    }
    ctx.targets.truncate(mark);
    // "target creature you control deals damage equal to its power to
    // target creature you don't control" (bite).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if let Some(from) = target(&mut probe, ctx)
        && probe.lit(" deals damage equal to its power to ")
        && let Some(to) = target(&mut probe, ctx)
    {
        *c = probe;
        return Some(Effect::DealDamageFrom {
            from: ObjectRef::Target(from),
            to: Recipient::Target(to),
            amount: Quantity::Expr(QuantityExpr::PowerOf(ObjectRef::Target(from))),
        });
    }
    ctx.targets.truncate(mark);
    // "target creature deals damage to itself equal to its power"
    // (Repentance; CR 120.3).
    let mut probe = *c;
    if let Some(t) = target(&mut probe, ctx)
        && probe.lit(" deals damage to itself equal to its power")
    {
        *c = probe;
        return Some(Effect::DealDamageFrom {
            from: ObjectRef::Target(t),
            to: Recipient::Target(t),
            amount: Quantity::Expr(QuantityExpr::PowerOf(ObjectRef::Target(t))),
        });
    }
    ctx.targets.truncate(mark);
    if let Some(e) = fight(c, ctx) {
        return Some(e);
    }
    // "it explores", "target creature you control explores" (CR 701.44a).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if let Some(what) = objects(&mut probe, ctx)
        && probe.lit(" explores")
        && (probe.done() || (probe.lit(" again") && probe.done()))
    {
        *c = probe;
        return Some(Effect::Explore(what));
    }
    ctx.targets.truncate(mark);
    // "target creature you control gains protection from the color of your
    // choice until end of turn" (Mother of Runes; CR 702.16a).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if let Some(what) = objects(&mut probe, ctx)
        && let Some(spec) = if probe
            .lit(" gains protection from the color of your choice until end of turn")
            || probe.lit(" gain protection from the color of your choice until end of turn")
        {
            Some(ChoiceSpec::Color)
        } else if probe.lit(
            " gains protection from colorless or from the color of your choice until end of turn",
        ) {
            // Giver of Runes (CR 702.16a, 105.2c).
            Some(ChoiceSpec::ColorOrColorless)
        } else {
            None
        }
    {
        *c = probe;
        return Some(Effect::Seq(vec![
            Effect::Choose {
                what: spec,
                store: "protection_color".into(),
            },
            Effect::ProtectionFromChosenColor {
                what,
                store: "protection_color".into(),
                kind: crate::ir::ChosenColorKind::Protection,
            },
        ]));
    }
    ctx.targets.truncate(mark);
    // "that creature doesn't untap during its controller's next untap step",
    // "those creatures don't untap during their controllers' next untap
    // steps" (CR 502.3).
    for (subject, tail) in [
        (
            "that creature",
            " doesn't untap during its controller's next untap step",
        ),
        (
            "that permanent",
            " doesn't untap during its controller's next untap step",
        ),
        (
            "it",
            " doesn't untap during its controller's next untap step",
        ),
        (
            "those creatures",
            " don't untap during their controllers' next untap steps",
        ),
        (
            "those creatures",
            " don't untap during their controller's next untap step",
        ),
        (
            "those permanents",
            " don't untap during their controllers' next untap steps",
        ),
    ] {
        let mut probe = *c;
        let who = match ctx.last() {
            Some(t) => Some(ObjectRef::Target(t)),
            // "tap that creature. it doesn't untap …" (Kashi-Tribe Warriors).
            None if ctx.about_other => Some(ObjectRef::Triggering),
            // "whenever ~ blocks a creature, that creature doesn't untap …"
            // (Wall of Frost): the triggering object, as elsewhere.
            None if ctx.trigger && subject.starts_with("that ") => Some(ObjectRef::Triggering),
            None => None,
        };
        if probe.lit(subject)
            && probe.lit(tail)
            && let Some(who) = who
        {
            *c = probe;
            return Some(Effect::DoesntUntapNext(ObjectSet::One(who)));
        }
    }
    if c.lit("~ doesn't untap during your next untap step") {
        return Some(Effect::DoesntUntapNext(ObjectSet::One(ObjectRef::This)));
    }
    // "look at a card at random in target player's hand" (Urza's Bauble).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if probe.lit("look at a card at random in ")
        && let Some(t) = target(&mut probe, ctx)
        && probe.lit("'s hand")
    {
        *c = probe;
        return Some(Effect::LookAtRandomCard(PlayerRef::Target(t)));
    }
    ctx.targets.truncate(mark);
    // "switch target creature's power and toughness until end of turn"
    // (CR 613.4d).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if probe.lit("switch ")
        && let Some(what) = objects(&mut probe, ctx)
        && probe.lit("'s power and toughness until end of turn")
    {
        *c = probe;
        return Some(Effect::SwitchPt(what));
    }
    ctx.targets.truncate(mark);
    // "investigate" (CR 701.16a): create a Clue token.
    if c.word("investigate") {
        let n = if c.lit(" twice") { 2 } else { 1 };
        return Some(Effect::CreateToken {
            token: TokenSpec::Predefined("Clue".into()),
            count: Quantity::Fixed(n),
            controller: PlayerRef::You,
            attacking: false,
            tapped: false,
            remember: None,
        });
    }
    // "gain control of target creature [until end of turn]" (CR 613.1b).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if probe.lit("gain control of ")
        && let Some(what) = objects(&mut probe, ctx)
    {
        let until_end_of_turn = probe.lit(" until end of turn");
        *c = probe;
        return Some(Effect::GainControl {
            what,
            until_end_of_turn,
            to: None,
        });
    }
    ctx.targets.truncate(mark);
    // "target creature gets +x/+0 until end of turn" (Blazing Shoal).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if let Some(what) = objects(&mut probe, ctx)
        && (probe.lit(" gets ") || probe.lit(" get "))
        && let Some(both) = if probe.lit("+x/+0 until end of turn") {
            Some(false)
        } else if probe.lit("+x/+x until end of turn") {
            Some(true)
        } else {
            None
        }
    {
        *c = probe;
        return Some(Effect::Pump {
            what,
            power: Quantity::Expr(QuantityExpr::X),
            toughness: if both {
                Quantity::Expr(QuantityExpr::X)
            } else {
                Quantity::Fixed(0)
            },
        });
    }
    ctx.targets.truncate(mark);
    // "<objects> get(s) +N/+M [and gain(s) <keyword>] until end of turn";
    // "up to two target creatures each get +2/+2" (Nahiri's Stoneblades).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if let Some(what) = objects(&mut probe, ctx)
        && (probe.lit(" gets ") || probe.lit(" get ") || probe.lit(" each get "))
        && let Some((power, toughness)) = if probe.lit("+x/+0") {
            Some((Quantity::Expr(QuantityExpr::X), Quantity::Fixed(0)))
        } else if probe.lit("+x/+x") {
            Some((
                Quantity::Expr(QuantityExpr::X),
                Quantity::Expr(QuantityExpr::X),
            ))
        } else if probe.lit("-x/-x") {
            // "each creature gets -x/-x until end of turn" (CR 107.3).
            let neg =
                || Quantity::Expr(QuantityExpr::Neg(Box::new(Quantity::Expr(QuantityExpr::X))));
            Some((neg(), neg()))
        } else {
            pt_mod(&mut probe)
                .map(|(p, t)| (Quantity::Fixed(i64::from(p)), Quantity::Fixed(i64::from(t))))
        }
    {
        // "… until end of turn for each artifact you control": the count is
        // taken once, as it resolves (CR 608.2h).
        let mut each = probe;
        if let (Quantity::Fixed(p), Quantity::Fixed(t)) = (&power, &toughness)
            && each.lit(" until end of turn for each ")
            && let Some(q) = for_each_qty(&mut each)
        {
            let per = |n: i64| {
                if n == 0 {
                    Quantity::Fixed(0)
                } else {
                    Quantity::Expr(QuantityExpr::Times(Box::new(Quantity::Expr(q.clone())), n))
                }
            };
            *c = each;
            return Some(Effect::Pump {
                what,
                power: per(*p),
                toughness: per(*t),
            });
        }
        // "target creature gets +1/+1 for each creature you control and
        // gains trample until end of turn" (Chorus of Might): counted once,
        // as it resolves (CR 608.2h).
        let mut each = probe;
        if let (Quantity::Fixed(p), Quantity::Fixed(t)) = (&power, &toughness)
            && each.lit(" for each ")
            && let Some(q) = for_each_qty(&mut each)
            && (each.lit(" and gains ") || each.lit(" and gain "))
            && let Some(keywords) = keyword_list(&mut each)
            && each.lit(" until end of turn")
        {
            let per = |n: i64| {
                if n == 0 {
                    Quantity::Fixed(0)
                } else {
                    Quantity::Expr(QuantityExpr::Times(Box::new(Quantity::Expr(q.clone())), n))
                }
            };
            *c = each;
            let mut all = vec![Effect::Pump {
                what: what.clone(),
                power: per(*p),
                toughness: per(*t),
            }];
            all.extend(keywords.into_iter().map(|keyword| Effect::GainKeyword {
                what: what.clone(),
                keyword,
            }));
            return Some(Effect::Seq(all));
        }
        let pump = Effect::Pump {
            what: what.clone(),
            power,
            toughness,
        };
        if probe.lit(" until end of turn") {
            *c = probe;
            return Some(pump);
        }
        if (probe.lit(" and gains ") || probe.lit(" and gain "))
            && let Some(keywords) = keyword_list(&mut probe)
            && probe.lit(" until end of turn")
        {
            *c = probe;
            let mut all = vec![pump];
            all.extend(keywords.into_iter().map(|keyword| Effect::GainKeyword {
                what: what.clone(),
                keyword,
            }));
            return Some(Effect::Seq(all));
        }
    }
    ctx.targets.truncate(mark);
    // "All creatures able to block target creature this turn do so"
    // (Taunting Challenge): Lure's requirement until end of turn (CR 509.1c).
    let mut lure = *c;
    if lure.lit("all creatures able to block ") {
        if let Some(what) = objects(&mut lure, ctx)
            && lure.lit(" this turn do so")
        {
            *c = lure;
            return Some(Effect::GainAbility {
                what,
                ability: Box::new(Ability::Static(StaticAbility {
                    effect: StaticEffect::Rule(RuleMod::AllAbleBlockIt),
                    condition: None,
                })),
                permanent: false,
            });
        }
        ctx.targets.truncate(mark);
    }
    // "target creature must be blocked this turn if able" (CR 509.1c): the
    // static "must be blocked if able" until end of turn (CR 611.2a).
    let mark = ctx.targets.len();
    let mut probe = *c;
    if let Some(what) = objects(&mut probe, ctx)
        && probe.lit(" must be blocked this turn if able")
    {
        *c = probe;
        return Some(Effect::GainAbility {
            what,
            ability: Box::new(Ability::Static(StaticAbility {
                effect: StaticEffect::Rule(RuleMod::MustBeBlocked),
                condition: None,
            })),
            permanent: false,
        });
    }
    ctx.targets.truncate(mark);
    // "<objects> can't block this turn" / "can't be blocked this turn".
    let mut probe = *c;
    if let Some(what) = objects(&mut probe, ctx) {
        for (phrase, keyword) in [
            (" can't block this turn", Keyword::CantBlock),
            (" can't be blocked this turn", Keyword::CantBeBlocked),
            (
                " can block an additional creature this turn",
                Keyword::CanBlockAdditional,
            ),
            (
                " can block any number of creatures this turn",
                Keyword::CanBlockAnyNumber,
            ),
        ] {
            let mut p2 = probe;
            // "~ can't be blocked this turn except by creatures with haste"
            // (Gingerbrute): the static "can't be blocked except by …" until
            // end of turn (CR 509.1b, 611.2a).
            if keyword == Keyword::CantBeBlocked && p2.lit(" can't be blocked this turn except by ")
            {
                let end = p2.s.find('.').unwrap_or(p2.s.len());
                let rule = static_line(&format!("~ can't be blocked except by {}", &p2.s[..end]));
                if let Some(
                    ability @ Ability::Static(StaticAbility {
                        effect: StaticEffect::Rule(RuleMod::CantBeBlockedExceptBy(_)),
                        condition: None,
                    }),
                ) = rule
                {
                    p2.s = &p2.s[end..];
                    *c = p2;
                    return Some(Effect::GainAbility {
                        what: what.clone(),
                        ability: Box::new(ability),
                        permanent: false,
                    });
                }
                p2 = probe;
            }
            if p2.lit(phrase) {
                *c = p2;
                return Some(Effect::GainKeyword {
                    what: what.clone(),
                    keyword,
                });
            }
        }
    }
    ctx.targets.truncate(mark);
    if let Some(e) = lose_keywords_eot(c, ctx) {
        return Some(e);
    }
    // "that creature gains haste" with no duration (it lasts, CR 611.2a).
    let mut probe = *c;
    if let Some(what) = objects(&mut probe, ctx)
        && matches!(what, ObjectSet::One(_))
        && (probe.lit(" gains ") || probe.lit(" gain "))
        && let Some(mut keywords) = keyword_list(&mut probe)
        && keywords.len() == 1
        && probe.done()
    {
        *c = probe;
        return Some(Effect::GainKeywordForever {
            what,
            keyword: keywords.remove(0),
        });
    }
    ctx.targets.truncate(mark);
    // "<objects> gain(s) <keyword>[, <keyword>, and <keyword>] until end of turn"
    let mut probe = *c;
    if let Some(what) = objects(&mut probe, ctx)
        && (probe.lit(" gains ") || probe.lit(" gain "))
        && let Some(mut keywords) = keyword_list(&mut probe)
        && probe.lit(" until end of turn")
    {
        *c = probe;
        if keywords.len() == 1 {
            let keyword = keywords.remove(0);
            return Some(Effect::GainKeyword { what, keyword });
        }
        return Some(Effect::Seq(
            keywords
                .into_iter()
                .map(|keyword| Effect::GainKeyword {
                    what: what.clone(),
                    keyword,
                })
                .collect(),
        ));
    }
    ctx.targets.truncate(mark);
    // "~ becomes prepared" (CR 722.3a).
    if c.lit("~ becomes prepared")
        || (ctx.targets.is_empty() && !ctx.about_other && c.lit("it becomes prepared"))
    {
        return Some(Effect::BecomePrepared(ObjectSet::One(ObjectRef::This)));
    }
    // "target creature phases out" (CR 702.26).
    let mut probe = *c;
    if let Some(what) = objects(&mut probe, ctx)
        && (probe.lit(" phases out") || probe.lit(" phase out"))
    {
        *c = probe;
        return Some(Effect::PhaseOut { what });
    }
    ctx.targets.truncate(mark);
    // "<player> draws/gains/loses …"
    let mut probe = *c;
    if let Some(who) = player(&mut probe, ctx) {
        let e = if who != PlayerRef::You && probe.lit(" discards x cards at random") {
            // "target player discards x cards at random" (Mind Twist;
            // CR 701.9b, 107.3a).
            Some(Effect::Discard {
                who: who.clone(),
                what: DiscardSpec::Random(Quantity::Expr(QuantityExpr::X)),
            })
        } else if who != PlayerRef::You && probe.lit(" discards ") {
            draw_amount(&mut probe).map(|n| Effect::Discard {
                who: who.clone(),
                what: DiscardSpec::Chosen {
                    count: Quantity::Fixed(n),
                    filter: ObjectFilter::default(),
                },
            })
        } else if who != PlayerRef::You && probe.lit(" gets ") {
            // "defending player gets a poison counter" (CR 122.1f).
            probe.number().and_then(|n| {
                (probe.lit(" poison counters") || probe.lit(" poison counter")).then(|| {
                    Effect::GetPoison {
                        who: who.clone(),
                        count: Quantity::Fixed(n),
                    }
                })
            })
        } else if probe.lit(" mills cards equal to ") {
            equal_qty(&mut probe, ctx).map(|count| Effect::Mill {
                who: who.clone(),
                count,
                remember: None,
            })
        } else if probe.lit(" creates ") {
            // "target player creates two treasure tokens" (CR 111.2: that
            // player creates and controls them).
            let made = others_create(probe.s, &who, ctx);
            if made.is_some() {
                probe.s = "";
            }
            made
        } else if probe.lit(" mills half their library, rounded down") {
            // Traumatize (CR 701.17a, 107.1a).
            Some(Effect::Mill {
                who: who.clone(),
                count: Quantity::Expr(QuantityExpr::HalfRoundedDown(Box::new(Quantity::Expr(
                    QuantityExpr::CardsInLibrary(who.clone()),
                )))),
                remember: None,
            })
        } else if probe.lit(" mills that many cards") {
            // "that player mills that many cards": the life lost (The Master
            // of Lake-town; CR 701.17a).
            Some(Effect::Mill {
                who: who.clone(),
                count: Quantity::Expr(QuantityExpr::TriggeringAmount),
                remember: None,
            })
        } else if probe.lit(" mills twice x cards") {
            // "target player mills twice x cards" (Drown in Dreams; CR 107.3a).
            Some(Effect::Mill {
                who: who.clone(),
                count: Quantity::Expr(QuantityExpr::Times(
                    Box::new(Quantity::Expr(QuantityExpr::X)),
                    2,
                )),
                remember: None,
            })
        } else if probe.lit(" mills x cards") {
            Some(Effect::Mill {
                who: who.clone(),
                count: Quantity::Expr(QuantityExpr::X),
                remember: None,
            })
        } else if probe.lit(" mills ") {
            let n = probe.number()?;
            (probe.lit(" cards") || probe.lit(" card")).then(|| Effect::Mill {
                who: who.clone(),
                count: Quantity::Fixed(n),
                remember: None,
            })
        } else if probe.lit(" draws cards equal to ") || probe.lit(" draw cards equal to ") {
            equal_qty(&mut probe, ctx).map(|amount| Effect::Draw {
                who: who.clone(),
                amount,
            })
        } else if who != PlayerRef::You && probe.lit(" scries ") {
            // "target player scries x" (Kozilek's Command; CR 701.22a).
            if probe.word("x") {
                Some(Quantity::Expr(QuantityExpr::X))
            } else {
                probe.number().map(Quantity::Fixed)
            }
            .map(|amount| Effect::Scry {
                who: who.clone(),
                amount,
            })
        } else if probe.lit(" draws x cards") || probe.lit(" draw x cards") {
            Some(Effect::Draw {
                who: who.clone(),
                amount: Quantity::Expr(QuantityExpr::X),
            })
        } else if probe.lit(" draws ") || probe.lit(" draw ") {
            draw_amount(&mut probe).map(|n| {
                let draw = Effect::Draw {
                    who: who.clone(),
                    amount: Quantity::Fixed(n),
                };
                // "target player draws two cards and loses 2 life".
                let mut p2 = probe;
                if (p2.lit(" and loses ") || p2.lit(" and you lose ") || p2.lit(" and lose "))
                    && let Some(m) = p2.number()
                    && p2.lit(" life")
                {
                    probe = p2;
                    Effect::Seq(vec![
                        draw,
                        Effect::LoseLife {
                            who: who.clone(),
                            amount: Quantity::Fixed(m),
                        },
                    ])
                } else {
                    draw
                }
            })
        } else if probe.lit(" gains life equal to its power") {
            let t = ctx.last()?;
            Some(Effect::GainLife {
                who: who.clone(),
                amount: Quantity::Expr(crate::ir::QuantityExpr::PowerOf(ObjectRef::Target(t))),
            })
        } else if probe.lit(" gains life equal to ") || probe.lit(" gain life equal to ") {
            equal_qty(&mut probe, ctx).map(|amount| Effect::GainLife {
                who: who.clone(),
                amount,
            })
        } else if probe.lit(" loses life equal to ") || probe.lit(" lose life equal to ") {
            equal_qty(&mut probe, ctx).map(|amount| Effect::LoseLife {
                who: who.clone(),
                amount,
            })
        } else if probe.lit(" gains ") || probe.lit(" gain ") {
            let amount = if probe.lit("that much") {
                Quantity::Expr(QuantityExpr::TriggeringAmount)
            } else {
                x_or_number(&mut probe)?
            };
            probe.lit(" life").then(|| Effect::GainLife {
                who: who.clone(),
                amount,
            })
        } else if probe.lit(" loses ") || probe.lit(" lose ") {
            // "you lose half your life, rounded up" (Infernal Contract;
            // CR 107.1a).
            if probe.lit("half your life, rounded up") || probe.lit("half their life, rounded up") {
                *c = probe;
                return Some(Effect::LoseLife {
                    who: who.clone(),
                    amount: Quantity::Expr(QuantityExpr::HalfRoundedUp(Box::new(Quantity::Expr(
                        QuantityExpr::LifeOf(who.clone()),
                    )))),
                });
            }
            // "target opponent loses that much life" (Vito): the life the
            // trigger's event gained or lost.
            let amount = if probe.lit("that much") {
                Quantity::Expr(QuantityExpr::TriggeringAmount)
            } else {
                x_or_number(&mut probe)?
            };
            probe.lit(" life").then(|| Effect::LoseLife {
                who: who.clone(),
                amount,
            })
        } else {
            None
        };
        if let Some(e) = e {
            *c = probe;
            return Some(e);
        }
    }
    ctx.targets.truncate(mark);
    None
}

/// "+1/+1", "-1/-1", "charge", … (the counter's name).
fn counter_kind(c: &mut Cur) -> Option<CounterKind> {
    const KINDS: [(&str, CounterKind); 54] = [
        ("flying", CounterKind::KwFlying),
        ("first strike", CounterKind::KwFirstStrike),
        ("double strike", CounterKind::KwDoubleStrike),
        ("deathtouch", CounterKind::KwDeathtouch),
        ("haste", CounterKind::KwHaste),
        ("hexproof", CounterKind::KwHexproof),
        ("indestructible", CounterKind::KwIndestructible),
        ("lifelink", CounterKind::KwLifelink),
        ("menace", CounterKind::KwMenace),
        ("reach", CounterKind::KwReach),
        ("trample", CounterKind::KwTrample),
        ("vigilance", CounterKind::KwVigilance),
        ("depletion", CounterKind::Depletion),
        ("+1/+1", CounterKind::PlusOne),
        ("-1/-1", CounterKind::MinusOne),
        ("-0/-1", CounterKind::MinusZeroOne),
        ("+1/+0", CounterKind::PlusOneZero),
        ("+0/+1", CounterKind::PlusZeroOne),
        ("charge", CounterKind::Charge),
        ("loyalty", CounterKind::Loyalty),
        ("time", CounterKind::Time),
        ("lore", CounterKind::Lore),
        ("age", CounterKind::Age),
        ("luck", CounterKind::Luck),
        ("quest", CounterKind::Quest),
        ("hour", CounterKind::Hour),
        ("growth", CounterKind::Growth),
        ("verse", CounterKind::Verse),
        ("slime", CounterKind::Slime),
        ("credit", CounterKind::Credit),
        ("film", CounterKind::Film),
        ("ki", CounterKind::Ki),
        ("page", CounterKind::Page),
        ("brick", CounterKind::Brick),
        ("fuse", CounterKind::Fuse),
        ("study", CounterKind::Study),
        ("oil", CounterKind::Oil),
        ("book", CounterKind::Book),
        ("spore", CounterKind::Spore),
        ("storage", CounterKind::Storage),
        ("soul", CounterKind::Soul),
        ("bounty", CounterKind::Bounty),
        ("ice", CounterKind::Ice),
        ("flood", CounterKind::Flood),
        ("tide", CounterKind::Tide),
        ("plan", CounterKind::Plan),
        ("doom", CounterKind::Doom),
        ("blood", CounterKind::Blood),
        ("gem", CounterKind::Gem),
        ("coin", CounterKind::Coin),
        ("stun", CounterKind::Stun),
        ("fade", CounterKind::Fade),
        ("shield", CounterKind::Shield),
        ("finality", CounterKind::Finality),
    ];
    KINDS.iter().find(|(w, _)| c.word(w)).map(|(_, k)| *k)
}

/// The quantity after "equal to": "the sacrificed creature's power" (last
/// known information, CR 400.7j, 608.2h), "~'s power", "the number of cards
/// in your hand", "your life total", "the number of creatures you control".
fn equal_qty(c: &mut Cur, ctx: &Ctx) -> Option<Quantity> {
    // "the life lost this way" (Gray Merchant): what the effect's earlier
    // life loss took, which the engine keeps as `life_lost`.
    if c.lit("the life lost this way") {
        return Some(Quantity::Expr(QuantityExpr::Var("life_lost".into())));
    }
    // "1 plus the sacrificed creature's mana value" (Vivien on the Hunt).
    {
        let mut p = *c;
        if let Some(n) = p.number()
            && p.lit(" plus ")
            && let Some(q) = equal_qty(&mut p, ctx)
        {
            *c = p;
            return Some(Quantity::Expr(QuantityExpr::Plus(Box::new(q), n)));
        }
    }
    let mut p = *c;
    let stat = |p: &mut Cur, o: ObjectRef| {
        if p.word("power") {
            Some(QuantityExpr::PowerOf(o))
        } else if p.word("toughness") {
            Some(QuantityExpr::ToughnessOf(o))
        } else if p.lit("mana value") {
            Some(QuantityExpr::ManaValueOf(o))
        } else {
            None
        }
    };
    let e = if ctx.sacrificed_fx && p.lit("that creature's ") {
        stat(&mut p, ObjectRef::Remembered("sacrificed".into()))?
    } else if p.lit("the mana value of the exiled card") {
        // Skyclave Apparition: what its linked ability exiled (CR 607.2a).
        QuantityExpr::ManaValueOf(ObjectRef::Remembered("exiled".into()))
    } else if p.lit("the sacrificed ") {
        let (noun, _) = p.s.split_once("'s ")?;
        if noun.contains(' ') {
            return None;
        }
        p.s = &p.s[noun.len() + 3..];
        stat(&mut p, ObjectRef::Remembered("sacrificed".into()))?
    } else if p.lit("~'s ") {
        stat(&mut p, ObjectRef::This)?
    } else if p.lit("that spell's ")
        && let Some(o) = ctx
            .last()
            // A spell target ("counter target spell … that spell's mana
            // value"); a creature target is not "that spell" (Livaan:
            // "target creature gets +X/+0, where X is that spell's mana
            // value" is the triggering spell's).
            .filter(|&t| {
                matches!(
                    ctx.targets.get(usize::from(t)).map(|s| &s.what),
                    Some(
                        TargetKind::Spell(_)
                            | TargetKind::SpellOrAbility(_)
                            | TargetKind::SpellOrPermanent(_)
                    )
                )
            })
            .map(ObjectRef::Target)
            // "whenever you cast a colorless spell, … where x is that
            // spell's mana value" (Skittering Cicada): the triggering spell.
            .or_else(|| ctx.trigger.then_some(ObjectRef::Triggering))
            .or_else(|| ctx.last().map(ObjectRef::Target))
    {
        stat(&mut p, o)?
    } else if ctx.about_either && ctx.last().is_none() && p.lit("that creature's ") {
        stat(&mut p, ObjectRef::Triggering)?
    } else if p.lit("its ") || p.lit("that creature's ") {
        // The last target, the triggering object, what the cost sacrificed,
        // or the ability's source ("you lose life equal to that creature's
        // toughness": Vendetta; last known information, CR 608.2h). Power
        // is a creature's (CR 208.1), so after "target player" the
        // word "its" is the source (Mortis Dogs: "target player loses life
        // equal to its power").
        let o = if let Some(t) = ctx.last().filter(|&t| {
            !matches!(
                ctx.targets.get(usize::from(t)).map(|s| &s.what),
                Some(TargetKind::Player(_))
            )
        }) {
            ObjectRef::Target(t)
        } else if ctx.about_other {
            ObjectRef::Triggering
        } else if ctx.sacrificed {
            ObjectRef::Remembered("sacrificed".into())
        } else if ctx.trigger || ctx.ability {
            ObjectRef::This
        } else {
            return None;
        };
        stat(&mut p, o)?
    } else if p.lit("the greatest power among ")
        && let Some((f, true)) = filter(&mut p)
    {
        QuantityExpr::GreatestPower {
            filter: f,
            except: None,
        }
    } else if p.lit("the number of +1/+1 counters on ~") {
        QuantityExpr::CountersOn {
            what: ObjectRef::This,
            counter: CounterKind::PlusOne,
        }
    } else if let Some(counter) = {
        // "the number of verse counters on ~" (Yisan).
        let mut q = p;
        q.lit("the number of ")
            .then(|| counter_kind(&mut q))
            .flatten()
            .filter(|_| q.lit(" counters on ~"))
            .inspect(|_| p = q)
    } {
        QuantityExpr::CountersOn {
            what: ObjectRef::This,
            counter,
        }
    } else if p.lit("the number of instant and sorcery spells you've cast this turn") {
        // Rionya (CR 601.2i: a spell is cast once its casting completes).
        QuantityExpr::SpellsCastThisTurn {
            by: PlayerRel::You,
            color: None,
            types: vec!["instant".into(), "sorcery".into()],
        }
    } else if p.lit("the number of times it was kicked")
        || p.lit("the number of times ~ was kicked")
    {
        // Multikicker (CR 702.33c-d).
        QuantityExpr::TimesKicked
    } else if p.lit("twice the number of times it was kicked") {
        QuantityExpr::Times(Box::new(Quantity::Expr(QuantityExpr::TimesKicked)), 2)
    } else if p.lit("the number of opponents you have") {
        QuantityExpr::Opponents
    } else if p.lit("the number of cards in your hand") {
        QuantityExpr::CardsInHand(PlayerRef::You)
    } else if p.lit("the number of cards in that player's hand")
        && let Some(t) = ctx.last()
        && matches!(
            ctx.targets.get(usize::from(t)).map(|s| &s.what),
            Some(TargetKind::Player(_))
        )
    {
        // "~ deals damage to target player equal to the number of cards in
        // that player's hand" (Runeflare Trap): the player last targeted.
        QuantityExpr::CardsInHand(PlayerRef::Target(t))
    } else if p.lit("your life total") {
        QuantityExpr::LifeOf(PlayerRef::You)
    } else if p.lit("the number of basic land types among lands you control") {
        // Domain (CR 207.2c).
        QuantityExpr::Domain
    } else if p.lit("the number of ")
        && let Some((f, true)) = filter(&mut p)
        && !f.this
    {
        // "the number of creatures on the battlefield": every player's.
        if f.controller == PlayerRel::Any && f.zone.is_none() {
            p.lit(" on the battlefield");
        }
        QuantityExpr::Count(f)
    } else {
        return None;
    };
    *c = p;
    Some(Quantity::Expr(e))
}

/// "it deal 2 damage" → "it deals 2 damage": the first base-form verb after
/// a subject, as "you may have [subject] [verb]" reads.
fn inflect_first_verb(text: &str) -> Option<String> {
    let first = [
        " deal ",
        " get ",
        " gain ",
        " lose ",
        " fight ",
        " return ",
        " block ",
        " discard ",
        " mill ",
        " sacrifice ",
    ]
    .iter()
    .filter_map(|v| text.find(v).map(|i| (i, *v)))
    .min()?;
    let (i, v) = first;
    let verb = &v[1..v.len() - 1];
    Some(format!("{} {verb}s {}", &text[..i], &text[i + v.len()..]))
}

/// Doubling replacements (CR 614.1a): tokens, counters, life gained, damage.
fn multiplier_line(l: &str) -> Option<RuleMod> {
    if l == "lands you control enter untapped" {
        return Some(RuleMod::LandsEnterUntapped);
    }
    // Hardened Scales: "if one or more +1/+1 counters would be put on a
    // creature you control, that many plus one +1/+1 counters are put on
    // it instead" (CR 614.1a).
    if let Some(rest) = l.strip_prefix("if one or more ")
        && let Some((kind, tail)) = rest.split_once(" would be put on ")
        && let Some((on_text, plus)) = tail.split_once(", that many plus one ")
    {
        let counter = match (kind, plus) {
            ("+1/+1 counters", "+1/+1 counters are put on it instead") => {
                Some(Some(CounterKind::PlusOne))
            }
            ("counters", "of each of those kinds of counters are put on it instead") => Some(None),
            _ => None,
        };
        let on = if on_text == "~" {
            Some(ObjectFilter {
                this: true,
                ..ObjectFilter::default()
            })
        } else {
            let (other, t) = match on_text.strip_prefix("another ") {
                Some(t) => (true, t),
                None => (
                    false,
                    on_text
                        .strip_prefix("a ")
                        .or_else(|| on_text.strip_prefix("an "))
                        .unwrap_or(""),
                ),
            };
            let mut c = Cur::new(t);
            match filter(&mut c) {
                Some((mut f, false)) if c.done() && !t.is_empty() => {
                    f.other = other;
                    Some(f)
                }
                _ => None,
            }
        };
        if let (Some(counter), Some(on)) = (counter, on) {
            return Some(RuleMod::CountersAdded {
                counter,
                on,
                extra: 1,
            });
        }
    }
    // Trinisphere (CR 601.2f).
    if let Some(rest) = l.strip_prefix("each spell that would cost less than ")
        && let Some((n, tail)) = rest.split_once(" mana to cast costs ")
        && tail.strip_suffix(" mana to cast") == Some(n)
        && let Some(v) = Cur::new(n).number().and_then(|v| u32::try_from(v).ok())
    {
        return Some(RuleMod::SpellsCostAtLeast(v));
    }
    // Xorn: "if you would create one or more treasure tokens, instead create
    // those tokens plus an additional treasure token".
    if let Some(rest) = l.strip_prefix("if you would create one or more ")
        && let Some((kind, tail)) =
            rest.split_once(" tokens, instead create those tokens plus an additional ")
        && tail == format!("{kind} token")
        && !kind.contains(' ')
    {
        let mut subtype = kind.to_owned();
        if let Some(first) = subtype.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        return Some(RuleMod::TokensAdded { subtype, extra: 1 });
    }
    // Academy Manufactor.
    if l == "if you would create a clue, food, or treasure token, instead create one of each" {
        return Some(RuleMod::OneOfEach(vec![
            "Clue".into(),
            "Food".into(),
            "Treasure".into(),
        ]));
    }
    // Peregrin Took.
    if let Some(kind) = l
        .strip_prefix("if one or more tokens would be created under your control, those tokens plus an additional ")
        .and_then(|r| r.strip_suffix(" token are created instead"))
        && ["food", "treasure", "clue", "blood", "map", "gold"].contains(&kind)
    {
        let mut name = kind.to_owned();
        if let Some(first) = name.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        return Some(RuleMod::ExtraTokenCreated(name));
    }
    let you = |types: &[&str]| ObjectFilter {
        types: types.iter().map(|t| (*t).to_owned()).collect(),
        controller: PlayerRel::You,
        ..ObjectFilter::default()
    };
    Some(match l {
        "if an effect would create one or more tokens under your control, it creates twice that many of those tokens instead"
        | "if one or more tokens would be created under your control, twice that many of those tokens are created instead" => {
            RuleMod::TokensMultiplied(2)
        }
        "if an effect would put one or more counters on a permanent you control, it puts twice that many of those counters on that permanent instead" => {
            RuleMod::CountersMultiplied {
                counter: None,
                on: you(&[]),
                factor: 2,
            }
        }
        "if one or more +1/+1 counters would be put on a creature you control, twice that many +1/+1 counters are put on that creature instead"
        | "if one or more +1/+1 counters would be put on a creature you control, twice that many +1/+1 counters are put on it instead" => {
            RuleMod::CountersMultiplied {
                counter: Some(CounterKind::PlusOne),
                on: you(&["creature"]),
                factor: 2,
            }
        }
        "if you would gain life, you gain twice that much life instead" => {
            RuleMod::LifeGainMultiplied(2)
        }
        "if a source you control would deal damage to an opponent or a permanent an opponent controls, it deals double that damage instead" => {
            RuleMod::DamageMultiplied {
                any_source: false,
                to_opponents: true,
                factor: 2,
            }
        }
        "if a source you control would deal damage to a permanent or player, it deals triple that damage to that permanent or player instead" => {
            RuleMod::DamageMultiplied {
                any_source: false,
                to_opponents: false,
                factor: 3,
            }
        }
        // Angrath's Marauders (CR 614.1a).
        "if a source you control would deal damage to a permanent or player, it deals double that damage to that permanent or player instead" => {
            RuleMod::DamageMultiplied {
                any_source: false,
                to_opponents: false,
                factor: 2,
            }
        }
        "if a source would deal damage to a permanent or player, it deals double that damage to that permanent or player instead" => {
            RuleMod::DamageMultiplied {
                any_source: true,
                to_opponents: false,
                factor: 2,
            }
        }
        _ => return None,
    })
}

/// In a trigger of the permanent an Equipment or Aura is attached to
/// ("whenever equipped creature attacks alone"), "other" in a count means
/// other than that permanent, the trigger's "it", not the Equipment.
fn other_means_triggering(a: &mut Ability) {
    fn walk(v: &mut serde_json::Value, in_count: bool) {
        match v {
            serde_json::Value::Object(m) => {
                if in_count && m.get("other") == Some(&serde_json::Value::Bool(true)) {
                    m.remove("other");
                    m.insert("not_triggering".into(), true.into());
                }
                for (k, c) in m.iter_mut() {
                    walk(c, k == "count");
                }
            }
            serde_json::Value::Array(a) => a.iter_mut().for_each(|c| walk(c, false)),
            _ => {}
        }
    }
    let Ability::Triggered(t) = a else { return };
    let Ok(trigger) = serde_json::to_value(&t.trigger) else {
        return;
    };
    let attached = trigger
        .as_object()
        .and_then(|m| m.values().next())
        .and_then(|b| b.get("attached"))
        == Some(&serde_json::Value::Bool(true));
    if !attached {
        return;
    }
    if let Ok(mut v) = serde_json::to_value(&t.effect) {
        walk(&mut v, false);
        if let Ok(e) = serde_json::from_value(v) {
            t.effect = e;
        }
    }
}

/// Names what an effect's unnamed exiles exile "exiled" (CR 607.2a).
fn link_exiles(e: &mut Effect) {
    fn walk(v: &mut serde_json::Value) {
        match v {
            serde_json::Value::Object(m) => {
                if let Some(serde_json::Value::Object(x)) = m.get_mut("exile")
                    && x.contains_key("what")
                    && !x.contains_key("remember")
                {
                    x.insert("remember".into(), "exiled".into());
                }
                for (_, c) in m.iter_mut() {
                    walk(c);
                }
            }
            serde_json::Value::Array(a) => a.iter_mut().for_each(walk),
            _ => {}
        }
    }
    if let Ok(mut v) = serde_json::to_value(&*e) {
        walk(&mut v);
        if let Ok(linked) = serde_json::from_value(v) {
            *e = linked;
        }
    }
}

/// "x" (the announced X, CR 107.3) or a number.
fn x_or_number(c: &mut Cur) -> Option<Quantity> {
    if c.word("x") {
        Some(Quantity::Expr(QuantityExpr::X))
    } else {
        c.number().map(Quantity::Fixed)
    }
}

fn draw_amount(c: &mut Cur) -> Option<i64> {
    let n = c.number()?;
    (c.lit(" cards") || c.lit(" card")).then_some(n)
}

/// "4/4": a power and toughness without signs.
fn pt_mod_plain(c: &mut Cur) -> Option<(i32, i32)> {
    let p = i32::try_from(c.number()?).ok()?;
    if !c.lit("/") {
        return None;
    }
    let t = i32::try_from(c.number()?).ok()?;
    Some((p, t))
}

fn pt_mod(c: &mut Cur) -> Option<(i32, i32)> {
    let sign = |c: &mut Cur| {
        if c.lit("+") {
            Some(1)
        } else if c.lit("-") {
            Some(-1)
        } else {
            None
        }
    };
    let sp = sign(c)?;
    let p = i32::try_from(c.number()?).ok()? * sp;
    if !c.lit("/") {
        return None;
    }
    let st = sign(c)?;
    let t = i32::try_from(c.number()?).ok()? * st;
    Some((p, t))
}

/// "a [basic land] card, [reveal it,] put it into your hand, then shuffle" (the
/// ", then shuffle" was split off by the caller as a separate clause).
fn search(c: &mut Cur) -> Option<Effect> {
    let up_to = c.lit("up to ");
    // "up to that many land cards" (Scapeshift): as many as were sacrificed.
    let that_many = up_to && c.lit("that many ");
    let n = if that_many { 2 } else { c.number()? };
    c.lit(" ");
    let (mut f, plural) = filter(c)?;
    if plural != (n != 1) {
        return None;
    }
    // "a basic plains card or a creature card with mana value 1 or less"
    // (Starfield Shepherd): either; the mana value bounds only the second.
    if n == 1 {
        let mut p = *c;
        if (p.lit(" or a ") || p.lit(" or an "))
            && let Some((mut g, false)) = filter(&mut p)
        {
            if p.lit(" with mana value ")
                && let Some(m) = p.number()
                && p.lit(" or less")
            {
                g.max_mana_value = u32::try_from(m).ok();
            }
            *c = p;
            f = ObjectFilter {
                any_of: vec![f, g],
                ..ObjectFilter::default()
            };
        }
    }
    // "with mana value N or less" / "less than ~'s power" / "equal to [quantity]".
    let mut max_mana_value = None;
    let mut min_mana_value = None;
    if c.lit(" with mana value equal to ") {
        let q = equal_qty(c, &Ctx::default())?;
        min_mana_value = Some(q.clone());
        max_mana_value = Some(q);
    } else if c.lit(" with mana value less than ~'s power") {
        max_mana_value = Some(Quantity::Expr(QuantityExpr::Plus(
            Box::new(Quantity::Expr(QuantityExpr::PowerOf(ObjectRef::This))),
            -1,
        )));
    } else if c.lit(" with mana value x or less") {
        max_mana_value = Some(Quantity::Expr(QuantityExpr::X));
    } else if c.lit(" with mana value ") {
        let n = c.number()?;
        if !c.lit(" or less") {
            return None;
        }
        max_mana_value = Some(Quantity::Fixed(n));
    }
    let different_names = n > 1 && c.lit(" with different names");
    let reveal = c.lit(", reveal it")
        || (n == 1 && c.lit(", reveal that card"))
        || (n > 1 && (c.lit(", reveal them") || c.lit(", reveal those cards")));
    // "put one onto the battlefield tapped and the other into your hand"
    // (Cultivate): the first card found goes onto the battlefield, the
    // other to hand; the searcher picks which is which (CR 701.23a).
    let split_hand = n == 2
        && reveal
        && (c.lit(", put one onto the battlefield tapped and the other into your hand")
            || c.lit(", and put one onto the battlefield tapped and the other into your hand"));
    let to = if split_hand {
        Destination::BattlefieldTapped
    } else if c.lit(", put it into your hand")
        || c.lit(", put that card into your hand")
        || (n > 1 && c.lit(", put them into your hand"))
    {
        Destination::Hand
    } else if c.lit(", put it onto the battlefield tapped")
        || c.lit(", put that card onto the battlefield tapped")
        || (n > 1 && c.lit(", put them onto the battlefield tapped"))
    {
        Destination::BattlefieldTapped
    } else if c.lit(", put it onto the battlefield")
        || c.lit(", put that card onto the battlefield")
        || (n > 1 && c.lit(", put them onto the battlefield"))
    {
        Destination::Battlefield
    } else if c.lit(", put it into your graveyard")
        || c.lit(", put that card into your graveyard")
        || (n > 1 && c.lit(", put them into your graveyard"))
    {
        Destination::Graveyard
    } else if n == 1 && c.lit(", exile it face down") {
        Destination::ExileFaceDown
    } else if n == 1 && c.lit(", exile it") {
        Destination::Exile
    } else if n == 1 && c.lit(", put it on top of your library") {
        // Read from "…, then shuffle and put that card on top" (Worldly
        // Tutor): the search shuffles, then the card goes on top.
        Destination::TopOfLibrary
    } else {
        return None;
    };
    let exiled = matches!(to, Destination::Exile | Destination::ExileFaceDown);
    Some(Effect::Search {
        who: PlayerRef::You,
        filter: f,
        count: if that_many {
            Quantity::Expr(QuantityExpr::NumberRemembered("sacrificed".into()))
        } else {
            Quantity::Fixed(n)
        },
        to,
        reveal,
        max_mana_value,
        graveyard: false,
        rest_to: split_hand.then_some(Destination::Hand),
        // "for as long as that card remains exiled, you may play it".
        remember: exiled.then(|| "searched".into()),
        up_to,
        different_names,
        split: None,
        library: None,
        hold: false,
        min_mana_value,
    })
}

// ---- line kinds ------------------------------------------------------------------

fn keyword(c: &mut Cur) -> Option<Keyword> {
    const SIMPLE: [(&str, Keyword); 15] = [
        ("deathtouch", Keyword::Deathtouch),
        ("defender", Keyword::Defender),
        ("double strike", Keyword::DoubleStrike),
        ("first strike", Keyword::FirstStrike),
        ("flash", Keyword::Flash),
        ("flying", Keyword::Flying),
        ("haste", Keyword::Haste),
        ("hexproof", Keyword::Hexproof),
        ("indestructible", Keyword::Indestructible),
        ("lifelink", Keyword::Lifelink),
        ("menace", Keyword::Menace),
        ("reach", Keyword::Reach),
        ("shroud", Keyword::Shroud),
        ("trample", Keyword::Trample),
        ("vigilance", Keyword::Vigilance),
    ];
    for (w, k) in SIMPLE {
        if c.word(w) {
            return Some(k);
        }
    }
    static PLAIN: [(&str, Keyword); 41] = [
        ("exalted", Keyword::Exalted),
        ("ingest", Keyword::Ingest),
        ("sunburst", Keyword::Sunburst),
        ("aftermath", Keyword::Aftermath),
        ("fuse", Keyword::Fuse),
        ("myriad", Keyword::Myriad),
        ("riot", Keyword::Riot),
        ("unleash", Keyword::Unleash),
        ("battle cry", Keyword::BattleCry),
        ("phasing", Keyword::Phasing),
        ("jump-start", Keyword::JumpStart),
        ("extort", Keyword::Extort),
        ("changeling", Keyword::Changeling),
        ("undying", Keyword::Undying),
        ("cascade", Keyword::Cascade),
        ("flanking", Keyword::Flanking),
        ("infect", Keyword::Infect),
        ("wither", Keyword::Wither),
        ("persist", Keyword::Persist),
        ("ascend", Keyword::Ascend),
        ("start your engines!", Keyword::StartYourEngines),
        ("living metal", Keyword::LivingMetal),
        ("fear", Keyword::Fear),
        ("intimidate", Keyword::Intimidate),
        ("shadow", Keyword::Shadow),
        ("horsemanship", Keyword::Horsemanship),
        ("skulk", Keyword::Skulk),
        ("split second", Keyword::SplitSecond),
        ("storm", Keyword::Storm),
        ("conspire", Keyword::Conspire),
        ("undaunted", Keyword::Undaunted),
        ("dethrone", Keyword::Dethrone),
        ("increment", Keyword::Increment),
        ("provoke", Keyword::Provoke),
        ("bargain", Keyword::Bargain),
        ("convoke", Keyword::Convoke),
        ("devoid", Keyword::Devoid),
        ("improvise", Keyword::Improvise),
        ("cipher", Keyword::Cipher),
        ("soulbond", Keyword::Soulbond),
        ("prowess", Keyword::Prowess),
    ];
    for (w, k) in &PLAIN {
        if c.word(w) {
            return Some(k.clone());
        }
    }
    // CR 702.163a.
    if c.lit("for mirrodin!") {
        return Some(Keyword::ForMirrodin);
    }
    // "reinforce 1—{1}{w}" (CR 702.77a).
    {
        let mut probe = *c;
        if probe.lit("reinforce ")
            && let Some(n) = probe.number().and_then(|n| u32::try_from(n).ok())
            && probe.lit("—")
            && let Some(m) = probe.mana()
        {
            *c = probe;
            return Some(Keyword::Reinforce {
                n,
                cost: vec![CostPart::Mana(m)],
            });
        }
    }
    // CR 702.14: "swampwalk" and the other basic landwalks.
    for (w, t) in [
        ("plainswalk", "Plains"),
        ("islandwalk", "Island"),
        ("swampwalk", "Swamp"),
        ("mountainwalk", "Mountain"),
        ("forestwalk", "Forest"),
    ] {
        if c.word(w) {
            return Some(Keyword::Landwalk(t.into()));
        }
    }
    // "basic landcycling {1}", "forestcycling {2}" (CR 702.29e).
    for (w, filter) in [
        (
            "basic landcycling ",
            ObjectFilter {
                types: vec!["land".into()],
                supertypes: vec!["basic".into()],
                ..ObjectFilter::default()
            },
        ),
        ("plainscycling ", sub_filter("Plains")),
        ("islandcycling ", sub_filter("Island")),
        ("swampcycling ", sub_filter("Swamp")),
        ("mountaincycling ", sub_filter("Mountain")),
        ("forestcycling ", sub_filter("Forest")),
    ] {
        let mut probe = *c;
        if probe.lit(w)
            && let Some(m) = probe.mana()
        {
            *c = probe;
            return Some(Keyword::Typecycling {
                cost: vec![CostPart::Mana(m)],
                filter,
            });
        }
    }
    // "wizardcycling {3}", "slivercycling {3}" (CR 702.29e).
    {
        let mut probe = *c;
        let len = probe.s.find("cycling ").unwrap_or(0);
        if len > 0 {
            let word = &probe.s[..len];
            let mut wc = Cur::new(word);
            if let Some((t, false)) = creature_type(&mut wc)
                && wc.done()
            {
                probe.s = &probe.s[len + "cycling ".len()..];
                if let Some(m) = probe.mana() {
                    *c = probe;
                    return Some(Keyword::Typecycling {
                        cost: vec![CostPart::Mana(m)],
                        filter: ObjectFilter {
                            subtypes: vec![t],
                            ..ObjectFilter::default()
                        },
                    });
                }
            }
        }
    }
    // "[keyword] [mana cost]".
    type CostKw = fn(Vec<CostPart>) -> Keyword;
    const COSTED: [(&str, CostKw); 41] = [
        ("sneak ", Keyword::Sneak),
        ("escalate ", Keyword::Escalate),
        ("entwine ", Keyword::Entwine),
        ("kicker ", Keyword::Kicker),
        ("morph ", Keyword::Morph),
        ("megamorph ", Keyword::Megamorph),
        ("disguise ", Keyword::Disguise),
        ("surge ", Keyword::Surge),
        ("scavenge ", Keyword::Scavenge),
        ("ninjutsu ", Keyword::Ninjutsu),
        ("foretell ", Keyword::Foretell),
        ("plot ", Keyword::Plot),
        ("offspring ", Keyword::Offspring),
        ("squad ", Keyword::Squad),
        ("multikicker ", Keyword::Multikicker),
        ("replicate ", Keyword::Replicate),
        ("outlast ", Keyword::Outlast),
        ("madness ", Keyword::Madness),
        ("echo ", Keyword::Echo),
        ("unearth ", Keyword::Unearth),
        ("encore ", Keyword::Encore),
        ("embalm ", Keyword::Embalm),
        ("transfigure ", Keyword::Transfigure),
        ("eternalize ", Keyword::Eternalize),
        ("buyback ", Keyword::Buyback),
        ("dash ", Keyword::Dash),
        ("more than meets the eye ", Keyword::MoreThanMeetsTheEye),
        ("disturb ", Keyword::Disturb),
        ("warp ", Keyword::Warp),
        ("blitz ", Keyword::Blitz),
        ("flashback ", Keyword::Flashback),
        ("harmonize ", Keyword::Harmonize),
        ("emerge ", Keyword::Emerge),
        ("spectacle ", Keyword::Spectacle),
        ("equip worthy ", Keyword::EquipWorthy),
        ("equip legendary creature ", Keyword::EquipLegendary),
        ("equip ", Keyword::Equip),
        ("reconfigure ", Keyword::Reconfigure),
        ("cycling ", Keyword::Cycling),
        ("transmute ", Keyword::Transmute),
        // "escape—{1}{b}{b}, exile three other cards from your graveyard".
        ("escape ", Keyword::Escape),
    ];
    for (w, k) in COSTED {
        let mut probe = *c;
        if probe.lit(w)
            && let Some(m) = probe.mana()
        {
            *c = probe;
            return Some(k(vec![CostPart::Mana(m)]));
        }
        // "cycling—pay 2 life": a keyword with a non-mana cost (to the end
        // of the line).
        let mut probe = *c;
        if probe.lit(w.trim_end())
            && probe.lit("—")
            && let Some(cost) = cost_list(probe.s.trim_end_matches('.'))
        {
            c.s = "";
            return Some(k(cost));
        }
    }
    // "splice onto arcane {1}{u}", "splice onto arcane—exile four cards
    // from your graveyard" (CR 702.47a).
    let mut probe = *c;
    // "splice onto instant or sorcery {2}{u}" (Everdream; CR 702.47a).
    let onto = if probe.lit("splice onto arcane") {
        Some("Arcane")
    } else if probe.lit("splice onto instant or sorcery") {
        Some("instant or sorcery")
    } else {
        None
    };
    if let Some(onto) = onto {
        let mut m = probe;
        if m.lit(" ")
            && let Some(mana) = m.mana()
        {
            *c = m;
            return Some(Keyword::Splice {
                onto: onto.into(),
                cost: vec![CostPart::Mana(mana)],
            });
        }
        if probe.lit("—")
            && let Some(cost) = cost_list(probe.s.trim_end_matches('.'))
        {
            c.s = "";
            return Some(Keyword::Splice {
                onto: onto.into(),
                cost,
            });
        }
    }
    if c.lit("enchant ") {
        if c.word("player") {
            return Some(Keyword::Enchant(TargetKind::Player(PlayerRel::Any)));
        }
        if c.word("opponent") {
            return Some(Keyword::Enchant(TargetKind::Player(PlayerRel::Opponent)));
        }
        let (f, false) = filter(c)? else {
            return None;
        };
        return Some(Keyword::Enchant(TargetKind::Object(f)));
    }
    // "ward—discard a card", "ward—{2}, pay 2 life", "ward—sacrifice a
    // creature": any cost (CR 702.21a).
    let mut probe = *c;
    if probe.lit("ward—")
        && let Some(cost) = cost_list(probe.s.trim_end_matches('.'))
    {
        c.s = &c.s[c.s.len()..];
        return Some(Keyword::Ward(cost));
    }
    if c.lit("ward—pay ") {
        let n = c.number()?;
        return c
            .lit(" life")
            .then(|| Keyword::Ward(vec![CostPart::PayLife(Quantity::Fixed(n))]));
    }
    if c.lit("ward ") {
        return c.mana().map(|m| Keyword::Ward(vec![CostPart::Mana(m)]));
    }
    for (w, k) in [
        ("afterlife ", Keyword::Afterlife as fn(u32) -> Keyword),
        ("fabricate ", Keyword::Fabricate),
        ("modular ", Keyword::Modular),
        ("bloodthirst ", Keyword::Bloodthirst),
        ("annihilator ", Keyword::Annihilator),
        ("mobilize ", Keyword::Mobilize),
        ("fading ", Keyword::Fading),
        ("afflict ", Keyword::Afflict),
        ("renown ", Keyword::Renown),
    ] {
        let mut probe = *c;
        if probe.lit(w)
            && let Some(n) = probe.number().and_then(|n| u32::try_from(n).ok())
        {
            *c = probe;
            return Some(k(n));
        }
    }
    if c.lit("living weapon") {
        return Some(Keyword::LivingWeapon);
    }
    if c.lit("job select") {
        return Some(Keyword::JobSelect);
    }
    if c.word("evolve") {
        return Some(Keyword::Evolve);
    }
    if c.word("daybound") {
        return Some(Keyword::Daybound);
    }
    if c.word("training") {
        return Some(Keyword::Training);
    }
    if c.word("exploit") {
        return Some(Keyword::Exploit);
    }
    if c.word("melee") {
        return Some(Keyword::Melee);
    }
    if c.word("enlist") {
        return Some(Keyword::Enlist);
    }
    if c.word("nightbound") {
        return Some(Keyword::Nightbound);
    }
    if c.word("mentor") {
        return Some(Keyword::Mentor);
    }
    if c.word("rebound") {
        return Some(Keyword::Rebound);
    }
    // CR 601.3b: the card's own permission, with or without a surcharge.
    if c.lit("you may cast ~ as though it had flash if you pay ") {
        let m = c.mana()?;
        return c
            .lit(" more to cast it")
            .then(|| Keyword::FlashSurcharge(vec![CostPart::Mana(m)]));
    }
    if c.lit("you may cast ~ as though it had flash") {
        return Some(Keyword::MayCastAsThoughFlash);
    }
    if c.word("delve") {
        return Some(Keyword::Delve);
    }
    if c.word("retrace") {
        return Some(Keyword::Retrace);
    }
    // "Suspend 4—{1}{B}" (CR 702.62a).
    let mut probe = *c;
    if probe.lit("suspend ")
        && let Some(time) = probe.number().and_then(|n| u32::try_from(n).ok())
        && probe.lit("—")
        && let Some(m) = probe.mana()
    {
        *c = probe;
        return Some(Keyword::Suspend {
            time,
            cost: vec![CostPart::Mana(m)],
        });
    }
    let mut probe = *c;
    if probe.lit("soulshift ")
        && let Some(n) = probe.number().and_then(|n| u32::try_from(n).ok())
    {
        *c = probe;
        return Some(Keyword::Soulshift(n));
    }
    if c.lit("bushido ") {
        return c
            .number()
            .and_then(|n| u32::try_from(n).ok())
            .map(Keyword::Bushido);
    }
    if c.lit("frenzy ") {
        return c
            .number()
            .and_then(|n| u32::try_from(n).ok())
            .map(Keyword::Frenzy);
    }
    if c.lit("graft ") {
        return c
            .number()
            .and_then(|n| u32::try_from(n).ok())
            .map(Keyword::Graft);
    }
    if c.lit("dredge ") {
        return c
            .number()
            .and_then(|n| u32::try_from(n).ok())
            .map(Keyword::Dredge);
    }
    if c.lit("rampage ") {
        return c
            .number()
            .and_then(|n| u32::try_from(n).ok())
            .map(Keyword::Rampage);
    }
    if c.lit("backup ") {
        return c
            .number()
            .and_then(|n| u32::try_from(n).ok())
            .map(Keyword::Backup);
    }
    if c.lit("casualty ") {
        return c
            .number()
            .and_then(|n| u32::try_from(n).ok())
            .map(Keyword::Casualty);
    }
    if c.lit("toxic ") {
        return c
            .number()
            .and_then(|n| u32::try_from(n).ok())
            .map(Keyword::Toxic);
    }
    if c.lit("vanishing ") {
        return c
            .number()
            .and_then(|n| u32::try_from(n).ok())
            .map(|n| Keyword::Vanishing(Some(n)));
    }
    if c.lit("cumulative upkeep ") {
        return c
            .mana()
            .map(|m| Keyword::CumulativeUpkeep(vec![CostPart::Mana(m)]));
    }
    // "Cumulative upkeep—Pay 1 life" (Gallowbraid; CR 702.24a).
    if c.lit("cumulative upkeep—pay ") {
        let n = c.number()?;
        if !c.lit(" life") {
            return None;
        }
        return Some(Keyword::CumulativeUpkeep(vec![CostPart::PayLife(
            Quantity::Fixed(n),
        )]));
    }
    if c.lit("protection from ") {
        // "protection from artifacts" (CR 702.16a).
        let mut probe = *c;
        // "protection from humans" (Yawgmoth, Thran Physician): a creature
        // type is a quality too (CR 702.16a).
        if let Some((f, true)) = filter(&mut probe)
            && f.color.is_none()
            && (!f.types.is_empty() || !f.subtypes.is_empty())
        {
            *c = probe;
            return Some(Keyword::Protection(f));
        }
        // "protection from multicolored" (Spectrum Sentinel; CR 702.16a,
        // 105.4): from anything with two or more colors.
        if c.word("multicolored") {
            return Some(Keyword::Protection(ObjectFilter {
                multicolored: true,
                ..ObjectFilter::default()
            }));
        }
        // "protection from each color" (Akroma's Will; CR 702.16a): from
        // anything with any color.
        if c.lit("each color") {
            return Some(Keyword::Protection(ObjectFilter {
                color: Some("WUBRG".into()),
                ..ObjectFilter::default()
            }));
        }
        let i = COLORS.iter().position(|(w, _)| c.word(w.as_ref()))?;
        return Some(Keyword::Protection(ObjectFilter {
            color: Some(COLORS[i].1.into()),
            ..ObjectFilter::default()
        }));
    }
    for w in [
        "choose a background",
        "doctor's companion",
        "friends forever",
    ] {
        if c.lit(w) {
            return Some(Keyword::Deckbuilding(w.into()));
        }
    }
    if c.s.starts_with("partner—") {
        let text = c.s.to_owned();
        c.s = "";
        return Some(Keyword::Deckbuilding(text));
    }
    if c.word("partner") {
        if c.lit(" with ") {
            let name = c.s.to_owned();
            c.s = "";
            return Some(Keyword::PartnerWith(name));
        }
        return Some(Keyword::Partner);
    }
    None
}

/// "Evoke [cost]" (CR 702.74a): an alternative cost, and "When this
/// permanent enters, if its evoke cost was paid, its controller sacrifices it".
fn evoke(line: &str) -> Option<Vec<Ability>> {
    let l = line.trim_end_matches('.');
    let rest = l
        .strip_prefix("evoke ")
        .or_else(|| l.strip_prefix("evoke").filter(|r| r.starts_with('—')))?;
    let cost = if let Some(r) = rest.strip_prefix('—') {
        // "Evoke—Exile a red card from your hand" (Fury).
        cost_list(r).or_else(|| alt_cost_text(r))?
    } else {
        let mut c = Cur::new(rest);
        let m = c.mana()?;
        if !c.done() {
            return None;
        }
        vec![CostPart::Mana(m)]
    };
    Some(vec![
        Ability::Spell(SpellAbility {
            targets: Vec::new(),
            effect: Effect::Seq(Vec::new()),
            alternative_costs: vec![crate::ir::AltCost {
                cost,
                condition: None,
                effect: None,
                evoke: true,
                bestow: false,
                awaken: false,
            }],
            additional_costs: Vec::new(),
            additional_cost_options: Vec::new(),
            flash_if_targets: None,
            per_extra_target: Vec::new(),
            cost_reduction: None,
            cast_condition: None,
        }),
        Ability::Triggered(TriggeredAbility {
            trigger: Trigger::Enters(ObjectFilter {
                this: true,
                ..ObjectFilter::default()
            }),
            condition: Some(Condition::Evoked),
            targets: Vec::new(),
            effect: Effect::Sacrifice {
                who: PlayerRef::You,
                what: ObjectSet::One(ObjectRef::This),
            },
            resolves_anyway: false,
            once_each_turn: false,
            one_or_more: false,
        }),
    ])
}

/// "Craft with [materials] [cost]" (CR 702.167a): "[Cost], Exile this
/// permanent, Exile [materials] from among permanents you control and/or
/// cards in your graveyard: Return this card to the battlefield transformed
/// under its owner's control. Activate only as a sorcery."
fn craft(line: &str) -> Option<Ability> {
    let rest = line.trim_end_matches('.').strip_prefix("craft with ")?;
    let brace = rest.find(" {")?;
    let (materials, cost) = (&rest[..brace], &rest[brace + 1..]);
    if !cost.starts_with('{') || !cost.ends_with('}') || cost.contains(' ') {
        return None;
    }
    let (filter, min, max) = craft_materials(materials)?;
    Some(Ability::Activated(ActivatedAbility {
        cost: vec![
            CostPart::Mana(cost.to_uppercase()),
            CostPart::Craft {
                materials: filter,
                min,
                max,
            },
        ],
        targets: Vec::new(),
        effect: Effect::ReturnTransformed(ObjectSet::One(ObjectRef::Remembered(
            "craft_self".into(),
        ))),
        timing: Timing::Sorcery,
        once_per_turn: false,
        max_per_turn: 0,
        power_up: false,
        condition: None,
        zone: None,
        cost_reduction: None,
        x_min: None,
    }))
}

/// Craft's materials: "artifact" (one; CR 702.167b), "one or more
/// creatures", "two creatures", "four or more lands", "one or more".
fn craft_materials(text: &str) -> Option<(ObjectFilter, u32, Option<u32>)> {
    if text == "one or more" {
        return Some((ObjectFilter::default(), 1, None));
    }
    let mut c = Cur::new(text);
    let (n, more) = if let Some(n) = {
        let mut p = c;
        p.number().filter(|_| p.lit(" ")).map(|n| (n, p))
    } {
        c = n.1;
        let n = u32::try_from(n.0).ok().filter(|n| *n >= 1)?;
        (Some(n), c.lit("or more "))
    } else {
        (None, false)
    };
    let (f, plural) = filter(&mut c)?;
    if !c.done() || f.controller != PlayerRel::Any {
        return None;
    }
    match (n, more, plural) {
        // A bare type: one of them (CR 702.167b).
        (None, false, false) => Some((f, 1, Some(1))),
        (Some(n), true, true) | (Some(n @ 1), true, false) => Some((f, n, None)),
        (Some(n), false, true) if n >= 2 => Some((f, n, Some(n))),
        _ => None,
    }
}

/// "Crew N": "Tap any number of untapped creatures you control with total
/// power N or greater: This permanent becomes an artifact creature until end
/// of turn" (CR 702.122a).
/// Discover N (CR 701.57a): exile cards from the top of your library until a
/// nonland card with mana value N or less; you may cast it without paying
/// its mana cost, or else put it into your hand; the rest go on the bottom
/// in a random order.
pub(crate) fn discover(n: Quantity) -> Effect {
    let hit = || ObjectSet::One(ObjectRef::Remembered("discover_hit".into()));
    let still_exiled = || Condition::RememberedMatches {
        name: "discover_hit".into(),
        filter: ObjectFilter {
            zone: Some(ZoneName::Exile),
            ..ObjectFilter::default()
        },
    };
    Effect::Seq(vec![
        Effect::CascadeExile {
            hit: "discover_hit".into(),
            all: "discover_all".into(),
            max: Some(n),
        },
        Effect::If {
            condition: still_exiled(),
            then: Box::new(Effect::May(Box::new(Effect::Cast {
                what: hit(),
                without_paying: true,
            }))),
            otherwise: None,
        },
        Effect::If {
            condition: still_exiled(),
            then: Box::new(Effect::Move {
                what: hit(),
                to: Destination::Hand,
                under_owners: false,
            }),
            otherwise: None,
        },
        Effect::BottomRandom(ObjectSet::One(ObjectRef::Remembered("discover_all".into()))),
    ])
}

/// Station (CR 702.184a): "Tap another untapped creature you control: Put a
/// number of charge counters on this permanent equal to the tapped
/// creature's power. Activate only as a sorcery."
fn station(line: &str) -> Option<Ability> {
    (line.trim_end_matches('.') == "station").then(|| {
        Ability::Activated(ActivatedAbility {
            cost: vec![CostPart::TapUntapped {
                what: ObjectFilter {
                    types: vec!["creature".into()],
                    controller: PlayerRel::You,
                    other: true,
                    ..ObjectFilter::default()
                },
                count: 1,
            }],
            targets: Vec::new(),
            effect: Effect::PutCounters {
                what: ObjectSet::One(ObjectRef::This),
                counter: CounterKind::Charge,
                amount: Quantity::Expr(QuantityExpr::PowerOf(ObjectRef::Remembered(
                    "tapped".into(),
                ))),
            },
            timing: Timing::Sorcery,
            once_per_turn: false,
            max_per_turn: 0,
            power_up: false,
            condition: None,
            zone: None,
            cost_reduction: None,
            x_min: None,
        })
    })
}

fn crew(line: &str) -> Option<Ability> {
    let mut c = Cur::new(line.trim_end_matches('.'));
    if !c.lit("crew ") {
        return None;
    }
    let n = u32::try_from(c.number()?).ok()?;
    c.done().then(|| {
        Ability::Activated(ActivatedAbility {
            cost: vec![CostPart::TapPower(n)],
            targets: Vec::new(),
            effect: Effect::Become {
                what: ObjectSet::One(ObjectRef::This),
                base_pt: None,
                add_subtypes: Vec::new(),
                add_types: vec!["artifact".into(), "creature".into()],
                remove_types: Vec::new(),
                permanent: false,
                colors: None,
                x_pt: false,
                all_creature_types: false,
            },
            timing: Timing::Any,
            once_per_turn: false,
            max_per_turn: 0,
            power_up: false,
            condition: None,
            zone: None,
            cost_reduction: None,
            x_min: None,
        })
    })
}

fn keyword_line(line: &str) -> Option<Vec<Ability>> {
    if let Some(a) = devour(line) {
        return Some(vec![a]);
    }
    // "equip {0}. activate only once each turn." (Leather Armor; CR 602.5b).
    if let Some(head) = line
        .trim_end_matches('.')
        .strip_suffix(". activate only once each turn")
    {
        let mut c = Cur::new(head);
        return match keyword(&mut c)? {
            Keyword::Equip(cost) if c.done() => {
                Some(vec![Ability::Keyword(Keyword::EquipOncePerTurn(cost))])
            }
            _ => None,
        };
    }
    let mut c = Cur::new(line.trim_end_matches('.'));
    let mut out = vec![Ability::Keyword(keyword(&mut c)?)];
    while c.lit(", ") {
        out.push(Ability::Keyword(keyword(&mut c)?));
    }
    c.done().then_some(out)
}

/// "devour 2", "devour land 3" (CR 702.82a, 702.82c): as it enters, its
/// controller may sacrifice any number of those permanents; it enters with
/// N times that many +1/+1 counters.
fn devour(line: &str) -> Option<Ability> {
    let rest = line.trim_end_matches('.').strip_prefix("devour ")?;
    let (kind, n) = match rest.split_once(' ') {
        Some((k, n)) => (k, n),
        None => ("creature", rest),
    };
    if !matches!(kind, "creature" | "land" | "artifact") {
        return None;
    }
    let mut c = Cur::new(n);
    let n = c.number()?;
    if !c.done() || n < 1 {
        return None;
    }
    Some(Ability::Replacement(ReplacementAbility {
        event: ReplaceEvent::WouldEnter(ObjectFilter {
            this: true,
            ..ObjectFilter::default()
        }),
        instead: Effect::Seq(vec![
            Effect::SacrificeAnyNumber(ObjectFilter {
                types: vec![kind.into()],
                controller: PlayerRel::You,
                ..ObjectFilter::default()
            }),
            Effect::MoveWithCounters {
                what: ObjectSet::One(ObjectRef::This),
                to: Destination::Battlefield,
                under_owners: false,
                counter: CounterKind::PlusOne,
                amount: Quantity::Expr(QuantityExpr::Times(
                    Box::new(Quantity::Expr(QuantityExpr::NumberRemembered(
                        "sacrificed".into(),
                    ))),
                    n,
                )),
            },
        ]),
        condition: None,
    }))
}

fn activated(line: &str) -> Option<Ability> {
    let (cost, rest) = line.split_once(": ")?;
    let cost = match loyalty_cost(cost) {
        Some(n) => vec![CostPart::Loyalty(n)],
        None if cost == "−x" || cost == "-x" => vec![CostPart::LoyaltyX],
        None => cost_list(cost)?,
    };
    let mut text = rest.trim_end_matches('.').to_owned();
    let mut timing = Timing::Any;
    let mut once = false;
    // "activate only if there are seven or more cards in your graveyard",
    // "… if you control a Swamp or a Mountain" (CR 602.5b).
    let mut condition = None;
    // "x can't be 0" (Ruthless Technomancer; CR 107.3a).
    let x_min = if text.ends_with(". x can't be 0") {
        let n = text.len() - ". x can't be 0".len();
        text.truncate(n);
        Some(1)
    } else {
        None
    };
    if let Some(pos) = text.find(". activate only if ") {
        let mut cond = text[pos + ". activate only if ".len()..].to_owned();
        // "… and only once each turn" (Nature's Chosen).
        if let Some(c) = cond.strip_suffix(" and only once each turn") {
            cond = c.to_owned();
            once = true;
        }
        condition = Some(activation_condition(&cond)?);
        text.truncate(pos);
    }
    // "activate only during your turn and only once each turn" (CR 602.5b).
    if condition.is_none()
        && let Some(stripped) =
            text.strip_suffix(". activate only during your turn and only once each turn")
    {
        text = stripped.to_owned();
        condition = Some(Condition::YourTurn);
        once = true;
    }
    // "activate only during your turn" (CR 602.5b).
    if condition.is_none()
        && let Some(stripped) = text.strip_suffix(". activate only during your turn")
    {
        text = stripped.to_owned();
        condition = Some(Condition::YourTurn);
    }
    if condition.is_none()
        && let Some(stripped) =
            text.strip_suffix(". activate only during your turn, before attackers are declared")
    {
        text = stripped.to_owned();
        condition = Some(Condition::YourTurnBeforeAttackers);
    }
    if condition.is_none()
        && let Some(stripped) = text.strip_suffix(". activate only during your upkeep")
    {
        text = stripped.to_owned();
        condition = Some(Condition::YourUpkeep);
    }
    // "Activate no more than twice each turn" (CR 602.5b; Pit Imp).
    let mut max = 0u8;
    for (suffix, n) in [
        (". activate no more than twice each turn", 2),
        (". activate no more than three times each turn", 3),
    ] {
        if let Some(stripped) = text.strip_suffix(suffix) {
            text = stripped.to_owned();
            max = n;
        }
    }
    for (suffix, t, o) in [
        (". activate only as a sorcery", Timing::Sorcery, false),
        (". activate only once each turn", Timing::Any, true),
        (". activate only as an instant", Timing::Instant, false),
    ] {
        if let Some(stripped) = text.strip_suffix(suffix) {
            text = stripped.to_owned();
            timing = t;
            once |= o;
        }
    }
    let mut ctx = Ctx {
        ability: true,
        sacrificed: cost
            .iter()
            .any(|c| matches!(c, CostPart::Sacrifice(ObjectSet::ChosenFrom { .. }))),
        ..Ctx::default()
    };
    // "{2}: Return this card from your graveyard to your hand": an ability
    // that works only in the graveyard (CR 113.6k); so does one whose cost
    // exiles it from there (CR 113.6m).
    let exiles_self = cost.contains(&CostPart::ExileSelf);
    let (effect, zone) = if exiles_self {
        (effect_text(&text, &mut ctx)?, Some(ZoneName::Graveyard))
    } else if let Some(to) = match text.as_str() {
        "return ~ from your graveyard to your hand" => Some(Destination::Hand),
        "return ~ from your graveyard to the battlefield" => Some(Destination::Battlefield),
        "return ~ from your graveyard to the battlefield tapped" => {
            Some(Destination::BattlefieldTapped)
        }
        _ => None,
    } {
        (
            Effect::Move {
                what: ObjectSet::One(ObjectRef::This),
                to,
                under_owners: false,
            },
            Some(ZoneName::Graveyard),
        )
    } else {
        (effect_text(&text, &mut ctx)?, None)
    };
    // "{1}{R}, Discard this card: …" works from the hand (channel, CR 207.2c).
    let from_hand = cost
        .iter()
        .any(|c| matches!(c, CostPart::Discard(DiscardSpec::Chosen { filter, .. }) if filter.this));
    let zone = if from_hand {
        Some(ZoneName::Hand)
    } else {
        zone
    };
    Some(Ability::Activated(ActivatedAbility {
        cost,
        targets: ctx.targets,
        effect,
        timing,
        once_per_turn: once,
        max_per_turn: max,
        power_up: false,
        condition,
        zone,
        cost_reduction: None,
        x_min,
    }))
}

/// "whenever ~ attacks for the first time each turn".
const FIRST_ATTACK: &str = "~ attacks for the first time each turn";

/// "play a card from exile", "cast a spell from anywhere other than your
/// hand" and their third-person forms (after the player): whether lands
/// and spells count, and from where (CR 305.1, 601.2i).
fn played_from(s: &str) -> Option<(bool, bool, crate::ir::PlayedFrom)> {
    use crate::ir::PlayedFrom;
    Some(match s {
        "play a card from exile" | "plays a card from exile" => (true, true, PlayedFrom::Exile),
        "play a land or cast a spell from anywhere other than your hand"
        | "plays a land or casts a spell from anywhere other than their hand" => {
            (true, true, PlayedFrom::NotHand)
        }
        "cast a spell from anywhere other than your hand"
        | "casts a spell from anywhere other than their hand" => (false, true, PlayedFrom::NotHand),
        "cast a spell from exile" | "casts a spell from exile" => (false, true, PlayedFrom::Exile),
        _ => return None,
    })
}

/// "one or more [kind] counters are put on ~"; `c` moves only on a match.
fn counters_put_on_this(c: &mut Cur) -> Option<CounterKind> {
    let mut p = *c;
    if !p.lit("one or more ") {
        return None;
    }
    let k = counter_kind(&mut p)?;
    if !p.lit(" counters are put on ~") {
        return None;
    }
    *c = p;
    Some(k)
}

fn trigger_phrase(s: &str) -> Option<Trigger> {
    // A state trigger: "when you control no Islands" (CR 603.8).
    if s.starts_with("you control no ")
        && let Some(c) = activation_condition(s)
    {
        return Some(Trigger::State(c));
    }
    // "one or more opponents each lose exactly 1 life" (Ob Nixilis, Captive
    // Kingpin; CR 603.2c).
    if let Some(n) = s
        .strip_prefix("one or more opponents each lose exactly ")
        .and_then(|r| r.strip_suffix(" life"))
        .and_then(|n| n.parse::<u32>().ok())
    {
        return Some(Trigger::LosesLife {
            by: PlayerRel::Opponent,
            exactly: Some(n),
        });
    }
    if s == FIRST_ATTACK {
        return Some(Trigger::Attacks(ObjectFilter {
            this: true,
            ..ObjectFilter::default()
        }));
    }
    // CR 701.54d.
    if s == "the ring tempts you" {
        return Some(Trigger::RingTemptsYou);
    }
    if s == "~ becomes monstrous" {
        return Some(Trigger::BecomesMonstrous);
    }
    if s == "~ exploits a creature" {
        return Some(Trigger::Exploits);
    }
    // "when this Class becomes level 2" (CR 716.2a).
    if let Some(n) = s
        .strip_prefix("~ becomes level ")
        .and_then(|n| n.parse::<u32>().ok())
    {
        return Some(Trigger::BecomesClassLevel(n));
    }
    if s == "~ is dealt damage" {
        return Some(Trigger::DealtDamage(ObjectFilter {
            this: true,
            ..ObjectFilter::default()
        }));
    }
    // "when enchanted creature is dealt damage, destroy it" (Frozen Solid;
    // CR 120.3): "it" is the creature.
    // "whenever enchanted land is tapped for mana" (Fertile Ground): a
    // triggered mana ability (CR 605.1b) of whoever taps it.
    if s == "enchanted land is tapped for mana" {
        return Some(Trigger::TapsForMana {
            by: PlayerRel::Any,
            what: ObjectFilter {
                attached: true,
                ..ObjectFilter::default()
            },
        });
    }
    if s == "enchanted creature is dealt damage" {
        return Some(Trigger::DealtDamage(ObjectFilter {
            types: vec!["creature".into()],
            attached: true,
            ..ObjectFilter::default()
        }));
    }
    if s == "you cast ~" {
        return Some(Trigger::Cast {
            by: PlayerRel::You,
            spell: ObjectFilter {
                this: true,
                ..ObjectFilter::default()
            },
            first_each_turn: false,
            second_each_turn: false,
            or_copy: false,
        });
    }
    if s == "you cycle ~" {
        return Some(Trigger::Cycled);
    }
    if s == "you cycle ~ and when ~ dies" {
        return Some(Trigger::AnyOf(vec![
            Trigger::Cycled,
            Trigger::Dies(ObjectFilter {
                this: true,
                ..ObjectFilter::default()
            }),
        ]));
    }
    if s == "a source you control deals noncombat damage to an opponent" {
        return Some(Trigger::NoncombatDamageToOpponent { by: PlayerRel::You });
    }
    let mut c = Cur::new(s);
    let rel = |c: &mut Cur| {
        if c.lit("you ") {
            Some(PlayerRel::You)
        } else if c.lit("an opponent ") {
            Some(PlayerRel::Opponent)
        } else if c.lit("a player ") {
            Some(PlayerRel::Any)
        } else {
            None
        }
    };
    let this = ObjectFilter {
        this: true,
        ..ObjectFilter::default()
    };
    let t = if c.lit("~ enters or leaves the battlefield") {
        Trigger::AnyOf(vec![
            Trigger::Enters(this.clone()),
            Trigger::LeavesBattlefield(this),
        ])
    } else if c.lit("~ enters or transforms into ~") {
        // Brigid: entering, or transforming into this face (CR 701.27).
        Trigger::AnyOf(vec![Trigger::Enters(this), Trigger::TransformsIntoThis])
    } else if c.lit("your commander enters or attacks") {
        // CR 903.3d: a commander you own entering or attacking.
        let f = ObjectFilter {
            commander: true,
            owner: PlayerRel::You,
            ..ObjectFilter::default()
        };
        Trigger::AnyOf(vec![Trigger::Enters(f.clone()), Trigger::Attacks(f)])
    } else if c.lit("~ enters or attacks") {
        // CR 603.2: either event.
        Trigger::AnyOf(vec![Trigger::Enters(this.clone()), Trigger::Attacks(this)])
    } else if c.lit("~ or ") {
        // "~ or another creature you control enters" (CR 603.6a), "~ or
        // another creature dies" (Blood Artist; CR 700.4).
        let (mut f, false) = filter(&mut c)? else {
            return None;
        };
        if !f.other {
            return None;
        }
        if c.lit(" dies") {
            Trigger::AnyOf(vec![Trigger::Dies(this), Trigger::Dies(f)])
        } else {
            if !c.lit(" enters") {
                return None;
            }
            if c.lit(" under your control") {
                f.controller = PlayerRel::You;
            }
            Trigger::AnyOf(vec![Trigger::Enters(this), Trigger::Enters(f)])
        }
    } else if c.lit("~ is turned face up") {
        Trigger::TurnedFaceUp(this)
    } else if c.lit("~ becomes the target of a spell or ability") {
        Trigger::BecomesTarget {
            by: PlayerRel::Any,
            what: this,
            spell_only: false,
        }
    } else if c.lit("~ becomes the target of a spell") {
        Trigger::BecomesTarget {
            by: PlayerRel::Any,
            what: this,
            spell_only: true,
        }
    } else if c.lit("~ enters or dies") {
        Trigger::AnyOf(vec![Trigger::Enters(this.clone()), Trigger::Dies(this)])
    } else if c.lit("~ enters untapped") {
        // Mystic Sanctuary: it entered untapped (CR 110.5, 603.2).
        Trigger::Enters(ObjectFilter {
            tapped: Some(false),
            ..this
        })
    } else if c.lit("~ enters") {
        Trigger::Enters(this)
    } else if c.lit("a creature dealt damage by ~ this turn dies") {
        // Sengir Vampire (CR 120.1, 700.4).
        Trigger::Dies(ObjectFilter {
            types: vec!["creature".into()],
            dealt_damage_by_this: true,
            ..ObjectFilter::default()
        })
    } else if c.lit("~ dies") || c.lit("~ is put into a graveyard from the battlefield") {
        // CR 700.4: "dies" means "is put into a graveyard from the battlefield".
        Trigger::Dies(this)
    } else if let Some(n) = {
        // Battalion: "whenever ~ and at least two other creatures attack"
        // (CR 508.1).
        let mut p = c;
        if p.lit("~ and at least ")
            && let Some(n) = p.number().and_then(|n| u32::try_from(n).ok())
            && p.lit(" other creatures attack")
        {
            c = p;
            Some(n)
        } else {
            None
        }
    } {
        Trigger::AttacksWithOthers(n)
    } else if c.lit("~ attacks alone") {
        // CR 506.5: the only creature declared as an attacker.
        Trigger::AttacksAlone(this)
    } else if c.lit("~ attacks or blocks") {
        Trigger::AnyOf(vec![Trigger::Attacks(this.clone()), Trigger::Blocks(this)])
    } else if c.s == "~ becomes blocked by a creature" {
        // Once for each creature blocking it (CR 509.3d; Pygmy Troll).
        c.lit("~ becomes blocked by a creature");
        Trigger::BecomesBlockedBy(ObjectFilter {
            types: vec!["creature".into()],
            ..ObjectFilter::default()
        })
    } else if let Some(f) = {
        // "whenever ~ blocks or becomes blocked by a nonblack creature"
        // (Deathgazer): the other creature, if it matches (CR 509.3a,
        // 509.3d).
        let mut p = c;
        if !c.s.starts_with("~ blocks or becomes blocked by a creature")
            && (p.lit("~ blocks or becomes blocked by a ")
                || p.lit("~ blocks or becomes blocked by an "))
        {
            match filter(&mut p) {
                Some((f, false)) if !f.this && f.types == ["creature"] => {
                    c = p;
                    Some(f)
                }
                _ => None,
            }
        } else {
            None
        }
    } {
        Trigger::AnyOf(vec![
            Trigger::AttackerBlockedBy {
                attacker: f.clone(),
                blocker: this,
            },
            Trigger::BecomesBlockedBy(f),
        ])
    } else if c.lit("~ blocks or becomes blocked by a creature") {
        // Once per creature it blocks or is blocked by, which is the
        // triggering object (CR 509.3a, 509.3d).
        Trigger::AnyOf(vec![
            Trigger::Blocks(this),
            Trigger::BecomesBlockedBy(ObjectFilter {
                types: vec!["creature".into()],
                ..ObjectFilter::default()
            }),
        ])
    } else if c.lit("~ blocks or becomes blocked") {
        Trigger::AnyOf(vec![
            Trigger::Blocks(this.clone()),
            Trigger::BecomesBlocked(this),
        ])
    } else if c.lit("~ becomes blocked") {
        Trigger::BecomesBlocked(this)
    } else if let Some(to) = if c.lit("~ deals damage to a player") {
        Some(PlayerRel::Any)
    } else if c.lit("~ deals damage to an opponent") {
        Some(PlayerRel::Opponent)
    } else {
        None
    } {
        // Any damage, combat or not (Abyssal Specter; CR 120.1).
        Trigger::CombatDamageToPlayer {
            one_or_more: false,
            any_damage: true,
            what: this,
            to,
        }
    } else if c.lit("~ deals damage") && c.done() {
        // "whenever ~ deals damage, you gain that much life" (CR 120.3).
        Trigger::DealsDamage(this)
    } else if matches!(
        c.s,
        "enchanted creature deals damage" | "equipped creature deals damage"
    ) {
        let whole = c.s;
        c.lit(whole);
        // Armadillo Cloak, Spirit Link (CR 303.4, 120.3).
        Trigger::DealsDamage(ObjectFilter {
            types: vec!["creature".into()],
            attached: true,
            ..ObjectFilter::default()
        })
    } else if let Some(k) = counters_put_on_this(&mut c) {
        // Basking Broodscale (CR 122.6).
        Trigger::CountersPutOnThis(k)
    } else if c.lit("~ becomes tapped") {
        // CR 701.26a.
        Trigger::BecomesTapped(this)
    } else if c.s == "~ is put into a graveyard from anywhere" {
        // Emrakul, the Aeons Torn: it triggers from the graveyard it went
        // to, whatever zone it left (CR 113.6k).
        c.lit("~ is put into a graveyard from anywhere");
        Trigger::PutIntoGraveyardFromAnywhere(this)
    } else if let Some(attacker) = {
        // "whenever ~ blocks a creature with flying" (High-Rise Sawjack):
        // once for each such creature it blocks (CR 509.3a).
        let mut p = c;
        if p.lit("~ blocks a ") || p.lit("~ blocks an ") {
            match filter(&mut p) {
                Some((f, false)) if p.done() && !f.this => {
                    c = p;
                    Some(f)
                }
                _ => None,
            }
        } else {
            None
        }
    } {
        Trigger::AttackerBlockedBy {
            attacker,
            blocker: this,
        }
    } else if c.lit("~ blocks") {
        Trigger::Blocks(this)
    } else if c.lit("~ attacks and isn't blocked") {
        // CR 509.3g.
        Trigger::AttacksUnblocked(this)
    } else if c.lit("~ attacks") || c.lit("~ attack") {
        // "whenever raph & leo attack": a plural name.
        Trigger::Attacks(this)
    } else if c.lit("~ deals combat damage to a player or planeswalker") {
        Trigger::DealsCombatDamageToPlayerOrPlaneswalker(this)
    } else if c.lit("~ deals combat damage to a player") {
        Trigger::DealsCombatDamageToPlayer(this)
    } else if c.lit("~ deals combat damage to an opponent") {
        // CR 510.3a; "that player" is the damaged opponent.
        Trigger::CombatDamageToPlayer {
            one_or_more: false,
            any_damage: false,
            what: this,
            to: PlayerRel::Opponent,
        }
    } else if c.lit("~ deals combat damage to a creature") {
        Trigger::DealsCombatDamageToCreature(this)
    } else if c.lit("~ leaves the battlefield") {
        Trigger::LeavesBattlefield(this)
    } else if c.lit("the beginning of combat on your turn") {
        // CR 507.1.
        Trigger::BeginningOf {
            step: StepName::BeginningOfCombat,
            whose: PlayerRel::You,
        }
    } else if c.lit("the beginning of combat on each player's turn") {
        Trigger::BeginningOf {
            step: StepName::BeginningOfCombat,
            whose: PlayerRel::Any,
        }
    } else if c.lit("the beginning of ") {
        let whose = if c.lit("your ") {
            PlayerRel::You
        } else if c.lit("each opponent's ") {
            PlayerRel::Opponent
        } else if c.lit("each player's ") || c.lit("each ") || c.lit("the ") {
            PlayerRel::Any
        } else {
            return None;
        };
        // CR 505.1: the first main phase is the precombat main phase.
        let step = if c.lit("upkeep") {
            StepName::Upkeep
        } else if c.lit("end step") {
            StepName::End
        } else if c.lit("draw step") {
            StepName::Draw
        } else if c.lit("precombat main phase") || c.lit("first main phase") {
            StepName::PrecombatMain
        } else if c.lit("postcombat main phase") || c.lit("second main phase") {
            StepName::PostcombatMain
        } else if whose == PlayerRel::Any && c.lit("combat") {
            // "at the beginning of each combat" (CR 507.1).
            StepName::BeginningOfCombat
        } else {
            return None;
        };
        Trigger::BeginningOf { step, whose }
    } else if let Some(by) = rel(&mut c) {
        if (c.s == "attack" || c.s == "attacks") && {
            c.s = "";
            true
        } {
            // "whenever you attack" (CR 508.3d).
            Trigger::PlayerAttacks(by)
        } else if c.lit("tap ") || c.lit("taps ") {
            // "whenever you tap a Swamp for mana" (a triggered mana ability,
            // CR 605.1b).
            c.number()?;
            c.lit(" ");
            let (what, false) = filter(&mut c)? else {
                return None;
            };
            if !c.lit(" for mana") || what.controller != PlayerRel::Any {
                return None;
            }
            Trigger::TapsForMana { by, what }
        } else if c.s == "activate a loyalty ability" || c.s == "activates a loyalty ability" {
            // CR 606.4: a loyalty ability's cost has a loyalty symbol.
            c.s = "";
            Trigger::Activates { by, loyalty: true }
        } else if c.s == "play a land" || c.s == "plays a land" {
            // CR 305.1: playing a land (a special action, not putting one
            // onto the battlefield).
            c.s = "";
            Trigger::PlaysLand { by, other: false }
        } else if c.s == "play another land" || c.s == "plays another land" {
            c.s = "";
            Trigger::PlaysLand { by, other: true }
        } else if c.s == "attack a player" || c.s == "attacks a player" {
            c.s = "";
            Trigger::AttacksAPlayer(by)
        } else if c.lit("attack with ") || c.lit("attacks with ") {
            // "whenever you attack with two or more creatures" (CR 508.3c).
            let n = u32::try_from(c.number()?).ok()?;
            if !c.lit(" or more ") {
                return None;
            }
            let (with, true) = filter(&mut c)? else {
                return None;
            };
            if with.controller != PlayerRel::Any {
                return None;
            }
            Trigger::PlayerAttacksWith {
                by,
                with,
                at_least: n,
            }
        } else if let Some((lands, spells, from)) = played_from(c.s) {
            c.s = "";
            Trigger::Plays {
                by,
                lands,
                spells,
                from,
            }
        } else if c.lit("casts their second spell each turn")
            || c.lit("cast your second spell each turn")
        {
            Trigger::Cast {
                by,
                spell: ObjectFilter::default(),
                first_each_turn: false,
                second_each_turn: true,
                or_copy: false,
            }
        } else if let Some(or_copy) = if c.lit("cast or copy ") || c.lit("casts or copies ") {
            // "whenever you cast or copy an instant or sorcery spell"
            // (Archmage Emeritus; a copy isn't cast, CR 707.10).
            Some(true)
        } else if c.lit("casts ") || c.lit("cast ") {
            Some(false)
        } else {
            None
        } {
            c.number()?;
            c.lit(" ");
            let mut spell = if c.lit("spell") {
                ObjectFilter::default()
            } else if c.lit("spirit or arcane spell") {
                // Spirit is a creature type, Arcane a spell type (CR 205.3m,
                // 205.3k): either one.
                ObjectFilter {
                    subtypes: vec!["Spirit".into(), "Arcane".into()],
                    ..ObjectFilter::default()
                }
            } else {
                let (f, _) = filter(&mut c)?;
                if !c.lit(" spell") {
                    return None;
                }
                f
            };
            // "… spell of the chosen type", "… with power 5 or greater",
            // "… with mana value 3 or greater" (Vanquisher's Banner, Gwenna).
            if c.lit(" of the chosen type") {
                spell.chosen_subtype = Some("chosen_type".into());
            }
            // "whenever you cast a spell that targets ~" (heroic).
            if c.lit(" that targets ~") {
                spell.targets_this = true;
            }
            let mut probe = c;
            if probe.lit(" with ") {
                let power = probe.lit("power ");
                if power || probe.lit("mana value ") {
                    let n = probe.number()?;
                    let greater = probe.lit(" or greater");
                    if !greater && !probe.lit(" or less") {
                        return None;
                    }
                    match (power, greater) {
                        (true, true) => spell.min_power = i32::try_from(n).ok(),
                        (true, false) => spell.max_power = i32::try_from(n).ok(),
                        (false, true) => spell.min_mana_value = u32::try_from(n).ok(),
                        (false, false) => spell.max_mana_value = u32::try_from(n).ok(),
                    }
                    c = probe;
                }
            }
            Trigger::Cast {
                by,
                spell,
                first_each_turn: false,
                second_each_turn: false,
                or_copy,
            }
        } else if c.lit("draws their second card each turn")
            || c.lit("draw your second card each turn")
        {
            // Faerie Mastermind, Lat-Nam Adept.
            Trigger::Draws {
                by,
                except_first_in_draw_step: false,
                second_each_turn: true,
            }
        } else if c.lit("draws a card") || c.lit("draw a card") {
            Trigger::Draws {
                by,
                except_first_in_draw_step: false,
                second_each_turn: false,
            }
        } else if c.lit("sacrifices ") || c.lit("sacrifice ") {
            if !c.s.starts_with("another ") {
                c.number()?;
                c.lit(" ");
            }
            let (what, false) = filter(&mut c)? else {
                return None;
            };
            Trigger::Sacrifices { by, what }
        } else if c.lit("discards a card")
            || c.lit("discard a card")
            // Cycling discards the card, so "cycle or discard" is one
            // discard trigger: it triggers once per cycle (CR 702.29a).
            || (by == PlayerRel::You && c.lit("cycle or discard a card"))
        {
            Trigger::Discards { by }
        } else if c.lit("gains life") || c.lit("gain life") {
            Trigger::GainsLife { by }
        } else if c.lit("creates a token") || c.lit("create a token") {
            Trigger::CreatesToken { by }
        } else if c.lit("wins a coin flip") || c.lit("win a coin flip") {
            Trigger::WinsCoinFlip { by }
        } else if c.lit("commits a crime") || c.lit("commit a crime") {
            Trigger::CommitsCrime { by }
        } else if c.lit("loses life") || c.lit("lose life") {
            Trigger::LosesLife { by, exactly: None }
        } else {
            return None;
        }
    } else {
        // "a/an/another <filter> enters [under your control]" / "… dies"
        let another = c.lit("another ");
        let one_or_more = !another && c.lit("one or more ");
        // "equipped creature deals combat damage" (what this is attached to).
        let attached = c.s.starts_with("equipped creature")
            || c.s.starts_with("enchanted ")
            || c.s.starts_with("fortified land")
            || c.s.starts_with("your ring-bearer");
        if !another && !one_or_more && !attached {
            c.number()?;
            c.lit(" ");
        }
        // "one or more other creatures die", "… enter" (plural verbs).
        if one_or_more {
            let (f, true) = filter(&mut c)? else {
                return None;
            };
            let t = if c.lit(" die") {
                Trigger::Dies(f)
            } else if c.lit(" enter") {
                Trigger::Enters(f)
            } else if c.lit(" are put into your graveyard from anywhere") {
                // "one or more permanent cards are put into your graveyard
                // from anywhere" (Moonshadow).
                let mut f = f;
                f.owner = PlayerRel::You;
                f.token = Some(false);
                Trigger::PutIntoGraveyardFromAnywhere(f)
            } else if c.lit(" deal combat damage to a player")
                // "one or more creatures … each with power greater than its
                // base power deals combat damage" (Kutzil): "each" takes
                // the singular verb.
                || (f.power_above_base && c.lit(" deals combat damage to a player"))
            {
                // Once for each player dealt combat damage by them in a
                // combat damage step (CR 510.2, 603.2c).
                Trigger::CombatDamageToPlayer {
                    one_or_more: true,
                    any_damage: false,
                    what: f,
                    to: PlayerRel::Any,
                }
            } else if c.lit(" deal combat damage to an opponent") {
                Trigger::CombatDamageToPlayer {
                    one_or_more: true,
                    any_damage: false,
                    what: f,
                    to: PlayerRel::Opponent,
                }
            } else {
                return None;
            };
            return c.done().then_some(t);
        }
        let (mut f, _) = filter(&mut c)?;
        f.other |= another;
        if c.lit(" enters") {
            if c.lit(" under your control") {
                f.controller = PlayerRel::You;
            }
            // "whenever a permanent you control enters tapped".
            if c.lit(" tapped") {
                f.tapped = Some(true);
            }
            Trigger::Enters(f)
        } else if c.lit(" dies") {
            Trigger::Dies(f)
        } else if c.lit(" attacks or blocks") {
            // "whenever enchanted creature attacks or blocks" (CR 508.3a, 509.3a).
            Trigger::AnyOf(vec![Trigger::Attacks(f.clone()), Trigger::Blocks(f)])
        } else if c.lit(" attacks alone") {
            // "whenever a creature you control attacks alone" (CR 506.5).
            Trigger::AttacksAlone(f)
        } else if c.lit(" attacks") {
            // "whenever a creature you control attacks" (CR 508.3a).
            Trigger::Attacks(f)
        } else if c.lit(" is put into your graveyard from anywhere") {
            // "whenever a creature card is put into your graveyard from anywhere".
            f.owner = PlayerRel::You;
            f.token = Some(false);
            Trigger::PutIntoGraveyardFromAnywhere(f)
        } else if c.lit(" is put into an opponent's graveyard from anywhere") {
            f.owner = PlayerRel::Opponent;
            f.token = Some(false);
            Trigger::PutIntoGraveyardFromAnywhere(f)
        } else if c.lit(" becomes blocked") {
            // CR 509.3c: once per combat, as its first blocker is declared.
            Trigger::BecomesBlocked(f)
        } else if c.lit(" blocks") {
            // "whenever a creature you control blocks" (CR 509.3a).
            Trigger::Blocks(f)
        } else if c.lit(" becomes tapped") {
            Trigger::BecomesTapped(f)
        } else if c.lit(" explores") {
            Trigger::Explores(f)
        } else if c.lit(" deals combat damage to a player or planeswalker") {
            Trigger::DealsCombatDamageToPlayerOrPlaneswalker(f)
        } else if c.lit(" deals combat damage to a player") {
            Trigger::DealsCombatDamageToPlayer(f)
        } else if c.lit(" deals combat damage to an opponent") {
            Trigger::CombatDamageToPlayer {
                one_or_more: false,
                any_damage: false,
                what: f,
                to: PlayerRel::Opponent,
            }
        } else if let Some(to) = if c.lit(" deals damage to a player") {
            Some(PlayerRel::Any)
        } else if c.lit(" deals damage to an opponent") {
            Some(PlayerRel::Opponent)
        } else if c.lit(" deals damage to you") {
            Some(PlayerRel::You)
        } else {
            None
        } {
            // Any damage, combat or not (Curiosity; CR 120.1).
            Trigger::CombatDamageToPlayer {
                one_or_more: false,
                any_damage: true,
                what: f,
                to,
            }
        } else if c.lit(" is turned face up") {
            Trigger::TurnedFaceUp(f)
        } else if c.lit(" leaves the battlefield") {
            Trigger::LeavesBattlefield(f)
        } else {
            return None;
        }
    };
    c.done().then_some(t)
}

/// Whether a trigger's subject is an object other than this one.
/// "~ or another [object]": a trigger about this or another object.
fn trigger_about_either(t: &Trigger) -> bool {
    matches!(t, Trigger::AnyOf(v) if v.iter().any(trigger_about_other))
}

fn trigger_about_other(t: &Trigger) -> bool {
    match t {
        Trigger::Enters(f)
        | Trigger::Dies(f)
        | Trigger::LeavesBattlefield(f)
        | Trigger::Attacks(f)
        | Trigger::Blocks(f)
        | Trigger::BecomesTapped(f)
        | Trigger::AttacksAlone(f)
        | Trigger::BecomesBlocked(f)
        | Trigger::DealtDamage(f)
        // "when enchanted creature deals combat damage to a player,
        // sacrifice it" (Breath of Fury): the creature that dealt it.
        | Trigger::DealsCombatDamageToPlayer(f)
        | Trigger::DealsCombatDamageToPlayerOrPlaneswalker(f)
        | Trigger::Sacrifices { what: f, .. } => !f.this,
        // "whenever a creature deals damage to you, destroy it" (No Mercy):
        // the creature that dealt it (CR 603.2).
        Trigger::CombatDamageToPlayer { what, one_or_more: false, .. } => !what.this,
        // "whenever ~ deals combat damage to a creature, tap that creature":
        // the creature dealt damage.
        Trigger::DealsCombatDamageToCreature(_) => true,
        // "whenever enchanted creature attacks or blocks": each part's object.
        Trigger::AnyOf(v) => !v.is_empty() && v.iter().all(trigger_about_other),
        _ => false,
    }
}

fn triggered(line: &str) -> Option<Ability> {
    let mut c = Cur::new(line);
    if !(c.lit("when ") || c.lit("whenever ") || c.lit("at ")) {
        return None;
    }
    // The trigger ends at the first comma that leaves a parseable trigger.
    let body = c.s;
    let mut start = 0;
    while let Some(off) = body[start..].find(", ") {
        let split = start + off;
        // "whenever … while ~ has a -1/-1 counter on it, …": a condition on
        // the trigger event (Moonshadow).
        let (head, while_cond) = match body[..split].rsplit_once(" while ") {
            Some((h, w)) => match activation_condition(w) {
                Some(c) => (h, Some(c)),
                None => (&body[..split], None),
            },
            None => (&body[..split], None),
        };
        // "at the beginning of the upkeep of enchanted creature's
        // controller" (Stab Wound): each upkeep, but only that player's
        // (Dance of the Dead's condition).
        let attached_upkeep = matches!(
            head,
            "the beginning of the upkeep of enchanted creature's controller"
                | "the beginning of the upkeep of enchanted permanent's controller"
        );
        let phrase = if attached_upkeep {
            Some(Trigger::BeginningOf {
                step: StepName::Upkeep,
                whose: PlayerRel::Any,
            })
        } else {
            trigger_phrase(head)
        };
        if let Some(trigger) = phrase {
            let mut ctx = Ctx {
                trigger: true,
                about_other: trigger_about_other(&trigger),
                about_either: trigger_about_either(&trigger),
                attached_trigger: attached_upkeep,
                ..Ctx::default()
            };
            let mut rest = &body[split + 2..];
            // "This ability triggers only once each turn" (CR 603.2h).
            let once = match rest
                .trim_end_matches('.')
                .strip_suffix(". this ability triggers only once each turn")
            {
                Some(r) => {
                    rest = r;
                    true
                }
                // "whenever ~ attacks for the first time each turn" (Aurelia):
                // an attack trigger that triggers only once each turn.
                None => &body[..split] == FIRST_ATTACK,
            };
            // "Whenever one or more [creatures] die/enter": with "only once
            // each turn", one trigger per event is the same as one per batch.
            // "deal combat damage to a player" is a true batch trigger (once
            // per player per combat damage step, CR 510.2).
            // Without it, "die", "leave" and "attack" are once per batch of
            // simultaneous events (CR 603.2c); others aren't supported yet.
            let batch = body[..split].starts_with("one or more ")
                && !once
                && !body[..split].contains(" deal combat damage to ")
                && !body[..split].contains(" deals combat damage to ");
            if batch
                && !matches!(
                    trigger,
                    Trigger::Dies(_)
                        | Trigger::LeavesBattlefield(_)
                        | Trigger::Attacks(_)
                        | Trigger::PutIntoGraveyardFromAnywhere(_)
                        // One placement is one event (CR 122.6).
                        | Trigger::CountersPutOnThis(_)
                        | Trigger::LosesLife {
                            exactly: Some(_),
                            ..
                        }
                )
            {
                return None;
            }
            // An intervening "if" clause (CR 603.4).
            let mut condition = None;
            if let Some(r) = rest.strip_prefix("if no mana was spent to cast it, ") {
                condition = Some(Condition::Not(Box::new(Condition::AtLeast(
                    Quantity::Expr(QuantityExpr::ManaSpentToCast(ObjectRef::Triggering)),
                    Quantity::Fixed(1),
                ))));
                rest = r;
            } else if let Some(r) = rest.strip_prefix("if ")
                && let Some((cond, after)) = r.split_once(", ")
                && let Some(c) = activation_condition(cond)
            {
                // "if you control three or more creatures, …" (CR 603.4).
                condition = Some(c);
                rest = after;
            }
            if let Some(w) = while_cond.clone() {
                if condition.is_some() {
                    return None;
                }
                condition = Some(Condition::WhileTriggered(Box::new(w)));
            }
            if attached_upkeep {
                if condition.is_some() {
                    return None;
                }
                condition = Some(Condition::ActivePlayerControlsAttached);
            }
            ctx.attached_it = matches!(condition, Some(Condition::AttachedToMatches(_)));
            // "you may pay {2}. if you do, return ~ from your graveyard to
            // your hand" (Vivi's Persistence): the ability works only from
            // the graveyard (CR 113.6m).
            let from_graveyard;
            let rest = if condition.is_none()
                && rest
                    .trim_end_matches(".")
                    .ends_with("return ~ from your graveyard to your hand")
                && rest.matches('~').count() == 1
            {
                condition = Some(Condition::ThisInGraveyard);
                from_graveyard = rest.replace(
                    "return ~ from your graveyard to your hand",
                    "return ~ to its owner's hand",
                );
                from_graveyard.as_str()
            } else {
                rest
            };
            let mut effect = effect_text(rest, &mut ctx)?;
            // "whenever a creature an opponent controls dies, its controller
            // …": "its" is the triggering object's.
            if matches!(&trigger, Trigger::Enters(f) | Trigger::Dies(f) if !f.this) {
                let json = serde_json::to_string(&effect).unwrap_or_default();
                if json.contains(r#"{"controller_of":"this"}"#) {
                    let fixed = json.replace(
                        r#"{"controller_of":"this"}"#,
                        r#"{"controller_of":"triggering"}"#,
                    );
                    effect = serde_json::from_str(&fixed).unwrap_or(effect);
                }
            }
            // "when ~ is put into a graveyard from the battlefield, return it
            // to its owner's hand" (Rancor): "it" is the card it became in the
            // graveyard (CR 400.7e), not the permanent that left.
            if matches!(&trigger, Trigger::Dies(f) if f.this) {
                let json = serde_json::to_string(&effect).unwrap_or_default();
                if json.contains(r#"{"move":{"what":{"one":"this"}"#) {
                    let fixed = json.replace(
                        r#"{"move":{"what":{"one":"this"}"#,
                        r#"{"move":{"what":{"one":{"remembered":"became"}}"#,
                    );
                    effect = serde_json::from_str(&fixed).unwrap_or(effect);
                }
            }
            // "whenever a creature you control dies, put it on the bottom of
            // its owner's library" (The Cauldron of Eternity): the card it
            // became in the graveyard (CR 400.7).
            if matches!(&trigger, Trigger::Dies(f) if !f.this) {
                let json = serde_json::to_string(&effect).unwrap_or_default();
                let it = r#"{"move":{"what":{"one":"triggering"},"to":"#;
                let fixed = json.replace(
                    it,
                    r#"{"move":{"what":{"one":{"remembered":"became"}},"to":"#,
                );
                if fixed != json {
                    effect = serde_json::from_str(&fixed).unwrap_or(effect);
                }
            }
            // "whenever a creature an opponent controls dies, exile it"
            // (Patron of the Vein): the card it became in the graveyard
            // (CR 400.7e).
            if let Trigger::Dies(f) = &trigger {
                let json = serde_json::to_string(&effect).unwrap_or_default();
                let it = if f.this {
                    r#"{"exile":{"what":{"one":"this"}"#
                } else {
                    r#"{"exile":{"what":{"one":"triggering"}"#
                };
                let fixed = json.replace(it, r#"{"exile":{"what":{"one":{"remembered":"became"}}"#);
                if fixed != json {
                    effect = serde_json::from_str(&fixed).unwrap_or(effect);
                }
            }
            // "whenever one or more creature cards are put into your
            // graveyard, put that many …" (Voracious Brood): "that many" is
            // the size of the batch, which the engine doesn't count yet (it
            // keeps the first event, CR 603.2c). Leave it unsupported.
            if batch
                && serde_json::to_string(&effect)
                    .unwrap_or_default()
                    .contains(r#""amount":"triggering_amount""#)
            {
                return None;
            }
            return Some(Ability::Triggered(TriggeredAbility {
                trigger,
                condition,
                targets: ctx.targets,
                effect,
                resolves_anyway: false,
                once_each_turn: once,
                one_or_more: batch,
            }));
        }
        start = split + 2;
    }
    None
}

/// A token's quoted ability ("at the beginning of the end step, sacrifice
/// this token.", "when this token dies, draw a card."): "this token" is the
/// object that has it, read as `~`.
#[inline(never)]
fn quoted_token_ability(inner: &str) -> Option<Ability> {
    let text = inner.trim_end_matches('.').replace("this token", "~");
    if text.contains('"') {
        return None;
    }
    triggered(&text)
        .or_else(|| activated(&text))
        .or_else(|| static_line(&text))
}

/// "Lands you control have \"{T}: Add one mana of any color.\"" (Chromatic
/// Lantern, Cryptolith Rite; layer 6, CR 613.1f): the quoted ability is an
/// activated one. Kept out of [`static_line`] (and calling the activated
/// parser directly) so the nested parse stays shallow.
#[inline(never)]
fn quoted_grant(l: &str) -> Option<Ability> {
    // "equipped creature gets +1/+0, has \"whenever you cast a noncreature
    // spell, ~ deals 1 damage to each opponent,\" and is a wizard in addition
    // to its other types" (Black Mage's Rod; layers 4, 6 and 7c, CR 613.1).
    if let Some(rest) = l.strip_prefix("equipped creature gets ")
        && let Some((pt, rest)) = rest.split_once(", has \"")
        && let Some((inner, sub)) = rest
            .split_once(",\" and is a ")
            .or_else(|| rest.split_once(",\" and is an "))
        && let Some(sub) = sub.strip_suffix(" in addition to its other types")
        && !inner.contains('"')
    {
        let mut c = Cur::new(pt);
        let (power, toughness) = pt_mod(&mut c)?;
        let mut s = Cur::new(sub);
        let (sub, false) = creature_type(&mut s)? else {
            return None;
        };
        if !c.done() || !s.done() {
            return None;
        }
        let ability = triggered(inner).or_else(|| activated(inner))?;
        let affected = ObjectFilter {
            attached: true,
            types: vec!["creature".into()],
            ..ObjectFilter::default()
        };
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::Multi(vec![
                StaticEffect::Pump {
                    affected: affected.clone(),
                    power,
                    toughness,
                },
                StaticEffect::GrantAbility {
                    affected: affected.clone(),
                    ability: Box::new(ability),
                },
                StaticEffect::AddTypes {
                    affected,
                    types: Vec::new(),
                    subtypes: vec![sub],
                    outside: false,
                },
            ]),
            condition: None,
        }));
    }
    let (group, quoted) = l
        .split_once(" have \"")
        .or_else(|| l.split_once(" has \""))?;
    let inner = quoted.strip_suffix('"')?;
    if inner.contains('"') {
        return None;
    }
    // "all creatures have \"…\"" (The Tabernacle at Pendrell Vale).
    let all = group.starts_with("all ");
    let group = group.strip_prefix("all ").unwrap_or(group);
    let mut c = Cur::new(group);
    // "creatures you control have", "equipped creature has".
    let (f, plural) = filter(&mut c)?;
    if !(plural || f.attached) || !c.done() || f.zone.is_some() {
        return None;
    }
    if all != (f.controller == PlayerRel::Any && !f.attached && !f.other) {
        return None;
    }
    // "equipped creature has \"whenever ~ attacks, draw a card.\"": in the
    // granted ability, "~" is the creature that has it. But "permanents
    // named ~" there names the granting card (Food Fight; CR 201.2), which
    // the holder's same-name filter can't express: leave it unparsed.
    if inner.contains("named ~") {
        return None;
    }
    let ability = activated(inner).or_else(|| triggered(inner.trim_end_matches('.')))?;
    Some(Ability::Static(StaticAbility {
        effect: StaticEffect::GrantAbility {
            affected: f,
            ability: Box::new(ability),
        },
        condition: None,
    }))
}

fn static_line(line: &str) -> Option<Ability> {
    let l = line.trim_end_matches('.');
    // Rootpath Purifier (CR 205.4a, 611.3a).
    if l == "lands you control and land cards in your library are basic" {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::AddSupertype {
                affected: ObjectFilter {
                    types: vec!["land".into()],
                    controller: PlayerRel::You,
                    ..ObjectFilter::default()
                },
                supertype: "Basic".into(),
                outside_zone: Some(ZoneName::Library),
            },
            condition: None,
        }));
    }
    // "other creatures you control have \"ward—pay 2 life.\"" (Hexing
    // Squelcher): a quoted keyword is the keyword (CR 702.21a).
    if let Some((head, tail)) = l.split_once(" have \"ward")
        && let Some(inner) = tail.strip_suffix(".\"")
        && !inner.contains('"')
    {
        return static_line(&format!("{head} have ward{inner}"));
    }
    let this = ObjectFilter {
        this: true,
        ..ObjectFilter::default()
    };
    // "lands you control are every basic land type in addition to their
    // other types" (Dryad of the Ilysian Grove; layer 4, CR 305.6, 305.7).
    // "enchanted land is every basic land type in addition to its other
    // types" (Nylea's Presence).
    let every_basic = l
        .strip_suffix(" are every basic land type in addition to their other types")
        .and_then(plural_group)
        .or_else(|| {
            let group =
                l.strip_suffix(" is every basic land type in addition to its other types")?;
            let mut c = Cur::new(group);
            match filter(&mut c)? {
                (f, false) if c.done() && f.attached => Some(f),
                _ => None,
            }
        });
    if let Some(affected) = every_basic
        && affected.types == ["land"]
    {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::AddTypes {
                affected,
                types: Vec::new(),
                subtypes: BASIC_LANDWALKS.iter().map(|s| (*s).into()).collect(),
                outside: false,
            },
            condition: None,
        }));
    }
    // "nontoken creatures you control are forest lands in addition to their
    // other types" (Ashaya, Soul of the Wild; layer 4, CR 205.1b, 305.6).
    if let Some(head) = l.strip_suffix(" lands in addition to their other types")
        && let Some((group, basic)) = head.rsplit_once(" are ")
        && let Some(land) = ["plains", "island", "swamp", "mountain", "forest"]
            .iter()
            .position(|b| *b == basic)
        && let Some(affected) = plural_group(group)
    {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::AddTypes {
                affected,
                types: vec!["land".into()],
                subtypes: vec![BASIC_LANDWALKS[land].into()],
                outside: false,
            },
            condition: None,
        }));
    }
    // "vehicle creatures you control are the chosen creature type in
    // addition to their other types" (Lifecraft Engine; CR 205.3m).
    if let Some(group) =
        l.strip_suffix(" are the chosen creature type in addition to their other types")
        && let mut g = Cur::new(group.strip_prefix("vehicle ").unwrap_or(group))
        && let Some((mut affected, true)) = filter(&mut g)
        && g.done()
    {
        if group.starts_with("vehicle ") {
            affected.subtypes.push("Vehicle".into());
        }
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::AddCreatureTypes {
                affected,
                chosen: Some("chosen_type".into()),
                outside: false,
            },
            condition: None,
        }));
    }
    // "~ is the chosen type in addition to its other types" (Adaptive
    // Automaton; layer 4, CR 205.3m).
    if l == "~ is the chosen type in addition to its other types" {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::AddCreatureTypes {
                affected: this,
                chosen: Some("chosen_type".into()),
                outside: false,
            },
            condition: None,
        }));
    }
    // "nonland permanents you control are artifacts in addition to their
    // other types" (Encroaching Mycosynth) and "creatures you control are
    // every creature type" (Maskwood Nexus; CR 205.3m), each optionally with
    // "the same is true for [spells] you control and [cards] you own that
    // aren't on the battlefield" (layer 4 in every zone, CR 611.3a, 613.1d).
    {
        let (base, outside) = match l.split_once(". the same is true for ") {
            Some((b, _)) => (b, true),
            None => (l, false),
        };
        let effect = if let Some(group) =
            base.strip_suffix(" are artifacts in addition to their other types")
            && let Some(affected) = plural_group(group)
        {
            Some(StaticEffect::AddTypes {
                affected,
                types: vec!["artifact".into()],
                subtypes: Vec::new(),
                outside,
            })
        } else if let Some(group) = base.strip_suffix(" are every creature type")
            && let Some(affected) = plural_group(group)
        {
            Some(StaticEffect::AddCreatureTypes {
                affected,
                chosen: None,
                outside,
            })
        } else {
            None
        };
        if let Some(effect) = effect {
            return Some(Ability::Static(StaticAbility {
                effect,
                condition: None,
            }));
        }
    }
    // "equipped creature gets +1/+1 and is all creature types" (Stalactite
    // Dagger; layers 4 and 7c, CR 205.3m).
    if let Some(head) = l.strip_suffix(" and is all creature types")
        && let Some(Ability::Static(StaticAbility {
            effect: pump @ StaticEffect::Pump { .. },
            condition: None,
        })) = static_line(head)
    {
        let StaticEffect::Pump { affected, .. } = &pump else {
            return None;
        };
        let affected = affected.clone();
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::Multi(vec![
                pump,
                StaticEffect::AddCreatureTypes {
                    affected,
                    chosen: None,
                    outside: false,
                },
            ]),
            condition: None,
        }));
    }
    if l == "~ enters tapped" {
        return Some(Ability::Replacement(ReplacementAbility {
            event: ReplaceEvent::WouldEnter(this),
            instead: Effect::EntersTapped,
            condition: None,
        }));
    }
    // "This land enters tapped unless you control two or more other lands"
    // (CR 614.1c): the replacement applies when the condition fails.
    // "If you control two or more other lands, ~ enters tapped" (Hall of
    // Storm Giants): the "unless" condition's opposite.
    if let Some(a) = enters_tapped_if(l) {
        return Some(a);
    }
    if let Some(a) = devotion_not_creature(l) {
        return Some(a);
    }
    if let Some(a) = triggers_additional_time(l) {
        return Some(a);
    }
    if let Some(a) = untap_during_others(l) {
        return Some(a);
    }
    if let Some(a) = filtered_flash(l) {
        return Some(a);
    }
    if let Some(a) = caused_triggers_additional_time(l) {
        return Some(a);
    }
    if let Some(rest) = l.strip_prefix("~ enters tapped unless ")
        && let Some(cond) = unless_condition(rest)
    {
        return Some(Ability::Replacement(ReplacementAbility {
            event: ReplaceEvent::WouldEnter(this),
            instead: Effect::EntersTapped,
            condition: Some(cond),
        }));
    }
    // "~ doesn't untap during your untap step if it has a depletion counter
    // on it" (Veldt; CR 502.3).
    if let Some(cond) = l
        .strip_prefix("~ doesn't untap during your untap step if it has ")
        .and_then(|r| activation_condition(&format!("~ has {r}")))
    {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::DoesntUntap(this),
            condition: Some(cond),
        }));
    }
    if l == "~ doesn't untap during your untap step" {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::DoesntUntap(this),
            condition: None,
        }));
    }
    if l == "skip your draw step" {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::SkipStep {
                who: PlayerRel::You,
                step: StepName::Draw,
            },
            condition: None,
        }));
    }
    // "~ can't attack unless defending player controls an Island" (CR 508.1c).
    if let Some(rest) = l
        .strip_prefix("~ can't attack unless defending player controls a ")
        .or_else(|| l.strip_prefix("~ can't attack unless defending player controls an "))
    {
        let mut c = Cur::new(rest);
        if let Some((f, false)) = filter(&mut c)
            && c.done()
            && f.controller == PlayerRel::Any
        {
            return Some(Ability::Static(StaticAbility {
                effect: StaticEffect::Rule(RuleMod::CantAttackUnlessDefenderControls(f)),
                condition: None,
            }));
        }
        return None;
    }
    // "~ can't attack if defending player controls an untapped land" and
    // "~ can't be blocked as long as defending player controls an
    // artifact" (CR 508.1c, 509.1b).
    for (head, block) in [
        ("~ can't attack if defending player controls ", false),
        (
            "~ can't be blocked as long as defending player controls ",
            true,
        ),
    ] {
        let Some(rest) = l.strip_prefix(head) else {
            continue;
        };
        let rest = rest
            .strip_prefix("an ")
            .or_else(|| rest.strip_prefix("a "))?;
        let mut c = Cur::new(rest);
        let (f, false) = filter(&mut c)? else {
            return None;
        };
        if !c.done() || f.controller != PlayerRel::Any || f.this {
            return None;
        }
        let m = if block {
            RuleMod::CantBeBlockedIfDefenderControls(f)
        } else {
            RuleMod::CantAttackIfDefenderControls(f)
        };
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::Rule(m),
            condition: None,
        }));
    }
    if let Some(m) = multiplier_line(l) {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::Rule(m),
            condition: None,
        }));
    }
    // "nonland permanent cards in your graveyard have retrace" (Six;
    // CR 702.81a).
    if let Some(head) = l.strip_suffix(" in your graveyard have retrace") {
        let mut c = Cur::new(head);
        if let Some((mut f, true)) = filter(&mut c)
            && c.done()
            && f.zone.is_none()
        {
            f.zone = Some(ZoneName::Graveyard);
            f.owner = PlayerRel::You;
            return Some(Ability::Static(StaticAbility {
                effect: StaticEffect::GrantRetrace { affected: f },
                condition: None,
            }));
        }
    }
    // "dinosaur spells you cast have prowl {2}{r}" (CR 702.76a).
    if let Some((head, cost)) = l.split_once(" spells you cast have prowl ")
        && !cost.is_empty()
        && cost.chars().all(|ch| "{}0123456789wubrgcx".contains(ch))
        && cost.starts_with('{')
        && cost.ends_with('}')
    {
        let mut c = Cur::new(head);
        if let Some((sub, false)) = creature_type(&mut c)
            && c.done()
        {
            return Some(Ability::Static(StaticAbility {
                effect: StaticEffect::GrantProwl {
                    affected: ObjectFilter {
                        subtypes: vec![sub],
                        ..ObjectFilter::default()
                    },
                    cost: vec![CostPart::Mana(cost.to_uppercase())],
                },
                condition: None,
            }));
        }
    }
    if (l.contains(" have \"") || l.contains(" has \""))
        && let Some(a) = quoted_grant(l)
    {
        return Some(a);
    }
    if l == "you may spend mana as though it were mana of any color" {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::Rule(RuleMod::SpendManaAsAnyColor),
            condition: None,
        }));
    }
    if l == "you may spend blue mana as though it were mana of any color to pay the activation costs of ~'s abilities"
    {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::Rule(RuleMod::BlueAsAnyColorForOwnAbilities),
            condition: None,
        }));
    }
    if let Some(rest) = l
        .strip_prefix("your opponents can't cast spells")
        .or_else(|| l.strip_prefix("each opponent can't cast spells"))
    {
        let condition = match rest {
            "" => None,
            " during your turn" => Some(Condition::YourTurn),
            _ => return None,
        };
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::CantCast {
                who: PlayerRel::Opponent,
                spells: ObjectFilter::default(),
            },
            condition,
        }));
    }
    // Leylines (CR 103.6a): an opening-hand action.
    if l == "if ~ is in your opening hand, you may begin the game with it on the battlefield"
        || l == "if ~ is in your opening hand, you may begin the game with him on the battlefield"
        || l == "if ~ is in your opening hand, you may begin the game with her on the battlefield"
    {
        return Some(Ability::OpeningHand(crate::ir::OpeningHand {
            not_starting_player: false,
            effect: Effect::Move {
                what: ObjectSet::One(ObjectRef::This),
                to: Destination::Battlefield,
                under_owners: false,
            },
        }));
    }
    if l == "~ enters prepared" {
        return Some(Ability::Keyword(Keyword::EntersPrepared));
    }
    if l == "you may choose not to untap ~ during your untap step" {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::Rule(RuleMod::MayChooseNotToUntap),
            condition: None,
        }));
    }
    // Mjölnir: a replacement effect on the equipped creature's damage (CR
    // 614.1a).
    if l == "double all damage equipped creature would deal" {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::Rule(RuleMod::AttachedDamageMultiplied(2)),
            condition: None,
        }));
    }
    // "Companion—[condition]" functions outside the game (CR 702.139a).
    // "A deck can have any number of cards named ~" / "up to seven cards
    // named ~" (CR 100.2a): a deck-construction rule (the deck checker reads
    // it), with no effect in the game.
    if l == "~ can be your commander"
        || l.starts_with("companion — ")
        || (l.starts_with("a deck can have ") && l.ends_with(" cards named ~"))
    {
        return Some(Ability::Keyword(Keyword::Deckbuilding(l.into())));
    }
    // "activated abilities of lands you control cost {1} less to activate"
    // (Blossoming Tortoise; CR 601.2f, 602.2b).
    if let Some(rest) = l.strip_prefix("activated abilities of ")
        && let Some((group, tail)) = rest.split_once(" cost {")
        && let Some(n) = tail.strip_suffix("} less to activate")
        && let Ok(amount) = n.parse::<u32>()
        && let mut g = Cur::new(group)
        && let Some((affected, true)) = filter(&mut g)
        && g.done()
    {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::ActivationCostReduction {
                affected,
                amount,
                by_you: false,
                to_zero: true,
            },
            condition: None,
        }));
    }
    // Zirda, the Dawnwaker (CR 601.2f, 602.2b; mana abilities aren't
    // reduced, CR 605.1a).
    if let Some(rest) = l.strip_prefix("abilities you activate that aren't mana abilities cost {")
        && let Some((n, tail)) = rest.split_once('}')
        && tail
            == " less to activate. this effect can't reduce the mana in that cost to less than one mana"
        && let Ok(amount) = n.parse::<u32>()
    {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::ActivationCostReduction {
                affected: ObjectFilter::default(),
                amount,
                by_you: true,
                to_zero: false,
            },
            condition: None,
        }));
    }
    if let Some((saddles, rest)) = l
        .strip_prefix("~ saddles mounts and crews vehicles as though its power were ")
        .map(|r| (true, r))
        .or_else(|| {
            l.strip_prefix("~ crews vehicles as though its power were ")
                .map(|r| (false, r))
        })
        && let Some(n) = rest.strip_suffix(" greater")
        && let Ok(n) = n.parse::<i32>()
        && n >= 1
    {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::Rule(RuleMod::CrewPowerBonus { n, saddles }),
            condition: None,
        }));
    }
    if l == "~ can't be blocked by more than one creature" {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::Rule(RuleMod::CantBeBlockedByMoreThanOne),
            condition: None,
        }));
    }
    // "If a creature dealt damage by ~ this turn would die, exile it
    // instead" (Kumano's Pupils; CR 614.1a, 700.4).
    if l == "if a creature dealt damage by ~ this turn would die, exile it instead" {
        return Some(Ability::Replacement(ReplacementAbility {
            event: ReplaceEvent::WouldGoToGraveyard(ObjectFilter {
                types: vec!["creature".into()],
                dealt_damage_by_this: true,
                ..ObjectFilter::default()
            }),
            instead: Effect::Exile {
                what: ObjectSet::One(ObjectRef::Triggering),
                face_down: false,
                remember: None,
            },
            condition: None,
        }));
    }
    // "If ~ would die, exile it instead"; "if a creature an opponent
    // controls would die, exile it instead" (Kalitas). Dying is going from
    // the battlefield to a graveyard (CR 700.4, 614.1a).
    let dies = if l == "if ~ would die, exile it instead" {
        Some(ObjectFilter {
            this: true,
            ..ObjectFilter::default()
        })
    } else if l == "if a creature an opponent controls would die, exile it instead" {
        Some(ObjectFilter {
            types: vec!["creature".into()],
            controller: PlayerRel::Opponent,
            ..ObjectFilter::default()
        })
    } else if l == "if a nontoken creature would die, exile it instead" {
        Some(ObjectFilter {
            types: vec!["creature".into()],
            token: Some(false),
            ..ObjectFilter::default()
        })
    } else {
        None
    };
    if let Some(f) = dies {
        return Some(Ability::Replacement(ReplacementAbility {
            event: ReplaceEvent::WouldGoToGraveyard(ObjectFilter {
                zone: Some(ZoneName::Battlefield),
                ..f
            }),
            instead: Effect::Exile {
                what: ObjectSet::One(ObjectRef::Triggering),
                face_down: false,
                remember: None,
            },
            condition: None,
        }));
    }
    // "If this card would be put into a graveyard from anywhere, exile it
    // instead" (a replacement that works in every zone, CR 113.6b, 614.1a).
    if l == "if ~ would be put into a graveyard from anywhere, exile it instead" {
        return Some(Ability::Replacement(ReplacementAbility {
            event: ReplaceEvent::WouldGoToGraveyard(this),
            instead: Effect::Exile {
                what: ObjectSet::One(ObjectRef::Triggering),
                face_down: false,
                remember: None,
            },
            condition: None,
        }));
    }
    // "If ~ would be put into a graveyard from anywhere, reveal ~ and
    // shuffle it into its owner's library instead" (Darksteel Colossus;
    // CR 614.1a, 701.24a).
    if l == "if ~ would be put into a graveyard from anywhere, reveal ~ and shuffle it into its owner's library instead"
    {
        return Some(Ability::Replacement(ReplacementAbility {
            event: ReplaceEvent::WouldGoToGraveyard(this),
            instead: crate::ir::shuffle_into_library_instead(),
            condition: None,
        }));
    }
    // "~ can't be blocked by creatures with power 2 or less" (CR 509.1b).
    if let Some(rest) = l.strip_prefix("~ can't be blocked by creatures with power ")
        && let Some(n) = rest
            .strip_suffix(" or less")
            .and_then(|n| n.parse::<i32>().ok())
    {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::Rule(RuleMod::CantBeBlockedByPowerAtMost(n)),
            condition: None,
        }));
    }
    // "~ can't block creatures with power 2 or greater / or less" (CR 509.1b).
    if let Some(rest) = l.strip_prefix("~ can't block creatures with power ") {
        let rule = if let Some(n) = rest.strip_suffix(" or greater") {
            n.parse::<i32>().ok().map(RuleMod::CantBlockPowerAtLeast)
        } else {
            rest.strip_suffix(" or less")
                .and_then(|n| n.parse::<i32>().ok())
                .map(RuleMod::CantBlockPowerAtMost)
        };
        if let Some(rule) = rule {
            return Some(Ability::Static(StaticAbility {
                effect: StaticEffect::Rule(rule),
                condition: None,
            }));
        }
    }
    // "~ can't be blocked by creatures with power 2 or greater" (CR 509.1b).
    if let Some(n) = l
        .strip_prefix("~ can't be blocked by creatures with power ")
        .and_then(|r| r.strip_suffix(" or greater"))
        .and_then(|n| n.parse::<i32>().ok())
    {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::Rule(RuleMod::CantBeBlockedByPowerAtLeast(n)),
            condition: None,
        }));
    }
    // "~ can't be blocked by walls", "… by white creatures", "… by
    // creatures with flying" (CR 509.1b): no blocker matching the filter.
    if let Some(rest) = l.strip_prefix("~ can't be blocked by ")
        && !rest.starts_with("creatures with power ")
        && !rest.starts_with("more than ")
    {
        let mut c = Cur::new(rest);
        if let Some((f, true)) = filter(&mut c)
            && c.done()
            && f.controller == PlayerRel::Any
            && !f.this
        {
            return Some(Ability::Static(StaticAbility {
                effect: StaticEffect::Rule(RuleMod::CantBeBlockedBy(f)),
                condition: None,
            }));
        }
    }
    // "~ can't be blocked except by three or more creatures" (CR 509.1b).
    if let Some(rest) = l.strip_prefix("~ can't be blocked except by ")
        && let Some(n) = rest.strip_suffix(" or more creatures")
        && let Some(n) = Cur::new(n).number().and_then(|n| u32::try_from(n).ok())
        && n >= 2
    {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::Rule(RuleMod::CantBeBlockedExceptByNOrMore(n)),
            condition: None,
        }));
    }
    // "~ can't be blocked except by creatures with flying or reach" (Signal
    // Pest; CR 509.1b).
    if let Some(rest) = l.strip_prefix("~ can't be blocked except by ")
        && !rest.ends_with(" or more creatures")
    {
        let mut c = Cur::new(rest);
        // "creatures with flying or reach": either keyword.
        let mut alt = Cur::new(rest);
        if alt.lit("creatures with ")
            && let Some(a) = keyword(&mut alt)
            && alt.lit(" or ")
            && let Some(b) = keyword(&mut alt)
            && alt.done()
        {
            let f = ObjectFilter {
                types: vec!["creature".into()],
                any_of: [a, b]
                    .into_iter()
                    .map(|k| ObjectFilter {
                        with_keyword: vec![k],
                        ..ObjectFilter::default()
                    })
                    .collect(),
                ..ObjectFilter::default()
            };
            return Some(Ability::Static(StaticAbility {
                effect: StaticEffect::Rule(RuleMod::CantBeBlockedExceptBy(f)),
                condition: None,
            }));
        }
        if let Some((f, true)) = filter(&mut c)
            && c.done()
            && f.controller == PlayerRel::Any
        {
            return Some(Ability::Static(StaticAbility {
                effect: StaticEffect::Rule(RuleMod::CantBeBlockedExceptBy(f)),
                condition: None,
            }));
        }
    }
    if l == "creatures with power less than ~'s power can't block it" {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::Rule(RuleMod::CantBeBlockedByLesserPower),
            condition: None,
        }));
    }
    // "you may cast creature spells from among cards you own exiled with ~
    // by removing three counters from among creatures you control in
    // addition to paying their other costs" (Dawnhand Dissident).
    for (prefix, condition) in [
        ("during your turn, you may cast ", Some(Condition::YourTurn)),
        ("you may cast ", None),
    ] {
        if let Some(rest) = l.strip_prefix(prefix)
            && let Some((what, rest)) =
                rest.split_once(" spells from among cards you own exiled with ~ by ")
            && let Some(cost) = rest.strip_suffix(" in addition to paying their other costs")
            && let Some(cost) = cost.strip_prefix("removing ")
            && let Some(extra) = cost_list(&format!("remove {cost}"))
        {
            let mut c = Cur::new(what);
            let (mut filter, false) = filter(&mut c)? else {
                return None;
            };
            if !c.done() {
                return None;
            }
            filter.remembered = Some("exiled".into());
            return Some(Ability::Static(StaticAbility {
                effect: StaticEffect::Rule(RuleMod::MayCastLinkedExiles { filter, extra }),
                condition,
            }));
        }
    }
    // "mana abilities of ~ cost an additional 1 life to activate" (Thran Portal).
    if let Some(n) = l
        .strip_prefix("mana abilities of ~ cost an additional ")
        .and_then(|r| r.strip_suffix(" life to activate"))
    {
        let mut c = Cur::new(n);
        let n = c.number()?;
        return (c.done() && n > 0).then(|| {
            Ability::Static(StaticAbility {
                effect: StaticEffect::Rule(RuleMod::ManaAbilitiesCostLife(
                    u32::try_from(n).unwrap_or(1),
                )),
                condition: None,
            })
        });
    }
    // "you may cast ~ from your graveyard (or from exile)" (CR 601.3).
    for (text, rule) in [
        (
            "you may cast ~ from your graveyard",
            RuleMod::MayCastFromGraveyard,
        ),
        ("you may cast ~ from exile", RuleMod::MayCastFromExile),
        (
            "you may cast ~ from your graveyard or from exile",
            RuleMod::MayCastFromGraveyardOrExile,
        ),
    ] {
        if l == text {
            return Some(Ability::Static(StaticAbility {
                effect: StaticEffect::Rule(rule),
                condition: None,
            }));
        }
    }
    // "you have hexproof" / "you have shroud" (CR 702.11c, 702.18a).
    for (text, rule) in [
        ("you have hexproof", PlayerRuleKind::Hexproof),
        ("you have shroud", PlayerRuleKind::Shroud),
    ] {
        if l == text {
            return Some(Ability::Static(StaticAbility {
                effect: StaticEffect::PlayerRule {
                    who: PlayerRel::You,
                    rule,
                },
                condition: None,
            }));
        }
    }
    if l == "you may have ~ assign its combat damage as though it weren't blocked" {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::Rule(RuleMod::AssignAsThoughUnblocked),
            condition: None,
        }));
    }
    if l == "~ can't be countered" {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::Rule(crate::ir::RuleMod::CantBeCountered),
            condition: None,
        }));
    }
    let fixed = |effect: StaticEffect| {
        Some(Ability::Static(StaticAbility {
            effect,
            condition: None,
        }))
    };
    let as_enters = |choose: ChoiceSpec, store: &str| {
        Some(Ability::AsEnters {
            choose,
            store: store.into(),
        })
    };
    // "your maximum hand size is reduced by two", "each opponent's maximum
    // hand size is reduced by one" (CR 402.2).
    for (prefix, who) in [
        ("your maximum hand size is ", PlayerRel::You),
        ("each opponent's maximum hand size is ", PlayerRel::Opponent),
    ] {
        if let Some(rest) = l.strip_prefix(prefix) {
            let (sign, rest) = if let Some(r) = rest.strip_prefix("reduced by ") {
                (-1, r)
            } else if let Some(r) = rest.strip_prefix("increased by ") {
                (1, r)
            } else {
                break;
            };
            let mut c = Cur::new(rest);
            if let Some(n) = c.number().and_then(|n| i32::try_from(n).ok())
                && c.done()
            {
                return fixed(StaticEffect::PlayerRule {
                    who,
                    rule: PlayerRuleKind::MaxHandSizeChange(sign * n),
                });
            }
        }
    }
    let l_owned = l.replace("as it enters", "as ~ enters");
    // "as ~ enters, choose a color other than blue" (Thriving lands).
    if let Some(w) = l_owned.strip_prefix("as ~ enters, choose a color other than ")
        && let Some((_, letter)) = COLORS.iter().find(|(word, _)| *word == w)
    {
        return as_enters(ChoiceSpec::ColorOtherThan((*letter).into()), "chosen_color");
    }
    // "creatures can't attack you unless their controller pays {2} for each
    // creature they control that's attacking you" (Propaganda); "… you or
    // planeswalkers you control … for each of those creatures" (CR 508.1h).
    if let Some((group, rest)) = l_owned.split_once(" can't attack you") {
        let (planeswalkers, rest) = match rest.strip_prefix(" or planeswalkers you control") {
            Some(r) => (true, r),
            None => (false, rest),
        };
        let each = if planeswalkers {
            " for each of those creatures"
        } else {
            " for each creature they control that's attacking you"
        };
        if let Some(rest) = rest.strip_prefix(" unless their controller pays {")
            && let Some((n, tail)) = rest.split_once('}')
            && let Ok(generic) = n.parse::<u32>()
            && tail == each
            && let Some(attackers) = plural_group(group)
            && attackers.types == ["creature"]
        {
            return fixed(StaticEffect::Rule(RuleMod::AttackTax {
                generic,
                attackers,
                planeswalkers,
            }));
        }
    }
    match l_owned.as_str() {
        // CR 509.1b: an evasion ability.
        "~ can't be blocked" => return Some(Ability::Keyword(Keyword::CantBeBlocked)),
        // CR 509.1a, 508.1a: blocking and attacking restrictions.
        "~ can't block" => return Some(Ability::Keyword(Keyword::CantBlock)),
        "~ can't attack" => return Some(Ability::Keyword(Keyword::CantAttack)),
        "~ can block only creatures with flying" => {
            return Some(Ability::Keyword(Keyword::CanBlockOnlyFlying));
        }
        // CR 509.1a: a creature that may block more than one attacker.
        "~ can block an additional creature each combat" => {
            return Some(Ability::Keyword(Keyword::CanBlockAdditional));
        }
        "~ can block any number of creatures" => {
            return Some(Ability::Keyword(Keyword::CanBlockAnyNumber));
        }
        "~ attacks each combat if able" => {
            return fixed(StaticEffect::Rule(RuleMod::AttacksEachCombat));
        }
        // CR 509.1c: blocking requirements.
        "~ blocks each combat if able" => {
            return fixed(StaticEffect::Rule(RuleMod::BlocksEachCombat));
        }
        "~ must be blocked if able" => {
            return fixed(StaticEffect::Rule(RuleMod::MustBeBlocked));
        }
        "all creatures able to block ~ do so" => {
            return fixed(StaticEffect::Rule(RuleMod::AllAbleBlockIt));
        }
        // Phantom Centaur (CR 615.1a).
        "if damage would be dealt to ~, prevent that damage. remove a +1/+1 counter from ~"
        | "if damage would be dealt to ~, prevent that damage. remove a +1/+1 counter from ~." => {
            return fixed(StaticEffect::Rule(
                RuleMod::PreventDamageToThisRemovingCounter(CounterKind::PlusOne),
            ));
        }
        // CR 615.1a: prevention shields on the permanent itself.
        "prevent all damage that would be dealt to ~" => {
            return fixed(StaticEffect::Rule(RuleMod::PreventAllDamageToThis));
        }
        "prevent all combat damage that would be dealt to ~" => {
            return fixed(StaticEffect::Rule(RuleMod::PreventAllCombatDamageToThis));
        }
        // An Aura's prevention (Muzzle, Sandskin; CR 615.1a).
        "prevent all damage that would be dealt by enchanted creature" => {
            return fixed(StaticEffect::Rule(RuleMod::PreventDamageAttached {
                to: false,
                by: true,
                combat: false,
            }));
        }
        "prevent all combat damage that would be dealt by enchanted creature" => {
            return fixed(StaticEffect::Rule(RuleMod::PreventDamageAttached {
                to: false,
                by: true,
                combat: true,
            }));
        }
        "prevent all damage that would be dealt to and dealt by enchanted creature" => {
            return fixed(StaticEffect::Rule(RuleMod::PreventDamageAttached {
                to: true,
                by: true,
                combat: false,
            }));
        }
        "prevent all combat damage that would be dealt to and dealt by enchanted creature" => {
            return fixed(StaticEffect::Rule(RuleMod::PreventDamageAttached {
                to: true,
                by: true,
                combat: true,
            }));
        }
        // CR 506.5, 508.1c, 509.1b.
        "~ can't attack alone" => {
            return fixed(StaticEffect::Rule(RuleMod::Alone {
                attack: true,
                block: false,
            }));
        }
        "~ can't block alone" => {
            return fixed(StaticEffect::Rule(RuleMod::Alone {
                attack: false,
                block: true,
            }));
        }
        "~ can't attack or block alone" => {
            return fixed(StaticEffect::Rule(RuleMod::Alone {
                attack: true,
                block: true,
            }));
        }
        "you may look at the top card of your library any time" => {
            return fixed(StaticEffect::Rule(RuleMod::LookAtTop));
        }
        "play with the top card of your library revealed" => {
            return fixed(StaticEffect::Rule(RuleMod::TopRevealed));
        }
        "you may play lands from the top of your library" => {
            return fixed(StaticEffect::Rule(RuleMod::PlayFromTop {
                spells_min_mana_value: None,
                lands_only: true,
                spell_types: Vec::new(),
                no_lands: false,
            }));
        }
        // Future Sight (CR 601.3, 305.1).
        "you may play lands and cast spells from the top of your library" => {
            return fixed(StaticEffect::Rule(RuleMod::PlayFromTop {
                spells_min_mana_value: None,
                lands_only: false,
                spell_types: Vec::new(),
                no_lands: false,
            }));
        }
        // Elven Chorus: creature spells, and no lands (CR 601.3).
        "you may cast creature spells from the top of your library" => {
            return fixed(StaticEffect::Rule(RuleMod::PlayFromTop {
                spells_min_mana_value: None,
                lands_only: false,
                spell_types: vec!["creature".into()],
                no_lands: true,
            }));
        }
        "you may play lands from your graveyard" => {
            return fixed(StaticEffect::PlayerRule {
                who: PlayerRel::You,
                rule: PlayerRuleKind::PlayLandsFromGraveyard,
            });
        }
        // Ali from Cairo (CR 614.1a).
        "damage that would reduce your life total to less than 1 reduces it to 1 instead" => {
            return fixed(StaticEffect::PlayerRule {
                who: PlayerRel::You,
                rule: PlayerRuleKind::DamageCantReduceBelowOne,
            });
        }
        "you have no maximum hand size" => {
            return fixed(StaticEffect::PlayerRule {
                who: PlayerRel::You,
                rule: PlayerRuleKind::NoMaximumHandSize,
            });
        }
        // CR 402.2.
        "players have no maximum hand size" => {
            return fixed(StaticEffect::PlayerRule {
                who: PlayerRel::Any,
                rule: PlayerRuleKind::NoMaximumHandSize,
            });
        }
        // CR 119.7. Sulfuric Vortex's "gains no life instead" is a
        // replacement, read the same way: no gain (life exchanges aside).
        "players can't gain life"
        | "if a player would gain life, that player gains no life instead" => {
            return fixed(StaticEffect::PlayerRule {
                who: PlayerRel::Any,
                rule: PlayerRuleKind::CantGainLife,
            });
        }
        "your opponents can't gain life" => {
            return fixed(StaticEffect::PlayerRule {
                who: PlayerRel::Opponent,
                rule: PlayerRuleKind::CantGainLife,
            });
        }
        // CR 601.3b: casting as though it had flash.
        "you may cast spells as though they had flash" => {
            return fixed(StaticEffect::PlayerRule {
                who: PlayerRel::You,
                rule: PlayerRuleKind::CastAsThoughFlash,
            });
        }
        "you may cast sorcery spells as though they had flash" => {
            return fixed(StaticEffect::PlayerRule {
                who: PlayerRel::You,
                rule: PlayerRuleKind::CastSorceriesAsThoughFlash,
            });
        }
        "you may cast noncreature spells as though they had flash" => {
            return fixed(StaticEffect::PlayerRule {
                who: PlayerRel::You,
                rule: PlayerRuleKind::CastNoncreatureAsThoughFlash,
            });
        }
        "each opponent can't cast noncreature spells with mana value greater than the number of lands that player controls" =>
        {
            return fixed(StaticEffect::Rule(
                RuleMod::OpponentsNoncreatureManaValueAtMostLands,
            ));
        }
        "you may play an additional land on each of your turns" => {
            return fixed(StaticEffect::PlayerRule {
                who: PlayerRel::You,
                rule: PlayerRuleKind::AdditionalLands(1),
            });
        }
        "you may play two additional lands on each of your turns" => {
            return fixed(StaticEffect::PlayerRule {
                who: PlayerRel::You,
                rule: PlayerRuleKind::AdditionalLands(2),
            });
        }
        "for each {b} in a cost, you may pay 2 life rather than pay that mana" => {
            return fixed(StaticEffect::PlayerRule {
                who: PlayerRel::You,
                rule: PlayerRuleKind::BlackManaAsTwoLife,
            });
        }
        "each player can't cast more than one spell each turn" => {
            return fixed(StaticEffect::Rule(RuleMod::OneSpellEachTurn));
        }
        "each player can't draw more than one card each turn" => {
            return fixed(StaticEffect::Rule(RuleMod::OneDrawEachTurn));
        }
        "each opponent can't draw more than one card each turn" => {
            return fixed(StaticEffect::Rule(RuleMod::OpponentsOneDrawEachTurn));
        }
        "each player can't cast more than one noncreature spell each turn" => {
            return fixed(StaticEffect::Rule(RuleMod::OneNoncreatureSpellEachTurn));
        }
        "if a land is tapped for two or more mana, it produces {c} instead of any other type and amount" =>
        {
            return fixed(StaticEffect::Rule(
                RuleMod::LandsTappedForTwoMakeOneColorless,
            ));
        }
        "each spell a player casts costs {1} more to cast for each other spell that player has cast this turn" =>
        {
            return fixed(StaticEffect::Rule(RuleMod::CostMorePerOtherSpellThisTurn));
        }
        "spells you cast from exile have convoke" => {
            return fixed(StaticEffect::Rule(RuleMod::SpellsCastFromExileHaveConvoke));
        }
        "noncreature spells you cast from exile have convoke" => {
            return fixed(StaticEffect::Rule(
                RuleMod::NoncreatureSpellsCastFromExileHaveConvoke,
            ));
        }
        "permanent cards in graveyards can't enter the battlefield" => {
            return fixed(StaticEffect::Rule(RuleMod::GraveyardPermanentsCantEnter));
        }
        "players can't cast noncreature spells from graveyards or exile" => {
            return fixed(StaticEffect::Rule(
                RuleMod::NoNoncreatureFromGraveyardOrExile,
            ));
        }
        "you control enchanted creature"
        | "you control enchanted permanent"
        | "you control enchanted land"
        | "you control enchanted artifact"
        | "you control enchanted artifact creature" => {
            return fixed(StaticEffect::Rule(RuleMod::ControlEnchanted));
        }
        // CR 614.12: choices made as the permanent enters.
        "as ~ enters, choose a creature type" => {
            return as_enters(ChoiceSpec::CreatureType, "chosen_type");
        }
        "as ~ enters, choose a color" => return as_enters(ChoiceSpec::Color, "chosen_color"),
        // Multiversal Passage, Thran Portal (CR 205.3i).
        "as ~ enters, choose a basic land type" => {
            return as_enters(ChoiceSpec::BasicLandType, "chosen_land_type");
        }
        // "this land is the chosen type" sets its land type (CR 305.7).
        "~ is the chosen type" => {
            return fixed(StaticEffect::LandType {
                affected: ObjectFilter {
                    this: true,
                    ..ObjectFilter::default()
                },
                land_type: "chosen".into(),
                replace: true,
            });
        }
        "as ~ enters, choose an opponent" => {
            return as_enters(ChoiceSpec::Opponent, "chosen_opponent");
        }
        "as ~ enters, choose a card name" => return as_enters(ChoiceSpec::CardName, "chosen_name"),
        "as ~ enters, choose a nonland card name" => {
            return as_enters(ChoiceSpec::NonlandCardName, "chosen_name");
        }
        // Any number: 0 to 1,000 covers every mana value a spell can have
        // in practice (Sanctum Prelate; CR 107.1, 202.3).
        "as ~ enters, choose a number" => {
            return as_enters(ChoiceSpec::Number { min: 0, max: 1000 }, "chosen_number");
        }
        // "noncreature spells with mana value equal to the chosen number
        // can't be cast" (Sanctum Prelate; CR 101.2, 601.2e).
        "noncreature spells with mana value equal to the chosen number can't be cast" => {
            return fixed(StaticEffect::CantCast {
                who: PlayerRel::Any,
                spells: ObjectFilter {
                    not_types: vec!["creature".into()],
                    mana_value_chosen: Some("chosen_number".into()),
                    ..ObjectFilter::default()
                },
            });
        }
        _ => {}
    }
    // "during your turn, ~ has first strike", "~ has first strike during
    // your turn" (a conditional static, CR 604.1).
    for prefix in ["during your turn, ", "as long as it's your turn, "] {
        if let Some(rest) = l.strip_prefix(prefix)
            && let Some(Ability::Static(mut s)) = static_line(rest)
            && s.condition.is_none()
        {
            s.condition = Some(Condition::YourTurn);
            return Some(Ability::Static(s));
        }
    }
    if let Some(rest) = l.strip_suffix(" during your turn")
        && rest.starts_with("~ ")
        && let Some(Ability::Static(mut s)) = static_line(rest)
        && s.condition.is_none()
    {
        s.condition = Some(Condition::YourTurn);
        return Some(Ability::Static(s));
    }
    // "~ gets +1/+1 as long as you control three or more artifacts", "~ has
    // first strike as long as it's attacking" (CR 604.1).
    for (suffix, kind) in [
        (" as long as it's attacking", 0),
        (" as long as you control ", 1),
        (" as long as it has ", 2),
        (" as long as it's untapped", 3),
    ] {
        if let Some(pos) = l.find(suffix) {
            let (head, tail) = (&l[..pos], &l[pos + suffix.len()..]);
            let condition = if kind == 0 || kind == 3 {
                if !tail.is_empty() {
                    continue;
                }
                if kind == 0 {
                    Condition::ThisAttacking
                } else {
                    // "~ has hexproof as long as it's untapped" (Paradise Druid).
                    Condition::Not(Box::new(Condition::ThisTapped))
                }
            } else if kind == 2 {
                // "~ has trample as long as it has ten or more +1/+1 counters
                // on it" (CR 604.1).
                let mut c = Cur::new(tail);
                // "… as long as it has a +1/+1 counter on it" (Thunderblust).
                let n = if c.lit("a ") || c.lit("an ") {
                    1
                } else {
                    let n = c.number()?;
                    if !c.lit(" or more ") {
                        return None;
                    }
                    n
                };
                let counter = counter_kind(&mut c)?;
                let noun = if n == 1 && !tail.contains(" or more ") {
                    " counter on it"
                } else {
                    " counters on it"
                };
                if !c.lit(noun) || !c.done() {
                    return None;
                }
                Condition::AtLeast(
                    Quantity::Expr(QuantityExpr::CountersOn {
                        what: ObjectRef::This,
                        counter,
                    }),
                    Quantity::Fixed(n),
                )
            } else if let Some(rest) = tail.strip_prefix("no ") {
                // "~ gets +2/+1 as long as you control no untapped lands"
                // (Spur Grappler; CR 604.1).
                let mut c = Cur::new(rest);
                let (mut f, true) = filter(&mut c)? else {
                    return None;
                };
                if !c.done() || f.controller != PlayerRel::Any {
                    return None;
                }
                f.controller = PlayerRel::You;
                Condition::Not(Box::new(Condition::AtLeast(
                    Quantity::Expr(QuantityExpr::Count(f)),
                    Quantity::Fixed(1),
                )))
            } else {
                let mut c = Cur::new(tail);
                // "as long as you control a Swamp / another Human" (CR 604.1).
                let single = if c.lit("another ") {
                    Some(true)
                } else if c.lit("a ") || c.lit("an ") {
                    Some(false)
                } else {
                    None
                };
                let n = match single {
                    Some(_) => 1,
                    None => {
                        let n = c.number()?;
                        if !c.lit(" or more ") {
                            return None;
                        }
                        n
                    }
                };
                let (mut f, plural) = filter(&mut c)?;
                if plural == single.is_some() || !c.done() || f.controller != PlayerRel::Any {
                    return None;
                }
                f.other |= single == Some(true);
                f.controller = PlayerRel::You;
                Condition::AtLeast(Quantity::Expr(QuantityExpr::Count(f)), Quantity::Fixed(n))
            };
            if let Some(Ability::Static(mut s)) = static_line(head)
                && s.condition.is_none()
            {
                s.condition = Some(condition);
                return Some(Ability::Static(s));
            }
            return None;
        }
    }
    // "~ has flying as long as it's your turn": any condition (CR 604.1);
    // "it" opening the condition is ~.
    if let Some((head, tail)) = l.split_once(" as long as ")
        && head.starts_with("~ ")
        && !tail.contains(", ")
        && !tail.starts_with("there are ")
        && (!tail.starts_with("you have ")
            || tail == "you have the city's blessing"
            || tail == "you have no cards in hand")
    {
        let tail = match tail.strip_prefix("it ") {
            Some(t) => format!("~ {t}"),
            None => tail.to_owned(),
        };
        if let Some(condition) = activation_condition(&tail)
            && let Some(Ability::Static(mut s)) = static_line(head)
            && s.condition.is_none()
        {
            s.condition = Some(condition);
            return Some(Ability::Static(s));
        }
    }
    // "~'s power is equal to the number of basic land types among lands
    // you control" (domain; CR 207.2c, 604.3).
    if l == "~'s power is equal to the number of basic land types among lands you control" {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::SetBasePt {
                affected: ObjectFilter {
                    this: true,
                    ..ObjectFilter::default()
                },
                power: crate::ir::BasePt::Domain,
                toughness: crate::ir::BasePt::Printed,
            },
            condition: None,
        }));
    }
    // "~'s power is equal to the number of creatures you control" (CR 604.3).
    if let Some(rest) = l.strip_prefix("~'s power is equal to the number of ") {
        // "… instant and sorcery cards in your graveyard" (Haughty Djinn).
        let f = if let Some(head) = rest.strip_suffix(" cards in your graveyard") {
            let head = head.replace(" and ", " or ");
            let mut p = Cur::new(&head);
            let (mut f, false) = filter(&mut p)? else {
                return None;
            };
            if !p.done() || f.zone.is_some() || f.controller != PlayerRel::Any {
                return None;
            }
            f.zone = Some(ZoneName::Graveyard);
            f.owner = PlayerRel::You;
            f
        } else {
            let mut c = Cur::new(rest);
            let (f, true) = filter(&mut c)? else {
                return None;
            };
            if !c.done() {
                return None;
            }
            f
        };
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::SetBasePt {
                affected: ObjectFilter {
                    this: true,
                    ..ObjectFilter::default()
                },
                power: crate::ir::BasePt::Count(f),
                toughness: crate::ir::BasePt::Printed,
            },
            condition: None,
        }));
    }
    // "~'s power and toughness are each equal to the number of cards exiled
    // with it" (Unlicensed Hearse; CR 604.3, 607.2a).
    if l == "~'s power and toughness are each equal to the number of cards exiled with it" {
        return fixed(StaticEffect::SetBasePt {
            affected: this.clone(),
            power: crate::ir::BasePt::CountLinked("exiled".into()),
            toughness: crate::ir::BasePt::CountLinked("exiled".into()),
        });
    }
    // "~'s power and toughness are each equal to the total power of the
    // exiled cards used to craft it" (CR 702.167c).
    if l == "~'s power and toughness are each equal to the total power of the exiled cards used to craft it"
    {
        return fixed(StaticEffect::SetBasePt {
            affected: this.clone(),
            power: crate::ir::BasePt::TotalPowerOfLinked("crafted".into()),
            toughness: crate::ir::BasePt::TotalPowerOfLinked("crafted".into()),
        });
    }
    // "~ has flying as long as an exiled card used to craft it has flying.
    // the same is true for first strike, …, and vigilance" (CR 702.167c).
    if let Some(rest) = l.strip_prefix("~ has ")
        && let Some((first, tail)) =
            rest.split_once(" as long as an exiled card used to craft it has ")
        && let Some(list) = tail
            .strip_prefix(first)
            .and_then(|t| t.strip_prefix(". the same is true for "))
    {
        let mut keywords = vec![first.to_owned()];
        for k in list.split(", ") {
            keywords.push(k.strip_prefix("and ").unwrap_or(k).to_owned());
        }
        if keywords.iter().all(|k| {
            [
                "flying",
                "first strike",
                "double strike",
                "deathtouch",
                "haste",
                "hexproof",
                "indestructible",
                "lifelink",
                "menace",
                "protection",
                "reach",
                "trample",
                "vigilance",
            ]
            .contains(&k.as_str())
        }) {
            return fixed(StaticEffect::KeywordsFromLinked {
                affected: this.clone(),
                name: "crafted".into(),
                keywords,
            });
        }
    }
    // Serra Avatar (CR 604.3).
    if l == "~'s power and toughness are each equal to your life total" {
        return fixed(StaticEffect::SetBasePt {
            affected: this,
            power: crate::ir::BasePt::YourLife,
            toughness: crate::ir::BasePt::YourLife,
        });
    }
    // Death's Shadow (CR 613.4c, 107.1b).
    if l == "~ gets -x/-x, where x is your life total" {
        return fixed(StaticEffect::PumpPer {
            affected: this,
            per: ObjectFilter::default(),
            power_only: false,
            colors: false,
            domain: false,
            life: true,
            each: Some([-1, -1]),
        });
    }
    // "~'s power and toughness are each equal to the number of lands you
    // control" (CR 604.3).
    if let Some(rest) = l.strip_prefix("~'s power and toughness are each equal to the number of ") {
        // Domain (Territorial Allosaurus-like; CR 207.2c, 604.3).
        if rest == "basic land types among lands you control" {
            return fixed(StaticEffect::SetBasePt {
                affected: this,
                power: crate::ir::BasePt::Domain,
                toughness: crate::ir::BasePt::Domain,
            });
        }
        // "… cards in your hand" (Psychosis Crawler, CR 604.3).
        let zone = match rest {
            "cards in your hand" => Some(ZoneName::Hand),
            "cards in your graveyard" => Some(ZoneName::Graveyard),
            _ => None,
        };
        if let Some(z) = zone {
            return fixed(StaticEffect::SetBasePt {
                affected: this,
                power: crate::ir::BasePt::CardsInYour(z),
                toughness: crate::ir::BasePt::CardsInYour(z),
            });
        }
        // "… creature cards in your graveyard" (Revenant) or "in all
        // graveyards" (Mortivore; CR 604.3).
        let yard = rest
            .strip_suffix(" cards in your graveyard")
            .map(|h| (h, PlayerRel::You))
            .or_else(|| {
                rest.strip_suffix(" cards in all graveyards")
                    .map(|h| (h, PlayerRel::Any))
            });
        if let Some((head, owner)) = yard {
            let mut p = Cur::new(head);
            if let Some((mut f, false)) = filter(&mut p)
                && p.done()
                && f.zone.is_none()
                && f.controller == PlayerRel::Any
            {
                f.zone = Some(ZoneName::Graveyard);
                f.owner = owner;
                return fixed(StaticEffect::SetBasePt {
                    affected: this,
                    power: crate::ir::BasePt::Count(f.clone()),
                    toughness: crate::ir::BasePt::Count(f),
                });
            }
        }
        let mut c = Cur::new(rest);
        let (f, true) = filter(&mut c)? else {
            return None;
        };
        if !c.done() {
            return None;
        }
        return fixed(StaticEffect::SetBasePt {
            affected: this,
            power: crate::ir::BasePt::Count(f.clone()),
            toughness: crate::ir::BasePt::Count(f),
        });
    }
    if let Some(a) = as_long_as(l) {
        return Some(a);
    }
    // Threshold: "as long as there are seven or more cards in your graveyard,
    // ~ gets +1/+1" (prefix) or "… ~ gets +1/+1 as long as …" (suffix, kept
    // as a one-element `All` so it renders in its own order).
    let graveyard_at_least = |n: i64| {
        Condition::AtLeast(
            Quantity::Expr(QuantityExpr::Count(ObjectFilter {
                zone: Some(ZoneName::Graveyard),
                owner: PlayerRel::You,
                ..ObjectFilter::default()
            })),
            Quantity::Fixed(n),
        )
    };
    if let Some(rest) = l.strip_prefix("as long as there are ") {
        let mut c = Cur::new(rest);
        let n = c.number()?;
        if c.lit(" or more cards in your graveyard, ")
            && let Some(Ability::Static(mut s)) = static_line(c.s)
            && s.condition.is_none()
        {
            s.condition = Some(graveyard_at_least(n));
            return Some(Ability::Static(s));
        }
        return None;
    }
    if let Some(pos) = l.find(" as long as there are ") {
        let mut c = Cur::new(&l[pos + " as long as there are ".len()..]);
        let n = c.number()?;
        // "three or more land cards in your graveyard".
        let mut probe = c;
        if probe.lit(" or more ")
            && let Some((mut f, true)) = filter(&mut probe)
            && !f.types.is_empty()
            && probe.lit(" in your graveyard")
            && probe.done()
            && let Some(Ability::Static(mut s)) = static_line(&l[..pos])
            && s.condition.is_none()
        {
            f.zone = Some(ZoneName::Graveyard);
            f.owner = PlayerRel::You;
            s.condition = Some(Condition::All(vec![Condition::AtLeast(
                Quantity::Expr(QuantityExpr::Count(f)),
                Quantity::Fixed(n),
            )]));
            return Some(Ability::Static(s));
        }
        if c.lit(" or more cards in your graveyard")
            && c.done()
            && let Some(Ability::Static(mut s)) = static_line(&l[..pos])
            && s.condition.is_none()
        {
            s.condition = Some(Condition::All(vec![graveyard_at_least(n)]));
            return Some(Ability::Static(s));
        }
        // Delirium: "~ gets +1/+1 as long as there are four or more card
        // types among cards in your graveyard" (CR 207.2c).
        if c.lit(" or more card types among cards in your graveyard")
            && c.done()
            && let Some(Ability::Static(mut s)) = static_line(&l[..pos])
            && s.condition.is_none()
        {
            s.condition = Some(Condition::All(vec![delirium(n)]));
            return Some(Ability::Static(s));
        }
        return None;
    }
    // "as long as you have 30 or more life, ~ gets +5/+5" (CR 604.1).
    if let Some(rest) = l.strip_prefix("as long as you have ") {
        let mut c = Cur::new(rest);
        let n = c.number()?;
        if c.lit(" or more life, ")
            && let Some(Ability::Static(mut s)) = static_line(c.s)
            && s.condition.is_none()
        {
            s.condition = Some(Condition::AtLeast(
                Quantity::Expr(QuantityExpr::LifeOf(PlayerRef::You)),
                Quantity::Fixed(n),
            ));
            return Some(Ability::Static(s));
        }
        return None;
    }
    // "If ~ would enter, sacrifice two untapped lands instead. If you do, put
    // ~ onto the battlefield. If you don't, put it into its owner's
    // graveyard" (Scorched Ruins, Lotus Vale; CR 614.1c, 614.12): the
    // sacrifice isn't optional, so it enters if and only if you can.
    if let Some(rest) = l.strip_prefix("if ~ would enter, sacrifice ")
        && let Some(what) = rest.strip_suffix(
            " instead. if you do, put ~ onto the battlefield. if you don't, put it into its owner's graveyard",
        )
    {
        let mut c = Cur::new(what);
        let n = c.number()?;
        c.lit(" ");
        let (mut f, plural) = filter(&mut c)?;
        if plural != (n != 1) || !c.done() || f.zone.is_some() || f.controller != PlayerRel::Any {
            return None;
        }
        f.controller = PlayerRel::You;
        let into = |to| Effect::Move {
            what: ObjectSet::One(ObjectRef::This),
            to,
            under_owners: false,
        };
        return Some(Ability::Replacement(ReplacementAbility {
            event: ReplaceEvent::WouldEnter(this),
            instead: Effect::If {
                condition: Condition::AtLeast(
                    Quantity::Expr(QuantityExpr::Count(f.clone())),
                    Quantity::Fixed(n),
                ),
                then: Box::new(Effect::Seq(vec![
                    Effect::Sacrifice {
                        who: PlayerRef::You,
                        what: ObjectSet::ChosenFrom {
                            who: PlayerRef::You,
                            zone: ZoneName::Battlefield,
                            filter: f,
                            count: Quantity::Fixed(n),
                        },
                    },
                    into(Destination::Battlefield),
                ])),
                otherwise: Some(Box::new(into(Destination::Graveyard))),
            },
            condition: None,
        }));
    }
    // "As this land enters, you may pay 2 life. If you don't, it enters
    // tapped" (CR 614.12).
    // "As this land enters, you may reveal a Mountain or Forest card from
    // your hand. If you don't, this land enters tapped" (CR 614.12, 701.20a).
    if let Some(rest) = l.strip_prefix("as ~ enters, you may reveal ")
        && let Some(card) = rest
            .strip_suffix(" from your hand. if you don't, ~ enters tapped")
            .or_else(|| rest.strip_suffix(" from your hand. if you don't, it enters tapped"))
    {
        let mut c = Cur::new(card);
        c.number()?;
        c.lit(" ");
        // "Plains" reads the same singular and plural.
        let (f, plural) = filter(&mut c)?;
        if (plural && !card.contains("plains")) || !c.done() || f.zone.is_some() {
            return None;
        }
        let into = |to| Effect::Move {
            what: ObjectSet::One(ObjectRef::This),
            to,
            under_owners: false,
        };
        return Some(Ability::Replacement(ReplacementAbility {
            event: ReplaceEvent::WouldEnter(this),
            instead: Effect::IfDoes {
                who: PlayerRef::You,
                action: Box::new(Effect::Reveal(ObjectSet::ChosenFrom {
                    who: PlayerRef::You,
                    zone: ZoneName::Hand,
                    filter: f,
                    count: Quantity::Fixed(1),
                })),
                then: Box::new(into(Destination::Battlefield)),
                otherwise: Some(Box::new(into(Destination::BattlefieldTapped))),
            },
            condition: None,
        }));
    }
    for prefix in ["as ~ enters, you may pay ", "as it enters, you may pay "] {
        if let Some(rest) = l.strip_prefix(prefix) {
            let mut c = Cur::new(rest);
            let n = c.number()?;
            if !c.lit(" life. if you don't, it enters tapped") || !c.done() {
                return None;
            }
            let into = |to| Effect::Move {
                what: ObjectSet::One(ObjectRef::This),
                to,
                under_owners: false,
            };
            return Some(Ability::Replacement(ReplacementAbility {
                event: ReplaceEvent::WouldEnter(this),
                instead: Effect::IfDoes {
                    who: PlayerRef::You,
                    action: Box::new(Effect::Pay {
                        who: PlayerRef::You,
                        cost: vec![CostPart::PayLife(Quantity::Fixed(n))],
                    }),
                    then: Box::new(into(Destination::Battlefield)),
                    otherwise: Some(Box::new(into(Destination::BattlefieldTapped))),
                },
                condition: None,
            }));
        }
    }
    // "nonbasic lands are Mountains" (Blood Moon; layer 4, CR 305.7).
    for (word, land) in [
        ("plains", "Plains"),
        ("islands", "Island"),
        ("swamps", "Swamp"),
        ("mountains", "Mountain"),
        ("forests", "Forest"),
    ] {
        if l == format!("nonbasic lands are {word}") {
            return fixed(StaticEffect::LandType {
                affected: ObjectFilter {
                    types: vec!["land".into()],
                    not_supertypes: vec!["basic".into()],
                    ..ObjectFilter::default()
                },
                land_type: land.into(),
                replace: true,
            });
        }
        let one = land.to_lowercase();
        let article = if one == "island" { "an" } else { "a" };
        // "Enchanted land is a Swamp" (Evil Presence; layer 4, CR 305.7):
        // it loses its other land types and the abilities they gave.
        if l == format!("enchanted land is {article} {one}") {
            return fixed(StaticEffect::LandType {
                affected: ObjectFilter {
                    attached: true,
                    types: vec!["land".into()],
                    ..ObjectFilter::default()
                },
                land_type: land.into(),
                replace: true,
            });
        }
        // "Each land is a Swamp in addition to its other land types" (Urborg,
        // Tomb of Yawgmoth; CR 305.7).
        if l == format!("each land is {article} {one} in addition to its other land types") {
            return fixed(StaticEffect::LandType {
                affected: ObjectFilter {
                    types: vec!["land".into()],
                    ..ObjectFilter::default()
                },
                land_type: land.into(),
                replace: false,
            });
        }
    }
    // "artifacts and lands enter tapped", "creatures your opponents control
    // enter tapped" (CR 614.1c).
    if let Some(group) = l.strip_suffix(" enter tapped")
        && let Some(f) = plural_group(group)
    {
        return Some(Ability::Replacement(ReplacementAbility {
            event: ReplaceEvent::WouldEnter(f),
            instead: Effect::EntersTapped,
            condition: None,
        }));
    }
    // "If this creature was kicked, it enters with two +1/+1 counters on it"
    // (CR 702.33d, 614.1c).
    if let Some(rest) = l.strip_prefix("if ~ was kicked, it enters with ")
        && let Some(Ability::Replacement(mut r)) = static_line(&format!("~ enters with {rest}"))
        && r.condition.is_none()
    {
        r.condition = Some(Condition::Kicked);
        return Some(Ability::Replacement(r));
    }
    // "~ escapes with a +1/+1 counter on it" (CR 702.138c, 614.1c).
    if let Some(rest) = l.strip_prefix("~ escapes with ")
        && let Some(Ability::Replacement(mut r)) = static_line(&format!("~ enters with {rest}"))
        && r.condition.is_none()
    {
        r.condition = Some(Condition::Escaped);
        return Some(Ability::Replacement(r));
    }
    // "each other creature you control of the chosen type enters with an
    // additional +1/+1 counter on it" (Metallic Mimic; CR 614.1c, 614.12).
    if let Some((group, rest)) = l
        .split_once(" enters with an additional ")
        .or_else(|| l.split_once(" enter with an additional "))
        && let Some(counter_text) = rest
            .strip_suffix(" counter on it")
            .or_else(|| rest.strip_suffix(" counter on each of them"))
    {
        let mut g = Cur::new(group.strip_prefix("each ").unwrap_or(group));
        let mut k = Cur::new(counter_text);
        if let Some((f, _)) = filter(&mut g)
            && g.done()
            && !f.this
            && f.zone.is_none()
            && let Some(counter) = counter_kind(&mut k)
            && k.done()
        {
            return Some(Ability::Replacement(ReplacementAbility {
                event: ReplaceEvent::WouldEnter(f),
                instead: Effect::EntersWithCounters {
                    counter,
                    amount: Quantity::Fixed(1),
                },
                condition: None,
            }));
        }
        return None;
    }
    // "~ enters with N +1/+1 counters on it" (CR 614.1c, 122.6); raid's
    // "… if you attacked this turn" (War-Name Aspirant).
    if let Some(rest) = l.strip_prefix("~ enters with ") {
        // "… if a creature died this turn" (Gravetiller Wurm): any
        // condition, checked as it would enter (CR 614.1c).
        let (rest, cond) = match rest.rsplit_once(" if ") {
            Some((r, c)) if r.ends_with(" on it") => (r, Some(activation_condition(c)?)),
            _ => (rest, None),
        };
        let raid = cond.is_some();
        let mut c = Cur::new(rest);
        let amount = if c.word("x") {
            Quantity::Expr(QuantityExpr::X)
        } else {
            Quantity::Fixed(c.number()?)
        };
        c.lit(" ");
        let counter = counter_kind(&mut c)?;
        // "~ enters with a +1/+1 counter on it for each color of mana spent
        // to cast it" (converge, Crystalline Crawler; CR 601.2h).
        if amount == Quantity::Fixed(1)
            && c.lit(" counter on it for each color of mana spent to cast it")
            && c.done()
        {
            return Some(Ability::Replacement(ReplacementAbility {
                event: ReplaceEvent::WouldEnter(this),
                instead: Effect::EntersWithCounters {
                    counter,
                    amount: Quantity::Expr(QuantityExpr::ColorsSpentToCast(ObjectRef::This)),
                },
                condition: None,
            }));
        }
        // "~ enters with a +1/+1 counter on it for each creature card in
        // your graveyard" (Golgari Grave-Troll; CR 614.1c).
        if amount == Quantity::Fixed(1)
            && c.lit(" counter on it for each ")
            && let Some(q) = for_each_qty(&mut c)
            && c.done()
        {
            return Some(Ability::Replacement(ReplacementAbility {
                event: ReplaceEvent::WouldEnter(this),
                instead: Effect::EntersWithCounters {
                    counter,
                    amount: Quantity::Expr(q),
                },
                condition: None,
            }));
        }
        if (c.lit(" counters on it") || c.lit(" counter on it")) && c.done() {
            return Some(Ability::Replacement(ReplacementAbility {
                event: ReplaceEvent::WouldEnter(this),
                instead: Effect::EntersWithCounters { counter, amount },
                condition: cond,
            }));
        }
        if raid {
            return None;
        }
        return None;
    }
    // "prevent all damage that would be dealt to creatures you control",
    // "prevent all noncombat damage that would be dealt to other creatures
    // you control" (Inner Sanctum, Crystal Barricade; CR 615.1a).
    for (head, combat, noncombat) in [
        ("prevent all damage that would be dealt to ", false, false),
        (
            "prevent all combat damage that would be dealt to ",
            true,
            false,
        ),
        (
            "prevent all noncombat damage that would be dealt to ",
            false,
            true,
        ),
    ] {
        if let Some(rest) = l.strip_prefix(head)
            && !rest.starts_with('~')
            && !rest.starts_with("enchanted ")
        {
            let mut c = Cur::new(rest);
            if let Some((what, true)) = filter(&mut c)
                && c.done()
                && what.zone.is_none()
            {
                return fixed(StaticEffect::Rule(RuleMod::PreventDamageTo {
                    what,
                    combat,
                    noncombat,
                }));
            }
        }
    }
    // "spells your opponents cast cost {2} more to cast", "noncreature
    // spells cost {1} more to cast" (CR 601.2f).
    for (mid, rel, gy_exile) in [
        (
            " spells your opponents cast cost {",
            PlayerRel::Opponent,
            false,
        ),
        (
            " spells your opponents cast from graveyards or from exile cost {",
            PlayerRel::Opponent,
            true,
        ),
        (" spells cost {", PlayerRel::Any, false),
        (" spells you cast cost {", PlayerRel::You, false),
    ] {
        let text = format!(" {l}");
        if let Some((spells, rest)) = text.split_once(mid)
            && let Some(n) = rest.strip_suffix("} more to cast")
            && let Ok(amount) = n.parse::<u32>()
        {
            let spells = spells.trim();
            let mut f = if spells.is_empty() {
                ObjectFilter::default()
            } else {
                let probe_text = format!("{spells} spell");
                let mut c = Cur::new(&probe_text);
                let (f, false) = filter(&mut c)? else {
                    return None;
                };
                if c.s != " spell" || f.controller != PlayerRel::Any {
                    return None;
                }
                f
            };
            f.controller = rel;
            return fixed(StaticEffect::CostIncrease {
                spells: f,
                amount,
                from_graveyard_or_exile: gy_exile,
            });
        }
    }
    // "Spells you control can't be countered" (Chimil, the Inner Sun).
    if l == "spells you control can't be countered" {
        return fixed(StaticEffect::SpellsCantBeCountered {
            spells: ObjectFilter {
                controller: PlayerRel::You,
                ..ObjectFilter::default()
            },
        });
    }
    // "Creature spells you control can't be countered" (Rhythm of the Wild;
    // CR 101.2).
    if let Some(spells) = l.strip_suffix(" spells you control can't be countered") {
        let text = format!("{spells} spell");
        let mut c = Cur::new(&text);
        if let Some((mut f, false)) = filter(&mut c)
            && c.s == " spell"
            && f.controller == PlayerRel::Any
        {
            f.controller = PlayerRel::You;
            return fixed(StaticEffect::SpellsCantBeCountered { spells: f });
        }
    }
    // "Creature spells [you cast] of the chosen type cost {2} less to cast"
    // (Urza's Incubator, Herald's Horn; CR 601.2f).
    for (mid, yours) in [
        (" spells you cast of the chosen type cost {", true),
        (" spells of the chosen type cost {", false),
    ] {
        if let Some((spells, rest)) = l.split_once(mid)
            && let Some(n) = rest.strip_suffix("} less to cast")
            && let Ok(amount) = n.parse::<u32>()
        {
            let text = format!("{spells} spell");
            let mut c = Cur::new(&text);
            let (mut f, false) = filter(&mut c)? else {
                return None;
            };
            if c.s != " spell" || f.controller != PlayerRel::Any {
                return None;
            }
            f.chosen_subtype = Some("chosen_type".into());
            if yours {
                f.controller = PlayerRel::You;
            }
            return fixed(StaticEffect::CostReduction { spells: f, amount });
        }
    }
    // "spells cost {1} less to cast" (Helm of Awakening; everyone's).
    if let Some(n) = l
        .strip_prefix("spells cost {")
        .and_then(|r| r.strip_suffix("} less to cast"))
        && let Ok(amount) = n.parse::<u32>()
    {
        return fixed(StaticEffect::CostReduction {
            spells: ObjectFilter::default(),
            amount,
        });
    }
    // "spells you cast cost {1} less to cast" (The Immortal Sun; CR 601.2f).
    if let Some(n) = l
        .strip_prefix("spells you cast cost {")
        .and_then(|r| r.strip_suffix("} less to cast"))
        && let Ok(amount) = n.parse::<u32>()
    {
        return fixed(StaticEffect::CostReduction {
            spells: ObjectFilter {
                controller: PlayerRel::You,
                ..ObjectFilter::default()
            },
            amount,
        });
    }
    // "players can't activate planeswalkers' loyalty abilities" (CR 606.3).
    if l == "players can't activate planeswalkers' loyalty abilities" {
        return fixed(StaticEffect::PlayerRule {
            who: PlayerRel::Any,
            rule: PlayerRuleKind::CantActivateLoyalty,
        });
    }
    // "[instant and sorcery] spells you cast [with power 4 or greater] cost
    // {N} less to cast" (Goreclaw, Danitha Capashen; CR 601.2f).
    if let Some((spells, rest)) = l.split_once(" spells you cast ")
        && let Some((qualifier, n)) = rest
            .strip_prefix("cost {")
            .map(|n| ("", n))
            .or_else(|| rest.split_once(" cost {"))
        && let Some(n) = n.strip_suffix("} less to cast")
        && let Ok(amount) = n.parse::<u32>()
    {
        let mut f = spell_kind_filter(spells, qualifier)?;
        f.controller = PlayerRel::You;
        return fixed(StaticEffect::CostReduction { spells: f, amount });
    }
    // "each creature you control with … has trample" reads as "creatures
    // you control with … have trample".
    let each = l.starts_with("each ");
    let mut c = Cur::new(
        l.strip_prefix("all ")
            .or_else(|| each.then(|| &l[5..]))
            .unwrap_or(l),
    );
    let (affected, plural) = if c.lit("~") {
        (this, true)
    } else {
        filter(&mut c)?
    };
    if !plural && !affected.attached && !each {
        return None;
    }
    if c.lit(" get ") || c.lit(" gets ") {
        let (power, toughness) = pt_mod(&mut c)?;
        // "+1/+1 for each artifact you control", "for each color among …" (CR 613.4c).
        if c.lit(" for each ") {
            let colors = c.lit("color among ");
            // Domain (Kavu Scout; CR 207.2c).
            let domain = !colors && c.lit("basic land type among lands you control");
            // "for each card in your hand" (Dread Slag; CR 613.4c).
            let (mut per, plural) = if domain {
                (
                    ObjectFilter {
                        types: vec!["land".into()],
                        controller: PlayerRel::You,
                        ..ObjectFilter::default()
                    },
                    false,
                )
            } else if !colors && c.lit("card in your hand") {
                (
                    ObjectFilter {
                        zone: Some(ZoneName::Hand),
                        owner: PlayerRel::You,
                        ..ObjectFilter::default()
                    },
                    false,
                )
            } else {
                filter(&mut c)?
            };
            // "for each land card in your graveyard" (Knight of the
            // Reliquary): counted in that zone, not on the battlefield.
            if !colors && c.lit(" in your graveyard") {
                if per.controller != PlayerRel::Any || per.zone.is_some() {
                    return None;
                }
                per.zone = Some(ZoneName::Graveyard);
                per.owner = PlayerRel::You;
            }
            if plural != colors || !c.done() || (power, toughness) == (0, 0) {
                return None;
            }
            // "equipped creature gets +1/+0 for each Equipment attached to
            // it" (Golem-Skin Gauntlets): "it" is the equipped creature, not
            // this, which `attached_to_this` can't say.
            if per.attached_to_this && affected.attached {
                return None;
            }
            let standard = power == 1 && (toughness == 1 || toughness == 0);
            return Some(Ability::Static(StaticAbility {
                effect: StaticEffect::PumpPer {
                    affected,
                    per,
                    power_only: standard && toughness == 0,
                    colors,
                    domain,
                    life: false,
                    each: (!standard).then_some([power, toughness]),
                },
                condition: None,
            }));
        }
        let pump = StaticEffect::Pump {
            affected: affected.clone(),
            power,
            toughness,
        };
        // "enchanted creature gets -2/-0 and loses all abilities" (Mystic
        // Subdual; layer 6, CR 613.1f).
        let mut probe = c;
        if (probe.lit(" and loses all abilities") || probe.lit(" and lose all abilities"))
            && probe.done()
        {
            return Some(Ability::Static(StaticAbility {
                effect: StaticEffect::Multi(vec![
                    pump,
                    StaticEffect::LoseAllAbilities {
                        affected: affected.clone(),
                    },
                ]),
                condition: None,
            }));
        }
        // "equipped creature gets +10/+10 and loses flying" (Colossus Hammer).
        if c.lit(" and lose ") || c.lit(" and loses ") {
            let keyword = keyword_list(&mut c)?;
            let [keyword] = <[Keyword; 1]>::try_from(keyword).ok()?;
            return c.done().then_some(Ability::Static(StaticAbility {
                effect: StaticEffect::Multi(vec![
                    pump,
                    StaticEffect::LoseKeyword {
                        affected: affected.clone(),
                        keyword,
                    },
                ]),
                condition: None,
            }));
        }
        // "enchanted creature gets +2/+1 and can't block" (Gnarled
        // Scarhide), "… and can't be blocked" (Aether Tunnel).
        for (phrase, keyword) in [
            (" and can't be blocked", Keyword::CantBeBlocked),
            (" and can't block", Keyword::CantBlock),
            // Furor of the Bitten (CR 508.1d).
            (
                " and attacks each combat if able",
                Keyword::AttacksEachCombat,
            ),
            (
                " and attack each combat if able",
                Keyword::AttacksEachCombat,
            ),
        ] {
            let mut probe = c;
            if probe.lit(phrase) && probe.done() {
                return Some(Ability::Static(StaticAbility {
                    effect: StaticEffect::Multi(vec![
                        pump,
                        StaticEffect::Grant {
                            affected: affected.clone(),
                            keyword,
                        },
                    ]),
                    condition: None,
                }));
            }
        }
        if c.lit(" and have ") || c.lit(" and has ") {
            let mut all = vec![pump];
            all.extend(
                keyword_list(&mut c)?
                    .into_iter()
                    .map(|keyword| StaticEffect::Grant {
                        affected: affected.clone(),
                        keyword,
                    }),
            );
            return c.done().then_some(Ability::Static(StaticAbility {
                effect: StaticEffect::Multi(all),
                condition: None,
            }));
        }
        return c.done().then_some(Ability::Static(StaticAbility {
            effect: pump,
            condition: None,
        }));
    }
    for (phrase, keywords) in [
        (" can't be blocked", vec![Keyword::CantBeBlocked]),
        (" can't block", vec![Keyword::CantBlock]),
        (" can't attack", vec![Keyword::CantAttack]),
        (
            " can't attack or block",
            vec![Keyword::CantAttack, Keyword::CantBlock],
        ),
        (
            " can't block and can't be blocked",
            vec![Keyword::CantBlock, Keyword::CantBeBlocked],
        ),
        (
            " can block an additional creature each combat",
            vec![Keyword::CanBlockAdditional],
        ),
        (
            " can block any number of creatures",
            vec![Keyword::CanBlockAnyNumber],
        ),
        // "enchanted creature can block only creatures with flying" (Air
        // Bladder; CR 509.1a).
        (
            " can block only creatures with flying",
            vec![Keyword::CanBlockOnlyFlying],
        ),
        // "enchanted creature attacks each combat if able" (CR 508.1d).
        (
            " attacks each combat if able",
            vec![Keyword::AttacksEachCombat],
        ),
        (
            " attack each combat if able",
            vec![Keyword::AttacksEachCombat],
        ),
    ] {
        // "... can't be blocked and has shroud" (Whispersilk Cloak).
        let mut probe = c;
        if probe.lit(phrase)
            && (probe.lit(" and has ") || probe.lit(" and have "))
            && let Some(more) = keyword_list(&mut probe)
            && probe.done()
        {
            let grants: Vec<StaticEffect> = keywords
                .iter()
                .cloned()
                .chain(more)
                .map(|keyword| StaticEffect::Grant {
                    affected: affected.clone(),
                    keyword,
                })
                .collect();
            return Some(Ability::Static(StaticAbility {
                effect: StaticEffect::Multi(grants),
                condition: None,
            }));
        }
        let mut probe = c;
        if probe.lit(phrase) && probe.done() {
            let mut grants: Vec<StaticEffect> = keywords
                .into_iter()
                .map(|keyword| StaticEffect::Grant {
                    affected: affected.clone(),
                    keyword,
                })
                .collect();
            let effect = if grants.len() == 1 {
                grants.remove(0)
            } else {
                StaticEffect::Multi(grants)
            };
            return Some(Ability::Static(StaticAbility {
                effect,
                condition: None,
            }));
        }
    }
    // "enchanted creature loses all abilities" (layer 6, CR 613.1f).
    let mut probe = c;
    if (probe.lit(" loses all abilities") || probe.lit(" lose all abilities"))
        && probe.done()
        && affected.attached
    {
        return Some(Ability::Static(StaticAbility {
            effect: StaticEffect::LoseAllAbilities { affected },
            condition: None,
        }));
    }
    // CR 502.3. "Islands don't untap during their controllers' untap
    // steps" (Choke).
    if c.lit(" doesn't untap during its controller's untap step")
        || (affected.controller == PlayerRel::Any
            && !affected.attached
            && c.lit(" don't untap during their controllers' untap steps"))
    {
        return c.done().then_some(Ability::Static(StaticAbility {
            effect: StaticEffect::DoesntUntap(affected),
            condition: None,
        }));
    }
    if c.lit(" have ") || c.lit(" has ") {
        let mut grants: Vec<StaticEffect> = keyword_list(&mut c)?
            .into_iter()
            .map(|keyword| StaticEffect::Grant {
                affected: affected.clone(),
                keyword,
            })
            .collect();
        let effect = if grants.len() == 1 {
            grants.remove(0)
        } else {
            StaticEffect::Multi(grants)
        };
        return c.done().then_some(Ability::Static(StaticAbility {
            effect,
            condition: None,
        }));
    }
    None
}

/// "1/1 white Soldier creature token[s] [with flying]", "2/2 colorless
/// Construct artifact creature token" (CR 111.4).
fn creature_token(c: &mut Cur, plural: bool) -> Option<TokenSpec> {
    let spec = creature_token_body_with(c, Some(plural))?;
    Some(spec)
}

/// "2/2 Assembly-Worker artifact creature [with …]" (no "token").
fn creature_token_body(c: &mut Cur) -> Option<TokenSpec> {
    creature_token_body_with(c, None)
}

fn creature_token_body_with(c: &mut Cur, token: Option<bool>) -> Option<TokenSpec> {
    let sign_free = |c: &mut Cur| u32::try_from(c.number()?).ok();
    let power = i32::try_from(sign_free(c)?).ok()?;
    if !c.lit("/") {
        return None;
    }
    let toughness = i32::try_from(sign_free(c)?).ok()?;
    c.lit(" ");
    let mut colors = String::new();
    let starts_with_color =
        c.s.starts_with("colorless") || COLORS.iter().any(|(w, _)| c.s.starts_with(w));
    // "becomes a 2/2 Assembly-Worker artifact creature": no color word.
    let no_color = token.is_none() && !starts_with_color;
    if no_color {
    } else if !c.word("colorless") {
        loop {
            let i = COLORS.iter().position(|(w, _)| c.word(w))?;
            colors.push_str(COLORS[i].1);
            if !c.lit(" and ") {
                break;
            }
        }
    }
    let mut subtypes = Vec::new();
    let mut first = true;
    loop {
        if !(first && no_color) && !c.lit(" ") {
            return None;
        }
        first = false;
        let mut probe = *c;
        match creature_type(&mut probe) {
            // "pegasus", "merfolk": a type spelled the same in the plural
            // is still an adjective here.
            Some((t, plural))
                if !plural || c.s[..c.s.len() - probe.s.len()].eq_ignore_ascii_case(&t) =>
            {
                subtypes.push(t);
                *c = probe;
            }
            // "becomes a 1/1 Phyrexian Blinkmoth artifact creature": some
            // types appear only in rules text, never on a creature card's
            // type line. Before "[artifact] creature" any word is a subtype.
            _ if token.is_none() => match unlisted_subtype(&mut probe) {
                Some(t) => {
                    subtypes.push(t);
                    *c = probe;
                }
                None => break,
            },
            _ => break,
        }
    }
    if subtypes.is_empty() && token.is_some() {
        return None;
    }
    let mut types = Vec::new();
    for t in ["artifact", "enchantment"] {
        if c.word(t) {
            types.push(t.to_owned());
            c.lit(" ");
        }
    }
    match token {
        Some(plural) => {
            if !c.lit("creature ") {
                return None;
            }
            if !(if plural {
                c.word("tokens")
            } else {
                c.word("token")
            }) {
                return None;
            }
        }
        None => {
            if !c.word("creature") {
                return None;
            }
        }
    }
    // "… token named cadet" (Ingris; CR 111.4): the rest of the clause.
    let mut name = None;
    if token.is_some()
        && let Some(rest) = c.s.strip_prefix(" named ")
    {
        let len = rest.find(['.', ',', '"']).unwrap_or(rest.len());
        let n = &rest[..len];
        if n.is_empty() || n.contains(" with ") || n.contains(" and ") {
            return None;
        }
        // Title-cased here; [`restore_token_names`] restores the printed name.
        name = Some(title_words(n));
        c.s = &rest[len..];
    }
    // "… token with \"whenever you cast a noncreature spell, this token
    // deals 1 damage to each opponent.\"" (Mage Siege; CR 111.4, 113.1).
    let mut abilities = Vec::new();
    let mut probe = *c;
    if token.is_some()
        && probe.lit(" with \"")
        && let Some(end) = probe.s.find('"')
        // "~" in a token's ability is the token; "a card named ~" there
        // means the card that made it (Deathpact Angel), not read yet.
        && !probe.s[..end].contains("named ~")
        && let Some(LineIr::Abilities(a)) = parse_line(probe.s[..end].trim_end_matches('.'), false)
    {
        abilities = a;
        c.s = &probe.s[end + 1..];
    }
    let keywords = if abilities.is_empty() && c.lit(" with ") {
        keyword_list(c)?
    } else {
        Vec::new()
    };
    // "… token with toxic 1 and \"this token can't block.\"" (Mirrex).
    let mut probe = *c;
    if token.is_some()
        && !keywords.is_empty()
        && probe.lit(" and \"")
        && let Some(end) = probe.s.find('"')
        && !probe.s[..end].contains("named ~")
        && let Some(LineIr::Abilities(a)) = parse_line(probe.s[..end].trim_end_matches('.'), false)
    {
        abilities = a;
        c.s = &probe.s[end + 1..];
    }
    Some(TokenSpec::Creature {
        power,
        toughness,
        colors,
        subtypes,
        keywords,
        name,
        types,
        abilities,
    })
}

/// A word that isn't a known creature type, taken as one ("blinkmoth" →
/// "Blinkmoth") when the next word is a card type, so the grammar leaves no
/// other reading.
fn unlisted_subtype(c: &mut Cur) -> Option<String> {
    let len =
        c.s.find(|ch: char| !(ch.is_ascii_alphabetic() || ch == '-'))
            .unwrap_or(c.s.len());
    let w = &c.s[..len];
    let is_word = |w: &str| {
        !w.is_empty()
            && w.chars().all(|ch| ch.is_ascii_alphabetic() || ch == '-')
            && !TYPES.iter().any(|t| w.starts_with(t))
            && !COLORS.iter().any(|(col, _)| w == *col)
    };
    if !is_word(w) {
        return None;
    }
    // Every word up to "[artifact] creature" must be a subtype candidate.
    let mut rest = c.s[len..].split(' ').skip(1);
    loop {
        match rest.next() {
            Some("creature" | "artifact") => break,
            Some(x) if is_word(x) => {}
            _ => return None,
        }
    }
    let name = w
        .split('-')
        .map(|p| {
            let mut ch = p.chars();
            ch.next()
                .map(|f| f.to_ascii_uppercase().to_string() + ch.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join("-");
    c.s = &c.s[len..];
    Some(name)
}

/// Overload's text (CR 702.96a): every "target [filter]" becomes "each
/// [filter]". `None` if a target isn't an object filter or is used another way.
fn overload_effect(e: &Effect, targets: &[TargetSpec]) -> Option<Effect> {
    fn walk(v: &mut serde_json::Value, filters: &[serde_json::Value]) -> bool {
        use serde_json::Value;
        let target_of = |v: &Value| v.get("target").and_then(Value::as_u64).map(|i| i as usize);
        match v {
            Value::Object(m) => {
                // ObjectSet::One(Target(i)) → ObjectSet::All(filter).
                if m.len() == 1
                    && let Some(one) = m.get("one")
                    && let Some(i) = target_of(one)
                {
                    let Some(f) = filters.get(i) else {
                        return false;
                    };
                    *v = serde_json::json!({ "all": f });
                    return true;
                }
                // DealDamage's Recipient::Target(i) → Recipient::Each(filter).
                if let Some(to) = m.get_mut("to")
                    && let Some(i) = target_of(to)
                    && to.as_object().is_some_and(|o| o.len() == 1)
                {
                    let Some(f) = filters.get(i) else {
                        return false;
                    };
                    *to = serde_json::json!({ "each": f });
                }
                if m.contains_key("target") {
                    return false;
                }
                m.values_mut().all(|x| walk(x, filters))
            }
            Value::Array(a) => a.iter_mut().all(|x| walk(x, filters)),
            _ => true,
        }
    }
    let filters: Vec<serde_json::Value> = targets
        .iter()
        .map(|t| match &t.what {
            TargetKind::Object(f) if t.up_to.is_none() && f.zone.is_none() => {
                serde_json::to_value(f).ok()
            }
            _ => None,
        })
        .collect::<Option<_>>()?;
    let mut v = serde_json::to_value(e).ok()?;
    if !walk(&mut v, &filters) {
        return None;
    }
    serde_json::from_value(v).ok()
}

/// "exile a red card from your hand", "sacrifice a Mountain": an
/// alternative cost (CR 118.9).
fn alt_cost_text(text: &str) -> Option<Vec<CostPart>> {
    // "pay {1} and return a basic land you control to its owner's hand"
    // (Mistvein Borderpost): both parts are the alternative cost.
    if let Some(rest) = text.strip_prefix("pay ")
        && let Some((mana, other)) = rest.split_once(" and ")
    {
        let mut parts = cost_list(mana)?;
        let mut more = alt_cost_text(other)?;
        if !matches!(parts.as_slice(), [CostPart::Mana(_)]) {
            return None;
        }
        parts.append(&mut more);
        return Some(parts);
    }
    let mut c = Cur::new(text);
    if c.lit("exile a ") {
        let (f, false) = filter(&mut c)? else {
            return None;
        };
        // The Shoals: X is the exiled card's mana value (CR 107.3).
        if c.lit(" with mana value x from your hand") && c.done() {
            return Some(vec![CostPart::ExileFromHandForX(f)]);
        }
        return (c.lit(" card from your hand") || c.lit(" from your hand"))
            .then_some(())
            .filter(|()| c.done())
            .map(|()| vec![CostPart::ExileFromHand(f)]);
    }
    let parts = cost_list(text)?;
    (parts.len() == 1).then_some(parts)
}

/// The window of "cast this spell only [window]" (CR 601.3).
fn cast_window(text: &str) -> Option<Condition> {
    use crate::ir::TurnWindow as W;
    let (window, whose, attacked_you) = match text {
        "during combat" => (W::Combat, PlayerRel::Any, false),
        "during combat on your turn" => (W::Combat, PlayerRel::You, false),
        "during combat on an opponent's turn" => (W::Combat, PlayerRel::Opponent, false),
        "during combat before blockers are declared" => {
            (W::CombatBeforeBlockers, PlayerRel::Any, false)
        }
        "during combat on your turn before blockers are declared" => {
            (W::CombatBeforeBlockers, PlayerRel::You, false)
        }
        "during combat after blockers are declared" => {
            (W::CombatAfterBlockers, PlayerRel::Any, false)
        }
        "during the declare attackers step" => (W::DeclareAttackers, PlayerRel::Any, false),
        "during your declare attackers step" => (W::DeclareAttackers, PlayerRel::You, false),
        "during the declare attackers step and only if you've been attacked this step" => {
            (W::DeclareAttackers, PlayerRel::Any, true)
        }
        "during the declare blockers step" => (W::DeclareBlockers, PlayerRel::Any, false),
        "during the declare blockers step on an opponent's turn" => {
            (W::DeclareBlockers, PlayerRel::Opponent, false)
        }
        "after combat" => (W::AfterCombat, PlayerRel::Any, false),
        "during your end step" => (W::End, PlayerRel::You, false),
        "during an opponent's upkeep" => (W::Upkeep, PlayerRel::Opponent, false),
        "during an opponent's turn" => (W::Turn, PlayerRel::Opponent, false),
        "during an opponent's turn, before attackers are declared" => {
            (W::BeforeAttackers, PlayerRel::Opponent, false)
        }
        "during your turn" => return Some(Condition::YourTurn),
        // "Cast this spell only if you've cast another spell this turn"
        // (Illusory Angel; CR 601.3): this one isn't cast yet as it's offered.
        "if you've cast another spell this turn" => {
            return Some(Condition::AtLeast(
                Quantity::Expr(QuantityExpr::SpellsCastThisTurn {
                    by: PlayerRel::You,
                    color: None,
                    types: Vec::new(),
                }),
                Quantity::Fixed(1),
            ));
        }
        _ => return None,
    };
    Some(Condition::Window {
        window,
        whose,
        attacked_you,
    })
}

/// "an opponent controls an Island and you control a Mountain": each part
/// "an opponent controls a [filter]" or "you control a [filter]".
fn free_cast_condition(text: &str) -> Option<Condition> {
    // "If you control a commander, you may cast ~ without paying its mana
    // cost" (Flawless Maneuver; CR 903.3).
    if text == "you control a commander" {
        return Some(Condition::ControlCommander);
    }
    let mut parts = Vec::new();
    for part in text.split(" and ") {
        let (rest, rel) = match part.strip_prefix("an opponent controls ") {
            Some(r) => (r, PlayerRel::Opponent),
            None => (part.strip_prefix("you control ")?, PlayerRel::You),
        };
        let rest = rest
            .strip_prefix("a ")
            .or_else(|| rest.strip_prefix("an "))?;
        let mut c = Cur::new(rest);
        let (mut f, false) = filter(&mut c)? else {
            return None;
        };
        if !c.done() || f.controller != PlayerRel::Any {
            return None;
        }
        f.controller = rel;
        parts.push(Condition::AtLeast(
            Quantity::Expr(QuantityExpr::Count(f)),
            Quantity::Fixed(1),
        ));
    }
    (!parts.is_empty()).then_some(Condition::All(parts))
}

/// The condition of "activate only if [text]".
/// What "for each" counts: "creature you control", "card in your hand",
/// "charge counter on ~".
fn for_each_qty(c: &mut Cur) -> Option<QuantityExpr> {
    // "creature card in your graveyard", "instant and sorcery card in your
    // graveyard" (CR 601.2f cost reductions; any of the types).
    if let Some(head) = c.s.strip_suffix(" card in your graveyard") {
        let head = head.replace(" and ", " or ");
        let mut p = Cur::new(&head);
        let f = if head.is_empty() {
            Some(ObjectFilter::default())
        } else {
            filter(&mut p)
                .filter(|(_, plural)| !plural && p.done())
                .map(|x| x.0)
        };
        if let Some(mut f) = f {
            f.zone = Some(ZoneName::Graveyard);
            f.owner = PlayerRel::You;
            c.s = &c.s[c.s.len()..];
            return Some(QuantityExpr::Count(f));
        }
    }
    if c.lit("card in your hand") {
        return Some(QuantityExpr::CardsInHand(PlayerRef::You));
    }
    // Domain (CR 207.2c).
    if c.lit("basic land type among lands you control") {
        return Some(QuantityExpr::Domain);
    }
    // "for each storage counter removed this way": the X the ability's
    // "remove x storage counters" cost announced (CR 107.3a).
    for k in ["storage", "charge"] {
        if c.lit(&format!("{k} counter removed this way")) {
            return Some(QuantityExpr::X);
        }
    }
    // "for each card in your graveyard" (Countervailing Winds).
    if c.lit("card in your graveyard") {
        return Some(QuantityExpr::Count(ObjectFilter {
            zone: Some(ZoneName::Graveyard),
            owner: PlayerRel::You,
            ..ObjectFilter::default()
        }));
    }
    // "for each creature that attacked this turn" (CR 508.1).
    if c.lit("creature that attacked this turn") {
        return Some(QuantityExpr::CreaturesAttackedThisTurn);
    }
    // "for each creature that died this turn" (CR 700.4).
    if c.lit("creature that died this turn") {
        return Some(QuantityExpr::CreaturesDiedThisTurn(ObjectFilter {
            types: vec!["creature".into()],
            ..ObjectFilter::default()
        }));
    }
    // Multikicker (CR 702.33c-d).
    if c.lit("time it was kicked")
        || c.lit("time ~ was kicked")
        || c.lit("time this spell was kicked")
    {
        return Some(QuantityExpr::TimesKicked);
    }
    // "creature blocking it [beyond the first]" (Rabid Elephant, Jungle
    // Wurm; the rampage count, CR 702.23a).
    if c.lit("creature blocking it beyond the first") {
        return Some(QuantityExpr::Plus(
            Box::new(Quantity::Expr(QuantityExpr::BlockingThis)),
            -1,
        ));
    }
    if c.lit("creature blocking it") {
        return Some(QuantityExpr::BlockingThis);
    }
    // "creature sacrificed this way" (Plunge into Darkness).
    if c.lit("creature sacrificed this way") {
        return Some(QuantityExpr::NumberRemembered("sacrificed".into()));
    }
    // "creature in your party" (Coveted Prize; CR 700.8).
    if c.lit("creature in your party") {
        return Some(QuantityExpr::PartySize(PlayerRef::You));
    }
    // "color among permanents you control" (Chromatic Orrery; CR 105.2).
    let mut p = *c;
    if p.lit("color among ")
        && let Some((f, true)) = filter(&mut p)
        && f.zone.is_none()
    {
        *c = p;
        return Some(QuantityExpr::ColorsAmong(f));
    }
    // "graveyard with seven or more cards in it" (The Master of Lake-town).
    let mut p = *c;
    if p.lit("graveyard with ")
        && let Some(n) = p.number()
        && p.lit(" or more cards in it")
    {
        *c = p;
        return Some(QuantityExpr::GraveyardsWithAtLeast(u32::try_from(n).ok()?));
    }
    let mut p = *c;
    if let Some(counter) = counter_kind(&mut p)
        && p.lit(" counter on ~")
    {
        *c = p;
        return Some(QuantityExpr::CountersOn {
            what: ObjectRef::This,
            counter,
        });
    }
    let mut p = *c;
    if let Some((f, false)) = filter(&mut p)
        && f.zone.is_none()
    {
        *c = p;
        return Some(QuantityExpr::Count(f));
    }
    // "creature card in your graveyard" (Wight of the Reliquary).
    let mut p = *c;
    if let Some((f, false)) = filter(&mut p)
        && f.zone == Some(ZoneName::Graveyard)
        && f.owner == PlayerRel::You
    {
        *c = p;
        return Some(QuantityExpr::Count(f));
    }
    None
}

/// "There are N or more card types among cards in your graveyard" (delirium).
fn delirium(n: i64) -> Condition {
    Condition::AtLeast(
        Quantity::Expr(QuantityExpr::CardTypesInGraveyard(PlayerRef::You)),
        Quantity::Fixed(n),
    )
}

pub(crate) fn activation_condition(text: &str) -> Option<Condition> {
    // "if ~ entered this turn or if you control a basic land" (Gathering
    // Place): either condition (CR 602.5b).
    if let Some((a, b)) = text.split_once(" or if ")
        && let (Some(a), Some(b)) = (activation_condition(a), activation_condition(b))
    {
        return Some(Condition::AnyOf(vec![a, b]));
    }
    // Delirium: "if there are four or more card types among cards in your
    // graveyard" (CR 207.2c).
    if let Some(n) = text
        .strip_prefix("there are ")
        .and_then(|r| r.strip_suffix(" or more card types among cards in your graveyard"))
    {
        let mut c = Cur::new(n);
        let n = c.number()?;
        return c.done().then(|| delirium(n));
    }
    // "as long as ~ is equipped" (Skyhunter Cub; CR 301.5): an Equipment
    // is attached to it; "~ is enchanted": an Aura (CR 303.4).
    for (t, what) in [("~ is equipped", "equipment"), ("~ is enchanted", "aura")] {
        if text == t {
            let s = format!("{what} attached to ~");
            let mut c = Cur::new(&s);
            let (f, false) = filter(&mut c)? else {
                return None;
            };
            return (c.done() && f.attached_to_this).then_some(Condition::AtLeast(
                Quantity::Expr(QuantityExpr::Count(f)),
                Quantity::Fixed(1),
            ));
        }
    }
    // "if you have no cards in hand" (hellbent, an ability word with no
    // rules meaning of its own; CR 207.2c).
    if text == "you have no cards in hand" {
        return Some(Condition::Not(Box::new(Condition::AtLeast(
            Quantity::Expr(QuantityExpr::CardsInHand(PlayerRef::You)),
            Quantity::Fixed(1),
        ))));
    }
    // "if enchanted creature is white and untapped" (Nature's Chosen).
    // "as long as equipped creature is legendary" (Champion's Helm).
    if let Some(rest) = text
        .strip_prefix("enchanted creature is ")
        .or_else(|| text.strip_prefix("equipped creature is "))
    {
        let mut f = ObjectFilter::default();
        for w in rest.split(" and ") {
            match w {
                "legendary" => f.supertypes = vec!["legendary".into()],
                "untapped" => f.tapped = Some(false),
                "tapped" => f.tapped = Some(true),
                "white" => f.color = Some("W".into()),
                "blue" => f.color = Some("U".into()),
                "black" => f.color = Some("B".into()),
                "red" => f.color = Some("R".into()),
                "green" => f.color = Some("G".into()),
                // "as long as equipped creature is a human" (Silver-Inlaid
                // Dagger).
                _ => {
                    let t = w.strip_prefix("a ").or_else(|| w.strip_prefix("an "))?;
                    let mut c = Cur::new(t);
                    let (sub, false) = creature_type(&mut c)? else {
                        return None;
                    };
                    if !c.done() || !f.subtypes.is_empty() {
                        return None;
                    }
                    f.subtypes.push(sub);
                }
            }
        }
        return Some(Condition::AttachedToMatches(f));
    }
    // "if an opponent lost life this turn" (Bloodthirst-like; CR 119.3).
    if text == "an opponent lost life this turn" {
        return Some(Condition::AtLeast(
            Quantity::Expr(QuantityExpr::OpponentsLostLifeThisTurn),
            Quantity::Fixed(1),
        ));
    }
    // Morbid: "if a creature died this turn" (CR 700.4); "if five or more
    // creatures died this turn".
    if let Some(head) = text.strip_suffix(" died this turn") {
        let died = |f: ObjectFilter, n: i64| {
            Condition::AtLeast(
                Quantity::Expr(QuantityExpr::CreaturesDiedThisTurn(f)),
                Quantity::Fixed(n),
            )
        };
        let creature = || ObjectFilter {
            types: vec!["creature".into()],
            ..ObjectFilter::default()
        };
        match head {
            "a creature" => return Some(died(creature(), 1)),
            "a creature you control" => {
                return Some(died(
                    ObjectFilter {
                        controller: PlayerRel::You,
                        ..creature()
                    },
                    1,
                ));
            }
            "a creature an opponent controlled" => {
                return Some(died(
                    ObjectFilter {
                        controller: PlayerRel::Opponent,
                        ..creature()
                    },
                    1,
                ));
            }
            _ => {}
        }
        let mut c = Cur::new(head);
        if let Some(n) = c.number()
            && n >= 2
            && c.lit(" or more creatures")
            && c.done()
        {
            return Some(died(creature(), n));
        }
    }
    // "if you attacked with two or more creatures this turn" (Minas
    // Tirith; CR 508.1).
    if let Some(n) = text
        .strip_prefix("you attacked with ")
        .and_then(|r| r.strip_suffix(" or more creatures this turn"))
        .and_then(|n| Cur::new(n).number())
        .and_then(|n| u32::try_from(n).ok())
    {
        return Some(Condition::AttackedWithAtLeast(n));
    }
    // "if ~ is untapped" (Howling Mine; CR 603.4).
    match text {
        // Raid (CR 207.2c).
        "you attacked this turn" | "you attacked with a creature this turn" => {
            return Some(Condition::YouAttackedThisTurn);
        }
        // "if you didn't attack with a creature this turn, sacrifice this
        // Aura" (Curious Obsession; CR 603.4).
        "you didn't attack with a creature this turn" => {
            return Some(Condition::Not(Box::new(Condition::YouAttackedThisTurn)));
        }
        // CR 603.10a (Buzzard-Wasp Colony).
        "it had counters on it" => return Some(Condition::ItHadCounters),
        // CR 111.1 (Idol of Oblivion).
        "you created a token this turn" => return Some(Condition::CreatedTokenThisTurn),
        "~ is untapped" => return Some(Condition::Not(Box::new(Condition::ThisTapped))),
        "~ is tapped" => return Some(Condition::ThisTapped),
        "~ entered this turn" => return Some(Condition::ThisEnteredThisTurn),
        "~ is in the command zone or on the battlefield" => {
            return Some(Condition::ThisInCommandZoneOrOnBattlefield);
        }
        // "when ~ enters, if it was kicked" (CR 702.33d).
        "it was kicked" => return Some(Condition::Kicked),
        // Werewolves: "if no spells were cast last turn, transform ~".
        "no spells were cast last turn" => {
            return Some(Condition::Not(Box::new(Condition::SpellsCastLastTurn(1))));
        }
        "a player cast two or more spells last turn" => {
            return Some(Condition::SpellsCastLastTurn(2));
        }
        "it wasn't kicked" | "~ wasn't kicked" => {
            return Some(Condition::Not(Box::new(Condition::Kicked)));
        }
        _ => {}
    }
    // "if you control no Snakes" (Ophiomancer).
    if let Some(rest) = text.strip_prefix("you control no ") {
        let mut c = Cur::new(rest);
        let (mut f, true) = filter(&mut c)? else {
            return None;
        };
        if !c.done() || f.controller != PlayerRel::Any {
            return None;
        }
        f.controller = PlayerRel::You;
        return Some(Condition::Not(Box::new(Condition::AtLeast(
            Quantity::Expr(QuantityExpr::Count(f)),
            Quantity::Fixed(1),
        ))));
    }
    if text == "you're the monarch" {
        return Some(Condition::YouAreMonarch);
    }
    if text == "it's the first combat phase of the turn" {
        return Some(Condition::FirstCombatPhase);
    }
    if text == "you have the city's blessing" {
        return Some(Condition::CitysBlessing);
    }
    if text == "you gained life this turn" {
        return Some(Condition::GainedLifeThisTurn);
    }
    if text == "you have a full party" {
        return Some(full_party());
    }
    // "if you control a red permanent other than ~" (CR 603.4).
    if let Some(rest) = text
        .strip_prefix("you control an ")
        .or_else(|| text.strip_prefix("you control a "))
    {
        let (rest, other) = match rest.strip_suffix(" other than ~") {
            Some(r) => (r, true),
            None => (rest, false),
        };
        let mut c = Cur::new(rest);
        // Falls through when it isn't one plain filter ("a Swamp or a
        // Mountain" is handled below).
        if let Some((mut f, false)) = filter(&mut c)
            && c.done()
            && f.controller == PlayerRel::Any
            && !f.this
        {
            f.controller = PlayerRel::You;
            f.other |= other;
            return Some(Condition::AtLeast(
                Quantity::Expr(QuantityExpr::Count(f)),
                Quantity::Fixed(1),
            ));
        }
    }
    // "an opponent controls more lands than you" (Land Tax).
    if let Some(rest) = text
        .strip_prefix("an opponent controls more ")
        .and_then(|r| r.strip_suffix(" than you"))
    {
        let mut c = Cur::new(rest);
        if let Some((f, true)) = filter(&mut c)
            && c.done()
            && f.controller == PlayerRel::Any
        {
            return Some(Condition::OpponentControlsMore(f));
        }
        return None;
    }
    // "~ has twenty or more growth counters on it" (Simic Ascendancy).
    if let Some(rest) = text.strip_prefix("~ has ") {
        // "~ has a -1/-1 counter on it" (Moonshadow).
        if let Some(kind) = rest
            .strip_prefix("a ")
            .and_then(|r| r.strip_suffix(" counter on it"))
        {
            let mut c = Cur::new(kind);
            let counter = counter_kind(&mut c)?;
            return c.done().then_some(Condition::AtLeast(
                Quantity::Expr(QuantityExpr::CountersOn {
                    what: ObjectRef::This,
                    counter,
                }),
                Quantity::Fixed(1),
            ));
        }
        let mut c = Cur::new(rest);
        let n = c.number()?;
        if !c.lit(" or more ") {
            return None;
        }
        let counter = counter_kind(&mut c)?;
        return (c.s == " counters on it").then_some(Condition::AtLeast(
            Quantity::Expr(QuantityExpr::CountersOn {
                what: ObjectRef::This,
                counter,
            }),
            Quantity::Fixed(n),
        ));
    }
    // "you control seven or more lands with different names" (Field of the
    // Dead; CR 201.2).
    if let Some(rest) = text
        .strip_prefix("you control ")
        .and_then(|r| r.strip_suffix(" with different names"))
    {
        let mut c = Cur::new(rest);
        let n = c.number()?;
        if !c.lit(" or more ") {
            return None;
        }
        let (mut f, true) = filter(&mut c)? else {
            return None;
        };
        if !c.done() || f.controller != PlayerRel::Any {
            return None;
        }
        f.controller = PlayerRel::You;
        return Some(Condition::AtLeast(
            Quantity::Expr(QuantityExpr::DistinctNames(f)),
            Quantity::Fixed(n),
        ));
    }
    // "you have 40 or more life" (Felidar Sovereign; CR 603.4).
    if let Some(n) = text
        .strip_prefix("you have ")
        .and_then(|r| r.strip_suffix(" or more life"))
        .and_then(|n| Cur::new(n).number())
    {
        return Some(Condition::AtLeast(
            Quantity::Expr(QuantityExpr::LifeOf(PlayerRef::You)),
            Quantity::Fixed(n),
        ));
    }
    // "there are no charge counters on ~" (Jeweled Amulet; CR 602.5b).
    if let Some(rest) = text.strip_prefix("there are no ") {
        let mut c = Cur::new(rest);
        let counter = counter_kind(&mut c)?;
        return (c.s == " counters on ~").then(|| {
            Condition::Not(Box::new(Condition::AtLeast(
                Quantity::Expr(QuantityExpr::CountersOn {
                    what: ObjectRef::This,
                    counter,
                }),
                Quantity::Fixed(1),
            )))
        });
    }
    // "~ is a creature" (Flywheel Racer).
    if let Some(t) = text.strip_prefix("~ is a ")
        && TYPES.contains(&t)
    {
        return Some(Condition::AtLeast(
            Quantity::Expr(QuantityExpr::Count(ObjectFilter {
                this: true,
                types: vec![t.into()],
                ..ObjectFilter::default()
            })),
            Quantity::Fixed(1),
        ));
    }
    // "you control an Urza's Mine and an Urza's Power-Plant" (Urza's
    // Tower): each part holds.
    if let Some(rest) = text
        .strip_prefix("you control an ")
        .or_else(|| text.strip_prefix("you control a "))
        && let Some((x, y)) = rest
            .split_once(" and an ")
            .or_else(|| rest.split_once(" and a "))
        && !x.contains(" or ")
        && let Some(cx) = activation_condition(&format!("you control a {x}"))
        && let Some(cy) = activation_condition(&format!("you control a {y}"))
    {
        return Some(Condition::All(vec![cx, cy]));
    }
    // "you control a Swamp or a Mountain" (the Verges), "you control an
    // artifact" (CR 602.5b).
    if let Some(rest) = text
        .strip_prefix("you control a ")
        .or_else(|| text.strip_prefix("you control an "))
    {
        let mut filters = Vec::new();
        // Alternatives are "a X or a Y"; "power 4 or greater" isn't one.
        let alternatives = rest.replace(" or an ", " or a ");
        for part in alternatives.split(" or a ") {
            let mut c = Cur::new(part);
            // "Plains" reads the same singular and plural.
            let (f, plural) = filter(&mut c)?;
            if (plural && part != "plains") || !c.done() || f.controller != PlayerRel::Any {
                return None;
            }
            filters.push(f);
        }
        let f = if filters.len() == 1 {
            ObjectFilter {
                controller: PlayerRel::You,
                ..filters.remove(0)
            }
        } else {
            ObjectFilter {
                any_of: filters,
                controller: PlayerRel::You,
                ..ObjectFilter::default()
            }
        };
        return Some(Condition::AtLeast(
            Quantity::Expr(QuantityExpr::Count(f)),
            Quantity::Fixed(1),
        ));
    }
    let mut c = Cur::new(text);
    // "if that player has two or fewer cards in hand" (Lavaborn Muse; an
    // intervening "if", CR 603.4): the triggering player's hand.
    if c.lit("that player has ") {
        let n = c.number()?;
        if c.lit(" or fewer cards in hand") && c.done() {
            return Some(Condition::Not(Box::new(Condition::AtLeast(
                Quantity::Expr(QuantityExpr::CardsInHand(PlayerRef::Triggering)),
                Quantity::Fixed(n + 1),
            ))));
        }
        return None;
    }
    if c.lit("there are ") {
        let n = c.number()?;
        if c.lit(" or more cards in your graveyard") && c.done() {
            return Some(Condition::AtLeast(
                Quantity::Expr(QuantityExpr::Count(ObjectFilter {
                    zone: Some(ZoneName::Graveyard),
                    owner: PlayerRel::You,
                    ..ObjectFilter::default()
                })),
                Quantity::Fixed(n),
            ));
        }
        // "there are four or more permanent cards in your graveyard"
        // (descend 4, CR 207.2c), "two or more instant and/or sorcery cards":
        // after a trigger condition, an intervening "if" (CR 603.4).
        if c.lit(" or more ")
            && let Some((mut f, true)) = filter(&mut c)
            && c.lit(" in your graveyard")
            && c.done()
        {
            f.zone = Some(ZoneName::Graveyard);
            f.owner = PlayerRel::You;
            return Some(Condition::AtLeast(
                Quantity::Expr(QuantityExpr::Count(f)),
                Quantity::Fixed(n),
            ));
        }
        return None;
    }
    if text == "you control your commander" {
        return Some(Condition::ControlCommander);
    }
    if c.lit("you control ") {
        let n = c.number()?;
        c.lit(" or more");
        c.lit(" ");
        let (mut f, plural) = filter(&mut c)?;
        if !c.done() || plural != (n != 1) || f.controller != PlayerRel::Any {
            return None;
        }
        f.controller = PlayerRel::You;
        return Some(Condition::AtLeast(
            Quantity::Expr(QuantityExpr::Count(f)),
            Quantity::Fixed(n),
        ));
    }
    None
}

fn sub_filter(sub: &str) -> ObjectFilter {
    ObjectFilter {
        subtypes: vec![sub.into()],
        ..ObjectFilter::default()
    }
}

/// The spells a "[kind] spells you cast [qualifier]" phrase names:
/// "instant and sorcery", "aura and equipment" (either one), "blue",
/// "creature" + "with power 4 or greater".
fn spell_kind_filter(spells: &str, qualifier: &str) -> Option<ObjectFilter> {
    // "with power 4 or greater", "with mana value 6 or greater" (CR 208.1, 202.3).
    if !qualifier.is_empty() {
        let mut f = spell_kind_filter(spells, "")?;
        let mut c = Cur::new(qualifier);
        let power = c.lit("with power ");
        if !power && !c.lit("with mana value ") {
            return None;
        }
        let n = c.number()?;
        let greater = c.lit(" or greater");
        if !greater && !c.lit(" or less") {
            return None;
        }
        if !c.done() {
            return None;
        }
        match (power, greater) {
            (true, true) => f.min_power = Some(i32::try_from(n).ok()?),
            (true, false) => f.max_power = Some(i32::try_from(n).ok()?),
            (false, true) => f.min_mana_value = Some(u32::try_from(n).ok()?),
            (false, false) => f.max_mana_value = Some(u32::try_from(n).ok()?),
        }
        return Some(f);
    }
    if spells == "instant and sorcery" {
        return Some(ObjectFilter {
            types: vec!["instant".into(), "sorcery".into()],
            ..ObjectFilter::default()
        });
    }
    let one = |spells: &str| -> Option<ObjectFilter> {
        let text = format!("{spells} spell");
        let mut c = Cur::new(&text);
        let (f, false) = filter(&mut c)? else {
            return None;
        };
        (c.s == " spell" && f.controller == PlayerRel::Any).then_some(f)
    };
    // "aura and equipment spells": either kind (CR 205.3).
    if let Some((a, b)) = spells.split_once(" and ") {
        let (fa, fb) = (one(a)?, one(b)?);
        let bare = |f: &ObjectFilter| {
            ObjectFilter {
                types: Vec::new(),
                subtypes: Vec::new(),
                ..f.clone()
            } == ObjectFilter::default()
        };
        if !(bare(&fa) && bare(&fb)) {
            return None;
        }
        return match (
            fa.types.len(),
            fa.subtypes.len(),
            fb.types.len(),
            fb.subtypes.len(),
        ) {
            (1, 0, 1, 0) => Some(ObjectFilter {
                types: [fa.types, fb.types].concat(),
                ..ObjectFilter::default()
            }),
            (0, 1, 0, 1) => Some(ObjectFilter {
                subtypes: [fa.subtypes, fb.subtypes].concat(),
                ..ObjectFilter::default()
            }),
            _ => None,
        };
    }
    one(spells)
}

/// "you may cast creature spells as though they had flash" (CR 601.3b).
#[inline(never)]
fn filtered_flash(l: &str) -> Option<Ability> {
    let spells = l
        .strip_prefix("you may cast ")?
        .strip_suffix(" spells as though they had flash")?;
    if matches!(spells, "sorcery" | "noncreature" | "artifact") {
        return None;
    }
    let f = spell_kind_filter(spells, "")?;
    Some(Ability::Static(StaticAbility {
        effect: StaticEffect::Rule(RuleMod::CastAsThoughFlash(f)),
        condition: None,
    }))
}

/// "as long as ~ has seven or more quest counters on it, creatures you
/// control get +5/+5": a static with an [`activation_condition`] (CR 604.1).
/// Out of [`static_line`] to keep its stack frame small.
#[inline(never)]
fn as_long_as(l: &str) -> Option<Ability> {
    let rest = l.strip_prefix("as long as ")?;
    if rest.starts_with("there are ") || rest.starts_with("you have ") {
        return None;
    }
    let (cond, body) = rest.split_once(", ")?;
    let condition = activation_condition(cond)?;
    // "as long as equipped creature is legendary, it has hexproof"
    // (Champion's Helm): "it" is that creature.
    let attached_it;
    let body = match (cond.split_once(" is "), body.strip_prefix("it ")) {
        // "as long as ~ is equipped, it gets +1/+1" (Leonin Lightbringer).
        (Some(("~", "equipped" | "enchanted")), Some(tail)) => {
            attached_it = format!("~ {tail}");
            attached_it.as_str()
        }
        (Some((who @ ("equipped creature" | "enchanted creature"), _)), Some(tail)) => {
            // "it gets an additional +1/+0" (Silver-Inlaid Dagger): on top
            // of the unconditional bonus, a separate static.
            attached_it = format!("{who} {}", tail.replacen("gets an additional ", "gets ", 1));
            attached_it.as_str()
        }
        _ => body,
    };
    let Some(Ability::Static(mut s)) = static_line(body) else {
        return None;
    };
    if s.condition.is_some() {
        return None;
    }
    s.condition = Some(condition);
    Some(Ability::Static(s))
}

/// "untap all artifacts you control during each other player's untap step",
/// "untap ~ during each other player's untap step" (CR 502.3). Out of
/// [`static_line`] to keep its stack frame small.
#[inline(never)]
fn untap_during_others(l: &str) -> Option<Ability> {
    let what = l
        .strip_prefix("untap ")?
        .strip_suffix(" during each other player's untap step")?;
    let f = if what == "~" {
        ObjectFilter {
            this: true,
            ..ObjectFilter::default()
        }
    } else {
        let mut c = Cur::new(what.strip_prefix("all ")?);
        let (f, true) = filter(&mut c)? else {
            return None;
        };
        if !c.done() || f.controller != PlayerRel::You {
            return None;
        }
        f
    };
    Some(Ability::Static(StaticAbility {
        effect: StaticEffect::Rule(RuleMod::UntapDuringOthersUntap(f)),
        condition: None,
    }))
}

/// "if a triggered ability of a [permanent] you control triggers, that
/// ability triggers an additional time" (CR 603.2d). Out of
/// [`static_line`] to keep its stack frame small.
#[inline(never)]
fn triggers_additional_time(l: &str) -> Option<Ability> {
    let rest = l.strip_prefix("if a triggered ability of ")?;
    let rest = rest
        .strip_suffix(" triggers, that ability triggers an additional time")
        .or_else(|| rest.strip_suffix(" triggers, it triggers an additional time"))?;
    let mut c = Cur::new(rest);
    let another = c.lit("another ");
    if !another && !(c.lit("a ") || c.lit("an ")) {
        return None;
    }
    let (mut f, false) = filter(&mut c)? else {
        return None;
    };
    if !c.done() || f.controller != PlayerRel::You {
        return None;
    }
    f.other |= another;
    Some(Ability::Static(StaticAbility {
        effect: StaticEffect::Rule(RuleMod::TriggersAdditionalTime(f)),
        condition: None,
    }))
}

/// "if [an artifact or creature] entering causes a triggered ability of [a
/// permanent you control] to trigger, that ability triggers an additional
/// time" (CR 603.2d). Out of [`static_line`] to keep its stack frame small.
#[inline(never)]
fn caused_triggers_additional_time(l: &str) -> Option<Ability> {
    use crate::ir::TriggerCause;
    let rest = l
        .strip_prefix("if ")?
        .strip_suffix(" to trigger, that ability triggers an additional time")?;
    let (event, source) = rest.split_once(" causes a triggered ability of ")?;
    let (kind, subject) = if let Some(s) = event
        .strip_suffix(" entering the battlefield")
        .or_else(|| event.strip_suffix(" entering"))
    {
        (0, s)
    } else if let Some(s) = event.strip_suffix(" dying") {
        (1, s)
    } else {
        (2, event.strip_suffix(" attacking")?)
    };
    let one = |s: &str| -> Option<ObjectFilter> {
        let mut c = Cur::new(s);
        if !(c.lit("a ") || c.lit("an ")) {
            return None;
        }
        let (f, false) = filter(&mut c)? else {
            return None;
        };
        c.done().then_some(f)
    };
    let subject = one(subject)?;
    let source = one(source)?;
    if source.controller != PlayerRel::You {
        return None;
    }
    let cause = match kind {
        0 => TriggerCause::Entering(subject),
        1 => TriggerCause::Dying(subject),
        _ => TriggerCause::Attacking(subject),
    };
    Some(Ability::Static(StaticAbility {
        effect: StaticEffect::Rule(RuleMod::CausedTriggersAdditionalTime { cause, source }),
        condition: None,
    }))
}

/// "as long as your devotion to white and black is less than seven, ~ isn't
/// a creature" (the Theros gods; CR 700.5, 613.1d). Out of [`static_line`]
/// to keep its stack frame small.
#[inline(never)]
fn devotion_not_creature(l: &str) -> Option<Ability> {
    let rest = l
        .strip_prefix("as long as your devotion to ")?
        .strip_suffix(", ~ isn't a creature")?;
    let (colors, n) = rest.split_once(" is less than ")?;
    let mut letters = String::new();
    for w in colors.split(" and ") {
        let (_, letter) = COLORS.iter().find(|(word, _)| *word == w)?;
        letters.push_str(letter);
    }
    let n = Cur::new(n).number()?;
    Some(Ability::Static(StaticAbility {
        effect: StaticEffect::RemoveTypes {
            affected: ObjectFilter {
                this: true,
                ..ObjectFilter::default()
            },
            types: vec!["creature".into()],
        },
        condition: Some(Condition::Not(Box::new(Condition::AtLeast(
            Quantity::Expr(QuantityExpr::Devotion(letters)),
            Quantity::Fixed(n),
        )))),
    }))
}

/// "If you control two or more other lands, ~ enters tapped" (Hall of Storm
/// Giants): the "unless" condition's opposite. Out of [`static_line`] to keep
/// its (recursive) stack frame small.
#[inline(never)]
fn enters_tapped_if(l: &str) -> Option<Ability> {
    let rest = l
        .strip_prefix("if ")
        .and_then(|r| r.strip_suffix(", ~ enters tapped"))?;
    let Some(Condition::Not(cond)) = unless_condition(rest) else {
        return None;
    };
    if !matches!(
        *cond,
        Condition::AtLeast(Quantity::Expr(QuantityExpr::Count(_)), _)
    ) {
        return None;
    }
    Some(Ability::Replacement(ReplacementAbility {
        event: ReplaceEvent::WouldEnter(ObjectFilter {
            this: true,
            ..ObjectFilter::default()
        }),
        instead: Effect::EntersTapped,
        condition: Some(*cond),
    }))
}

/// "~ deals that much damage to each other opponent": each opponent but the
/// triggering player, in APNAP order (CR 101.4).
pub(crate) fn damage_each_other_opponent() -> Effect {
    Effect::ForEachPlayer {
        players: PlayerRel::Opponent,
        effect: Box::new(Effect::If {
            condition: Condition::PlayersDiffer(PlayerRef::Each, PlayerRef::Triggering),
            then: Box::new(Effect::DealDamage {
                to: Recipient::Player(PlayerRef::Each),
                amount: Quantity::Expr(QuantityExpr::TriggeringAmount),
            }),
            otherwise: None,
        }),
    }
}

/// The condition under which "enters tapped unless [text]" applies: when
/// [text] is false.
fn unless_condition(text: &str) -> Option<Condition> {
    let count = |f: ObjectFilter| Quantity::Expr(QuantityExpr::Count(f));
    // "a player has 13 or less life" (Abandoned Campground).
    if let Some(n) = text
        .strip_prefix("a player has ")
        .and_then(|r| r.strip_suffix(" or less life"))
        .and_then(|n| Cur::new(n).number())
    {
        return Some(Condition::Not(Box::new(Condition::AnyPlayerLifeAtMost(n))));
    }
    if text == "you have two or more opponents" {
        return Some(Condition::Not(Box::new(Condition::AtLeast(
            Quantity::Expr(QuantityExpr::Opponents),
            Quantity::Fixed(2),
        ))));
    }
    let (mut c, controller) = if let Some(r) = text.strip_prefix("you control ") {
        (Cur::new(r), PlayerRel::You)
    } else {
        (
            Cur::new(text.strip_prefix("your opponents control ")?),
            PlayerRel::Opponent,
        )
    };
    let n = c.number()?;
    let fewer = c.lit(" or fewer");
    let more = !fewer && c.lit(" or more");
    c.lit(" ");
    let (mut f, plural) = filter(&mut c)?;
    // "Plains" is its own plural (Idyllic Grange).
    let plains = f.subtypes == ["Plains"];
    if !c.done()
        || f.controller != PlayerRel::Any
        || (plural != (n != 1 || more || fewer) && !plains)
    {
        return None;
    }
    f.controller = controller;
    let at_least = |k: i64| Condition::AtLeast(count(f.clone()), Quantity::Fixed(k));
    Some(if fewer {
        // Tapped when more than n.
        at_least(n + 1)
    } else {
        Condition::Not(Box::new(at_least(n)))
    })
}

/// "flying", "flying and vigilance", "flying, first strike, and lifelink".
fn keyword_list(c: &mut Cur) -> Option<Vec<Keyword>> {
    let mut out = vec![keyword(c)?];
    loop {
        // "protection from white and from black" (CR 702.16a).
        if matches!(out.last(), Some(Keyword::Protection(_))) {
            let mut probe = *c;
            if (probe.lit(", and from ") || probe.lit(" and from ") || probe.lit(", from "))
                && let Some(i) = COLORS.iter().position(|(w, _)| probe.word(w))
            {
                out.push(Keyword::Protection(ObjectFilter {
                    color: Some(COLORS[i].1.into()),
                    ..ObjectFilter::default()
                }));
                *c = probe;
                continue;
            }
        }
        let mut probe = *c;
        if (probe.lit(", and ") || probe.lit(" and ") || probe.lit(", "))
            && let Some(k) = keyword(&mut probe)
        {
            out.push(k);
            *c = probe;
        } else {
            break;
        }
    }
    Some(out)
}

/// "artifacts and lands", "creatures and nonbasic lands your opponents
/// control": plural filters joined by "and", one controller for all.
fn plural_group(text: &str) -> Option<ObjectFilter> {
    // "artifacts, creatures, and lands your opponents control" (Frozen Aether).
    let text = text.replace(", and ", " and ").replace(", ", " and ");
    let parts: Vec<&str> = text.split(" and ").collect();
    let mut filters = Vec::new();
    for p in &parts {
        let mut c = Cur::new(p);
        let (f, true) = filter(&mut c)? else {
            return None;
        };
        if !c.done() {
            return None;
        }
        filters.push(f);
    }
    let controller = filters.last()?.controller;
    if filters[..filters.len() - 1]
        .iter()
        .any(|f| f.controller != PlayerRel::Any)
    {
        return None;
    }
    if filters.len() == 1 {
        return filters.pop();
    }
    for f in &mut filters {
        f.controller = PlayerRel::Any;
    }
    Some(ObjectFilter {
        any_of: filters,
        controller,
        ..ObjectFilter::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs a test on a 64 MB thread: the recursive-descent parser's debug
    /// frames outgrow the 2 MB test threads on deep lines (release frames are
    /// far smaller; the library parses on a big-stack thread too).
    fn big(f: fn()) {
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(f)
            .expect("spawn")
            .join()
            .expect("test thread");
    }

    fn one(text: &str, name: &str, spell: bool) -> ParsedFace {
        let p = parse_face(text, name, spell);
        assert!(p.complete(), "{text:?} → {:?}", p.lines);
        p
    }

    /// A token's name is the printed text (CR 111.4), even when it contains
    /// the card's own name or a lowercase word.
    #[test]
    fn token_names_as_printed() {
        big(|| {
            // The same list as `creature_type_filters`: the type list is global.
            set_creature_types(["Goblin", "Elf", "Vampire", "Wizard", "Kobold"].map(String::from));
            let p = one(
                "{T}: Add {C}.\n{1}{R}, {T}: Create a 0/1 red Kobold creature token named Kobolds of Kher Keep.",
                "Kher Keep",
                false,
            );
            let json = serde_json::to_string(&p.abilities).unwrap_or_default();
            assert!(json.contains(r#""name":"Kobolds of Kher Keep""#), "{json}");
        });
    }

    #[test]
    fn other_in_a_targeted_spell_excludes_the_target() {
        // CR 608.2c: "each other creature" after "target creature" means
        // other than that target (Phalanx Tactics).
        let p = one(
            "Target creature you control gets +2/+1 until end of turn. Each other creature you control gets +1/+1 until end of turn.",
            "Phalanx Tactics",
            true,
        );
        let Ability::Spell(s) = &p.abilities[0] else {
            panic!("no spell ability");
        };
        let json = serde_json::to_string(&s.effect).expect("effect serializes");
        assert!(json.contains(r#""not_target":0"#) && !json.contains(r#""other":true"#));
    }

    #[test]
    fn attacks_and_isnt_blocked_and_frenzy() {
        // CR 509.3g, 702.68a.
        let p = one(
            "Whenever Crypt Cobra attacks and isn't blocked, defending player gets a poison counter.",
            "Crypt Cobra",
            true,
        );
        let Some(Ability::Triggered(t)) = p.abilities.first() else {
            panic!("{p:?}");
        };
        assert!(matches!(&t.trigger, Trigger::AttacksUnblocked(f) if f.this));
        assert_eq!(
            t.effect,
            Effect::GetPoison {
                who: PlayerRef::Defending,
                count: Quantity::Fixed(1),
            }
        );
        let p = one("Frenzy 2", "Frenzy Sliver", true);
        assert!(p.abilities.contains(&Ability::Keyword(Keyword::Frenzy(2))));
    }

    #[test]
    fn self_deals_damage_to_a_player() {
        // CR 120.1: any damage, combat or not.
        let p = one(
            "Whenever Abyssal Specter deals damage to a player, that player discards a card.",
            "Abyssal Specter",
            true,
        );
        let Some(Ability::Triggered(t)) = p.abilities.first() else {
            panic!("{p:?}");
        };
        assert!(matches!(
            &t.trigger,
            Trigger::CombatDamageToPlayer {
                any_damage: true,
                one_or_more: false,
                to: PlayerRel::Any,
                what,
            } if what.this
        ));
    }

    #[test]
    fn would_die_exile_instead_and_land_types() {
        // CR 700.4, 614.1a: dying is from the battlefield only.
        let p = one(
            "If Possessed Skaab would die, exile it instead.",
            "Possessed Skaab",
            true,
        );
        let Some(Ability::Replacement(r)) = p.abilities.first() else {
            panic!("{p:?}");
        };
        assert!(matches!(&r.event, ReplaceEvent::WouldGoToGraveyard(f)
            if f.this && f.zone == Some(ZoneName::Battlefield)));
        // CR 305.7.
        let p = one(
            "Enchant land\nEnchanted land is an Island.",
            "Spreading Seas",
            true,
        );
        assert!(p.abilities.iter().any(|a| matches!(a, Ability::Static(s)
            if matches!(&s.effect, StaticEffect::LandType { affected, land_type, replace: true }
                if affected.attached && land_type == "Island"))));
        let p = one(
            "Each land is a Swamp in addition to its other land types.",
            "Urborg, Tomb of Yawgmoth",
            false,
        );
        assert!(p.abilities.iter().any(|a| matches!(a, Ability::Static(s)
            if matches!(&s.effect, StaticEffect::LandType { replace: false, land_type, .. }
                if land_type == "Swamp"))));
    }

    #[test]
    fn multicolored_and_spirit_or_arcane_spells() {
        // CR 105.2b.
        let p = one(
            "Whenever you cast a multicolored spell, draw a card.",
            "Tome of the Guildpact",
            false,
        );
        assert!(matches!(p.abilities.first(), Some(Ability::Triggered(t))
            if matches!(&t.trigger, Trigger::Cast { spell, .. } if spell.multicolored)));
        // CR 205.3k, 205.3m: either subtype.
        let p = one(
            "Whenever you cast a Spirit or Arcane spell, this creature gets +1/+1 until end of turn.",
            "Kami of the Hunt",
            true,
        );
        assert!(matches!(p.abilities.first(), Some(Ability::Triggered(t))
            if matches!(&t.trigger, Trigger::Cast { spell, .. }
                if spell.subtypes == ["Spirit", "Arcane"])));
    }

    #[test]
    fn provoke_and_increment_keywords() {
        // CR 702.39a, 702.191a.
        let p = one("Provoke", "Goblin Grappler", false);
        assert!(p.abilities.contains(&Ability::Keyword(Keyword::Provoke)));
        let p = one("Increment", "Cuboid Colony", false);
        assert!(p.abilities.contains(&Ability::Keyword(Keyword::Increment)));
        // Provoke's meaning, as the engine expands it.
        let p = one(
            "Whenever Bob attacks, you may have target creature defending player controls block Bob this combat if able. If you do, untap that creature.",
            "Bob",
            false,
        );
        let Some(Ability::Triggered(t)) = p.abilities.first() else {
            panic!("{:?}", p.abilities)
        };
        assert!(matches!(&t.effect, Effect::IfDoes { action, then, .. }
            if matches!(&**action, Effect::BlocksThisCombatIfAble { .. })
                && matches!(&**then, Effect::Untap(_))));
    }

    #[test]
    fn remove_from_combat_and_unless_mana_spent() {
        // CR 506.4.
        let p = one(
            "Whenever Bob becomes blocked, you may untap it and remove it from combat.",
            "Bob",
            false,
        );
        let Some(Ability::Triggered(t)) = p.abilities.first() else {
            panic!("{:?}", p.abilities)
        };
        assert!(
            matches!(&t.effect, Effect::May(e) if matches!(&**e, Effect::Seq(v)
            if matches!(v.as_slice(), [Effect::Untap(_), Effect::RemoveFromCombat(_)])))
        );
        // CR 601.2h, 400.7d.
        let p = one(
            "When Bob enters, sacrifice it unless {G} was spent to cast it.",
            "Bob",
            false,
        );
        let Some(Ability::Triggered(t)) = p.abilities.first() else {
            panic!("{:?}", p.abilities)
        };
        assert!(matches!(
            &t.effect,
            Effect::If {
                condition: Condition::Not(_),
                ..
            }
        ));
    }

    #[test]
    fn undaunted_and_dethrone_keywords() {
        // CR 702.125a, 702.105a.
        let p = one(
            "Undaunted
Destroy all creatures.",
            "Sublime Exhalation",
            true,
        );
        assert!(p.abilities.contains(&Ability::Keyword(Keyword::Undaunted)));
        let p = one(
            "First strike
Dethrone",
            "Grenzo's Cutthroat",
            false,
        );
        assert!(p.abilities.contains(&Ability::Keyword(Keyword::Dethrone)));
    }

    #[test]
    fn spectacle_and_opponent_lost_life() {
        // CR 702.137a.
        let p = one("Spectacle {R}", "Skewer the Critics", true);
        assert!(p.complete(), "{:?}", p.lines);
        // CR 119.3.
        let p = one(
            "When Arrogant Outlaw enters, if an opponent lost life this turn, each opponent loses 2 life and you gain 2 life.",
            "Arrogant Outlaw",
            false,
        );
        assert!(p.complete(), "{:?}", p.lines);
    }

    #[test]
    fn random_discard_costs_and_unless_discard() {
        // CR 701.9b.
        let p = one(
            "{2}, Discard a card at random: Ogre Shaman deals 2 damage to any target.",
            "Ogre Shaman",
            false,
        );
        assert!(p.complete(), "{:?}", p.lines);
        let json = serde_json::to_string(&p.abilities).expect("abilities serialize");
        assert!(json.contains("random"), "{json}");
        // CR 118.12.
        let p = one(
            "At the beginning of your upkeep, sacrifice Masticore unless you discard a card.",
            "Masticore",
            false,
        );
        assert!(p.complete(), "{:?}", p.lines);
    }

    #[test]
    fn auras_attacks_or_blocks_and_oxford_groups() {
        // CR 303.4.
        let p = one(
            "Graceblade Artisan gets +2/+2 for each Aura attached to it.",
            "Graceblade Artisan",
            false,
        );
        assert!(p.complete(), "{:?}", p.lines);
        // "its controller" is the enchanted creature's (CR 508.3a).
        let p = one(
            "Whenever enchanted creature attacks or blocks, its controller loses 3 life.",
            "Contaminated Bond",
            false,
        );
        let json = serde_json::to_string(&p.abilities).expect("abilities serialize");
        assert!(json.contains("triggering"), "{json}");
        // CR 614.1c.
        let p = one(
            "Artifacts, creatures, and lands your opponents control enter tapped.",
            "Frozen Aether",
            false,
        );
        assert!(p.complete(), "{:?}", p.lines);
        let p = one(
            "When Yarok's Wavecrasher enters, return another creature you control to its owner's hand.",
            "Yarok's Wavecrasher",
            false,
        );
        assert!(p.complete(), "{:?}", p.lines);
        // CR 105.2c.
        let p = one(
            "{2}: Raging Spirit becomes colorless until end of turn.",
            "Raging Spirit",
            false,
        );
        assert!(p.complete(), "{:?}", p.lines);
    }

    #[test]
    fn emerge_or_if_and_creature_type_of_your_choice() {
        // CR 702.119a.
        let p = one("Emerge {5}{U}", "Wretched Gryff", true);
        assert!(p.complete(), "{:?}", p.lines);
        // CR 602.5b.
        let p = one(
            "{T}: Add {G} or {W}. Activate only if Gathering Place entered this turn or if you control a basic land.",
            "Gathering Place",
            false,
        );
        assert!(p.complete(), "{:?}", p.lines);
        // CR 205.1b.
        let p = one(
            "{1}: Mistform Stalker becomes the creature type of your choice until end of turn.",
            "Mistform Stalker",
            true,
        );
        assert!(p.complete(), "{:?}", p.lines);
    }

    #[test]
    fn morbid_counter_exile_and_attacks_if_able() {
        // Morbid (CR 700.4).
        let p = one(
            "When Hollowhenge Scavenger enters, if a creature died this turn, you gain 5 life.",
            "Hollowhenge Scavenger",
            true,
        );
        assert!(p.complete(), "{:?}", p.lines);
        let p = one(
            "Grizzly Ghoul enters with a +1/+1 counter on it for each creature that died this turn.",
            "Grizzly Ghoul",
            true,
        );
        assert!(p.complete(), "{:?}", p.lines);
        // CR 701.6a, 614.1a.
        let p = one(
            "Counter target spell. If that spell is countered this way, exile it instead of putting it into its owner's graveyard.",
            "Dissipate",
            true,
        );
        assert!(p.complete(), "{:?}", p.lines);
        // CR 508.1d.
        let p = one(
            "Target creature attacks this turn if able.\nDraw a card.",
            "Boiling Blood",
            true,
        );
        assert!(p.complete(), "{:?}", p.lines);
    }

    #[test]
    fn cant_block_creatures_with_power() {
        // CR 509.1b.
        let p = one(
            "This creature can't block creatures with power 2 or greater.",
            "Ironclaw Orcs",
            true,
        );
        assert!(matches!(p.abilities.first(), Some(Ability::Static(s))
            if s.effect == StaticEffect::Rule(RuleMod::CantBlockPowerAtLeast(2))));
    }

    #[test]
    fn costs_less_after_another_spell() {
        // CR 601.2f.
        let p = one(
            "This spell costs {3} less to cast if you've cast another spell this turn.",
            "Gigastorm Titan",
            false,
        );
        assert!(p.complete(), "{:?}", p.lines);
    }

    #[test]
    fn replicate_keyword() {
        // CR 702.56a.
        let p = one("Replicate {1}{U}\nDraw a card.", "Train of Thought", true);
        assert!(
            p.abilities
                .iter()
                .any(|a| matches!(a, Ability::Keyword(Keyword::Replicate(c)) if c.len() == 1))
        );
    }

    #[test]
    fn conspire_keyword() {
        // CR 702.78a.
        let p = one(
            "Burn Trail deals 3 damage to any target.\nConspire",
            "Burn Trail",
            true,
        );
        assert!(p.abilities.contains(&Ability::Keyword(Keyword::Conspire)));
    }

    #[test]
    fn cant_block_this_creature_this_turn() {
        // CR 509.1b: a blocking restriction for one attacker.
        let p = one(
            "{R}: Target creature can't block Spin Engine this turn.",
            "Spin Engine",
            false,
        );
        assert!(matches!(
            &p.abilities[0],
            Ability::Activated(a) if a.effect == Effect::CantBlockThisTurn {
                blockers: ObjectSet::One(ObjectRef::Target(0)),
                attacker: ObjectRef::This,
            }
        ));
        // CR 509.1c: a blocking requirement for one attacker.
        let p = one(
            "{1}{G}: Target creature blocks Trumpeting Armodon this turn if able.",
            "Trumpeting Armodon",
            false,
        );
        assert!(matches!(
            &p.abilities[0],
            Ability::Activated(a) if a.effect == Effect::BlocksThisTurnIfAble {
                blockers: ObjectSet::One(ObjectRef::Target(0)),
                attacker: ObjectRef::This,
            }
        ));
    }

    #[test]
    fn dealt_damage_this_turn_and_that_much_damage() {
        // CR 120.1: any source dealt it damage this turn.
        let p = one(
            "Destroy target creature that was dealt damage this turn.",
            "Fatal Blow",
            true,
        );
        assert!(matches!(
            &p.abilities[0],
            Ability::Spell(s) if matches!(&s.targets[0].what, TargetKind::Object(f) if f.dealt_damage_this_turn)
        ));
        // CR 120.3: the triggering amount, dealt by the damaged creature.
        let p = one(
            "Whenever this creature is dealt damage, it deals that much damage to you.",
            "Jackal Pup",
            false,
        );
        assert!(matches!(
            &p.abilities[0],
            Ability::Triggered(t) if t.effect == Effect::DealDamage {
                to: Recipient::Player(PlayerRef::You),
                amount: Quantity::Expr(QuantityExpr::TriggeringAmount),
            }
        ));
    }

    #[test]
    fn dying_creature_moves_follow_the_card() {
        // CR 400.7: the card the creature became in the graveyard.
        let became = || ObjectSet::One(ObjectRef::Remembered("became".into()));
        let p = one(
            "Whenever a creature you control dies, put it on the bottom of its owner's library.",
            "The Cauldron of Eternity",
            false,
        );
        assert!(matches!(
            &p.abilities[0],
            Ability::Triggered(t) if t.effect == Effect::Move { what: became(), to: Destination::BottomOfLibrary, under_owners: false }
        ));
        let p = one(
            "When enchanted creature dies, return that card to the battlefield under your control.",
            "False Demise",
            false,
        );
        assert!(matches!(
            &p.abilities[0],
            Ability::Triggered(t) if matches!(&t.trigger, Trigger::Dies(f) if f.attached)
                && t.effect == Effect::Move { what: became(), to: Destination::Battlefield, under_owners: false }
        ));
    }

    #[test]
    fn cycle_or_discard_and_wheel_of_hand() {
        // CR 702.29a: cycling discards, so it's the discard trigger.
        let p = one(
            "Whenever you cycle or discard a card, Hekma Sentinels gets +1/+1 until end of turn.",
            "Hekma Sentinels",
            false,
        );
        assert!(matches!(
            &p.abilities[0],
            Ability::Triggered(t) if t.trigger == Trigger::Discards { by: PlayerRel::You }
        ));
        let p = one(
            "Discard all the cards in your hand, then draw that many cards.",
            "Tolarian Winds",
            true,
        );
        assert!(matches!(&p.abilities[0], Ability::Spell(s) if s.effect == winds()));
    }

    #[test]
    fn graveyard_shuffles_and_from_anywhere_triggers() {
        // CR 701.24a: the whole graveyard, then a shuffle.
        let p = one(
            "Target player shuffles their graveyard into their library.",
            "Reminisce",
            true,
        );
        assert!(matches!(
            &p.abilities[0],
            Ability::Spell(s) if s.effect == crate::ir::shuffle_graveyard_into_library(PlayerRef::Target(0))
        ));
        // CR 113.6k: the Eldrazi titans' trigger works from the graveyard.
        let p = one(
            "When Kozilek is put into a graveyard from anywhere, its owner shuffles their graveyard into their library.",
            "Kozilek",
            false,
        );
        assert!(matches!(
            &p.abilities[0],
            Ability::Triggered(t) if matches!(&t.trigger, Trigger::PutIntoGraveyardFromAnywhere(f) if f.this)
                && t.effect == crate::ir::shuffle_graveyard_into_library(PlayerRef::OwnerOf(ObjectRef::This))
        ));
        let p = one(
            "When Dread is put into a graveyard from anywhere, shuffle it into its owner's library.",
            "Dread",
            false,
        );
        assert!(matches!(
            &p.abilities[0],
            Ability::Triggered(t) if t.effect == crate::ir::shuffle_this_into_library()
        ));
    }

    #[test]
    fn activation_locks_and_split_land_search() {
        // CR 602.5: Damping Matrix excepts mana abilities (CR 605).
        let p = one(
            "Activated abilities of artifacts and creatures can't be activated unless they're mana abilities.",
            "Damping Matrix",
            false,
        );
        assert!(matches!(
            &p.abilities[0],
            Ability::Static(StaticAbility {
                effect: StaticEffect::CantActivate {
                    who: PlayerRel::Any,
                    except_mana: true,
                    ..
                },
                ..
            })
        ));
        // CR 701.23a: one onto the battlefield tapped, the other to hand.
        let p = one(
            "Search your library for up to two basic land cards, reveal those cards, put one onto the battlefield tapped and the other into your hand, then shuffle.",
            "Flare of Cultivation",
            true,
        );
        let json = serde_json::to_string(&p.abilities).expect("abilities serialize");
        assert!(json.contains(r#""rest_to":"hand""#), "{json}");
    }

    #[test]
    fn blocked_by_attached_damage_and_owner_library_bottom() {
        // CR 509.3d: once for each creature blocking it.
        let p = one(
            "Whenever Pygmy Troll becomes blocked by a creature, Pygmy Troll gets +1/+1 until end of turn.",
            "Pygmy Troll",
            false,
        );
        assert!(matches!(
            &p.abilities[0],
            Ability::Triggered(t) if matches!(&t.trigger, Trigger::BecomesBlockedBy(f) if f.types == ["creature"])
        ));
        // An Aura's "enchanted creature deals damage" (Spirit Link).
        let p = one(
            "Whenever enchanted creature deals damage, you gain that much life.",
            "Spirit Link",
            false,
        );
        assert!(matches!(
            &p.abilities[0],
            Ability::Triggered(t) if matches!(&t.trigger, Trigger::DealsDamage(f) if f.attached)
        ));
        // CR 400.3: any graveyard's card goes to its owner's library; and
        // "target creature's owner puts it …" reads as "the owner of …".
        for (text, name) in [
            (
                "{T}: Put target card from a graveyard on the bottom of its owner's library.",
                "Junktroller",
            ),
            (
                "Target creature's owner puts it on their choice of the top or bottom of their library.",
                "Misleading Motes",
            ),
        ] {
            one(text, name, name == "Misleading Motes");
        }
    }

    #[test]
    fn self_damage_and_shuffle_instead_of_graveyard() {
        // "target creature deals damage to itself equal to its power".
        let p = one(
            "Target creature deals damage to itself equal to its power.",
            "Repentance",
            true,
        );
        assert!(matches!(
            &p.abilities[0],
            Ability::Spell(s) if matches!(&s.effect, Effect::DealDamageFrom {
                from: ObjectRef::Target(0),
                to: Recipient::Target(0),
                ..
            })
        ));
        // CR 614.1a: a self replacement of the graveyard move.
        let p = one(
            "If Darksteel Colossus would be put into a graveyard from anywhere, reveal Darksteel Colossus and shuffle it into its owner's library instead.",
            "Darksteel Colossus",
            false,
        );
        assert!(matches!(
            &p.abilities[0],
            Ability::Replacement(r) if r.instead == crate::ir::shuffle_into_library_instead()
        ));
    }

    #[test]
    fn blocking_targets_and_each_get_pumps() {
        // CR 509.1g: "target blocking creature" is a combat-state filter.
        let p = one(
            "Target blocking creature gets +7/+7 until end of turn.",
            "Righteousness",
            true,
        );
        let json = serde_json::to_string(&p.abilities).expect("abilities serialize");
        assert!(json.contains(r#""blocking":true"#), "{json}");
        // CR 115.1: "up to two target creatures each get +2/+0".
        let p = one(
            "Up to two target creatures each get +2/+0 until end of turn.",
            "Nahiri's Stoneblades",
            true,
        );
        let json = serde_json::to_string(&p.abilities).expect("abilities serialize");
        assert!(json.contains(r#""up_to":2"#), "{json}");
    }

    #[test]
    fn pump_and_cant_block_and_power_from_graveyard() {
        // "gets +2/+2 and can't block": the pump and a granted restriction.
        let p = one(
            "Enchanted creature gets +2/+2 and can't block.",
            "Maniacal Rage",
            false,
        );
        assert!(matches!(
            &p.abilities[0],
            Ability::Static(StaticAbility { effect: StaticEffect::Multi(v), .. })
                if matches!(v.as_slice(), [StaticEffect::Pump { .. }, StaticEffect::Grant { keyword: Keyword::CantBlock, .. }])
        ));
        // CR 604.3: "instant and sorcery cards in your graveyard" counts
        // either type there.
        let p = one(
            "Enigma Drake's power is equal to the number of instant and sorcery cards in your graveyard.",
            "Enigma Drake",
            false,
        );
        let json = serde_json::to_string(&p.abilities).expect("abilities serialize");
        assert!(
            json.contains(r#""zone":"graveyard""#) && json.contains("sorcery"),
            "{json}"
        );
    }

    #[test]
    fn pump_per_amounts_attachments_and_toughness_bounds() {
        // CR 613.4c: "-4/-4 for each card in your hand" keeps its amount and
        // counts the hand.
        let p = one(
            "Dread Slag gets -4/-4 for each card in your hand.",
            "Dread Slag",
            false,
        );
        let json = serde_json::to_string(&p.abilities).expect("abilities serialize");
        assert!(
            json.contains(r#""each":[-4,-4]"#) && json.contains(r#""zone":"hand""#),
            "{json}"
        );
        // "+1/+1 for each Equipment attached to it": the source's attachments.
        let p = one(
            "Myr Adapter gets +1/+1 for each Equipment attached to it.",
            "Myr Adapter",
            false,
        );
        let json = serde_json::to_string(&p.abilities).expect("abilities serialize");
        assert!(
            json.contains(r#""attached_to_this":true"#) && !json.contains(r#""each""#),
            "{json}"
        );
        // On an Equipment, "it" is the equipped creature: not supported.
        let p = parse_face_checked(
            "Equipped creature gets +1/+0 for each Equipment attached to it.",
            "Golem-Skin Gauntlets",
            false,
        );
        assert!(!p.complete());
        // CR 208.1: "with toughness 4 or greater".
        let p = one(
            "Destroy target creature with toughness 4 or greater.",
            "Sungold Barrage",
            true,
        );
        let json = serde_json::to_string(&p.abilities).expect("abilities serialize");
        assert!(json.contains(r#""min_toughness":4"#), "{json}");
    }

    #[test]
    fn graveyard_counts_hand_sizes_and_self_prevention() {
        // CR 604.3: "the number of creature cards in your graveyard" counts
        // that zone; "in all graveyards" every player's.
        let p = one(
            "Revenant's power and toughness are each equal to the number of creature cards in your graveyard.",
            "Revenant",
            false,
        );
        let json = serde_json::to_string(&p.abilities).expect("abilities serialize");
        assert!(json.contains(r#""zone":"graveyard""#) && json.contains(r#""owner":"you""#));
        let p = one(
            "Terravore's power and toughness are each equal to the number of land cards in all graveyards.",
            "Terravore",
            false,
        );
        let json = serde_json::to_string(&p.abilities).expect("abilities serialize");
        assert!(json.contains(r#""zone":"graveyard""#) && !json.contains(r#""owner":"you""#));
        // "that player's hand": the player targeted.
        let p = one(
            "Sudden Impact deals damage to target player equal to the number of cards in that player's hand.",
            "Sudden Impact",
            true,
        );
        let json = serde_json::to_string(&p.abilities).expect("abilities serialize");
        assert!(json.contains(r#""cards_in_hand":{"target":0}"#), "{json}");
        // CR 615.1a: prevention on the permanent itself, combat or all.
        let p = one(
            "Prevent all combat damage that would be dealt to Everdawn Champion.",
            "Everdawn Champion",
            false,
        );
        assert!(matches!(
            &p.abilities[0],
            Ability::Static(s)
                if s.effect == StaticEffect::Rule(RuleMod::PreventAllCombatDamageToThis)
        ));
    }

    #[test]
    fn spells() {
        let p = one(
            "Lightning Bolt deals 3 damage to any target.",
            "Lightning Bolt",
            true,
        );
        assert!(matches!(&p.abilities[0], Ability::Spell(s) if s.targets.len() == 1));
        one(
            "Exile target creature. Its controller gains life equal to its power.",
            "Swords to Plowshares",
            true,
        );
        one(
            "Counter target noncreature spell unless its controller pays {2}.",
            "Spell Pierce",
            true,
        );
        one(
            "Destroy target artifact or enchantment. Its controller gains 4 life.",
            "Nature's Claim",
            true,
        );
        one(
            "Search your library for a card, put it into your hand, then shuffle.",
            "Generic Tutor",
            true,
        );
        one(
            "You draw two cards and lose 2 life.",
            "Night's Whisper",
            true,
        );
        one("Scry 2, then draw a card.", "Preordain", true);
        one("Add {B}{B}{B}.", "Dark Ritual", true);
    }

    /// A trailing "with [keyword]" after a type list limits only the creature
    /// it follows (Shattered Wings): any artifact or enchantment is a legal
    /// target, a creature only with flying.
    #[test]
    fn keyword_limits_only_the_creature() {
        let p = one(
            "Destroy target artifact, enchantment, or creature with flying.",
            "Shattered Wings",
            true,
        );
        let json = serde_json::to_string(&p.abilities).unwrap_or_default();
        assert!(
            json.contains(r#""any_of":[{"types":["artifact","enchantment"]},{"types":["creature"],"with_keyword":["flying"]}]"#),
            "{json}"
        );
        // A lone creature keeps the keyword on the filter itself.
        let p = one("Destroy all creatures with flying.", "Whirlwind", true);
        let json = serde_json::to_string(&p.abilities).unwrap_or_default();
        assert!(
            json.contains(r#""types":["creature"],"with_keyword":["flying"]"#)
                && !json.contains("any_of"),
            "{json}"
        );
    }

    #[test]
    fn descend_is_an_intervening_if() {
        // CR 603.4: "whenever ~ attacks, if there are four or more permanent
        // cards in your graveyard, …" checks the condition as it triggers,
        // so the ability isn't even put on the stack without it.
        let p = one(
            "Descend 4 — Whenever this creature attacks, if there are four or more permanent cards in your graveyard, put a +1/+1 counter on target creature.",
            "Malamet Veteran",
            false,
        );
        let json = serde_json::to_string(&p.abilities).unwrap_or_default();
        assert!(
            json.contains(r#""trigger":{"attacks":{"this":true}},"condition":{"at_least":[{"count":{"types":["artifact","battle","creature","enchantment","land","planeswalker"],"zone":"graveyard","owner":"you"}},4]}"#)
                && !json.contains(r#""if""#),
            "{json}"
        );
    }

    #[test]
    fn that_player_after_owners_hand_is_the_owner() {
        // An enters trigger has no triggering player: "that player" is the
        // owner of the card just returned to hand.
        for (text, name, spell) in [
            (
                "When this creature enters, return target permanent to its owner's hand, then that player discards a card.",
                "Dinrova Horror",
                false,
            ),
            (
                "Return target permanent to its owner's hand. Then that player discards a card.",
                "Recoil",
                true,
            ),
        ] {
            let p = one(text, name, spell);
            let json = serde_json::to_string(&p.abilities).unwrap_or_default();
            assert!(
                json.contains(r#"{"discard":{"who":{"owner_of":{"target":0}}"#),
                "{name}: {json}"
            );
        }
    }

    #[test]
    fn that_spells_mana_value_after_a_creature_target_is_the_cast_spell() {
        // CR 601.2i: "that spell" is the spell whose casting triggered it,
        // not the creature the ability targets.
        let p = one(
            "Whenever you cast a noncreature spell, target creature gets +X/+0 until end of turn, where X is that spell's mana value.",
            "Livaan, Cultist of Tiamat",
            false,
        );
        let json = serde_json::to_string(&p.abilities).unwrap_or_default();
        assert!(json.contains(r#"{"mana_value_of":"triggering"}"#), "{json}");
    }

    #[test]
    fn where_x_is_counted_after_the_clauses_before_it() {
        // CR 608.2h: "draw two cards, then amass Zombies X, where X is the
        // number of cards in your hand" counts the hand after drawing.
        let p = one(
            "Draw two cards, then you gain X life, where X is the number of cards in your hand.",
            "Commence the Endgame",
            true,
        );
        let json = serde_json::to_string(&p.abilities).unwrap_or_default();
        assert!(
            json.contains(r#"{"seq":[{"draw":{"who":"you","amount":2}},{"with_x":"#),
            "{json}"
        );
    }

    #[test]
    fn that_player_after_opponents_target_is_its_controller() {
        // CR 115.1: "target creature an opponent controls ... that player"
        // is that creature's controller, not a triggering player.
        let p = one(
            "When this creature enters, destroy target creature an opponent controls. That player loses 3 life.",
            "Dalek Drone",
            false,
        );
        let json = serde_json::to_string(&p.abilities).unwrap_or_default();
        assert!(
            json.contains(r#"{"lose_life":{"who":{"controller_of":{"target":0}},"amount":3}}"#),
            "{json}"
        );
    }

    #[test]
    fn reflexive_sacrificed_creature_is_handed_over() {
        // CR 603.12: the reflexive ability reads what its event sacrificed.
        let p = one(
            "Sacrifice a creature. When you do, all creatures get -X/-X until end of turn, where X is the sacrificed creature's toughness.",
            "Tip the Scales",
            true,
        );
        let json = serde_json::to_string(&p.abilities).unwrap_or_default();
        assert!(
            json.contains(r#"{"toughness_of":{"remembered":"became"}}"#),
            "{json}"
        );
    }

    #[test]
    fn its_power_after_target_player_is_the_source() {
        // Power is a creature's (CR 208.1): "target player loses life equal
        // to its power" reads the source, not the targeted player.
        let p = one(
            "Whenever this creature attacks, it gets +2/+0 until end of turn.\nWhen this creature dies, target player loses life equal to its power.",
            "Mortis Dogs",
            false,
        );
        let json = serde_json::to_string(&p.abilities).unwrap_or_default();
        assert!(
            json.contains(r#"{"power_of":"this"}"#) && !json.contains(r#""power_of":{"target""#),
            "{json}"
        );
    }

    #[test]
    fn permanents() {
        big(permanents_body);
    }

    fn permanents_body() {
        one("{T}: Add {C}{C}.", "Sol Ring", false);
        one(
            "{T}: Add one mana of any color in your commander's color identity.",
            "Arcane Signet",
            false,
        );
        one(
            "{T}, Sacrifice this artifact: Add one mana of any color.",
            "Lotus Petal",
            false,
        );
        one(
            "Flying\n{T}: Add one mana of any color.",
            "Birds of Paradise",
            false,
        );
        one(
            "When this creature enters, draw a card.",
            "Elvish Visionary",
            false,
        );
        one(
            "This land enters tapped.\n{T}: Add {U} or {B}.",
            "Dimir Guildgate",
            false,
        );
        one("Creatures you control get +1/+1.", "Glorious Anthem", false);
        one(
            "Whenever an opponent casts a noncreature spell, you may draw a card.",
            "X",
            false,
        );
    }

    #[test]
    fn keyword_and_modal_templates() {
        one(
            "Enchant creature
Enchanted creature gets +2/+2.",
            "X",
            false,
        );
        one(
            "Equipped creature gets +1/+0.
Equip {2}",
            "X",
            false,
        );
        one(
            "Flying
Cycling {2}",
            "X",
            false,
        );
        one("Prowess", "X", false);
        one("Kicker {1}{R}", "X", false);
        let p = parse_face_checked(
            "Choose one —
• Destroy target artifact.
• Target player draws a card.",
            "X",
            true,
        );
        assert!(p.complete(), "{:?} {:?}", p.lines, p.lint_failures);
    }

    fn checked(text: &str, name: &str, spell: bool) -> ParsedFace {
        let p = parse_face_checked(text, name, spell);
        assert!(
            p.complete(),
            "{text:?} → {:?} {:?}",
            p.lines,
            p.lint_failures
        );
        p
    }

    #[test]
    fn statics_triggers_and_costs_templates() {
        big(statics_triggers_and_costs_templates_body);
    }

    fn statics_triggers_and_costs_templates_body() {
        checked("Crew 3", "X", false);
        checked("This creature can't be blocked.", "X", false);
        checked("This creature attacks each combat if able.", "X", false);
        checked(
            "Equipped creature gets +1/+0 and has haste.\nEquip {1}",
            "X",
            false,
        );
        checked(
            "As this creature enters, choose a creature type.\nCreatures you control of the chosen type get +1/+1.",
            "X",
            false,
        );
        checked(
            "As this artifact enters, choose a color.\n{T}: Add one mana of the chosen color.",
            "X",
            false,
        );
        checked(
            "This creature enters with two +1/+1 counters on it.",
            "X",
            false,
        );
        checked(
            "Instant and sorcery spells you cast cost {1} less to cast.",
            "X",
            false,
        );
        checked(
            "During your turn, this creature has first strike.",
            "X",
            false,
        );
        checked(
            "Landfall — Whenever a land you control enters, add one mana of any color.",
            "X",
            false,
        );
        checked(
            "At the beginning of your upkeep, sacrifice this creature unless you pay {1}.",
            "X",
            false,
        );
        checked(
            "When this creature enters, draw a card, then discard a card.",
            "X",
            false,
        );
        checked(
            "When this creature dies, choose one —\n• Create a Treasure token.\n• You gain 2 life.",
            "X",
            false,
        );
        checked(
            "As an additional cost to cast this spell, sacrifice a creature.\nDraw two cards.",
            "X",
            true,
        );
        checked(
            "Return target creature card from your graveyard to your hand.",
            "X",
            true,
        );
        checked(
            "Flying\nVanishing 3\nWhen this creature enters or leaves the battlefield, you gain 2 life.",
            "X",
            false,
        );
        checked(
            "This land enters tapped. As it enters, choose a color.\n{T}: Add one mana of the chosen color.",
            "X",
            false,
        );
        checked("Blue spells you cast cost {1} less to cast.", "X", false);
        checked(
            "Enchant creature\nWhen this Aura enters, tap enchanted creature.\nEnchanted creature doesn't untap during its controller's untap step.",
            "X",
            false,
        );
    }

    #[test]
    fn timing_restrictions_and_subtype_permanent_cards() {
        // ("a Goblin permanent card" needs the card database's creature
        // types; tests/scenarios-real covers it with Moggcatcher.)
        // A graveyard ability keeps its restriction (CR 602.5b).
        let p = checked(
            "{3}{W}{W}: Return Eternal Dragon from your graveyard to your hand. Activate only during your upkeep.",
            "Eternal Dragon",
            false,
        );
        assert!(matches!(&p.abilities[0], Ability::Activated(a)
            if a.condition == Some(Condition::YourUpkeep)));
        let p = checked(
            "{T}: Target creature gets +2/+2 until end of turn. Activate only during your turn, before attackers are declared.",
            "Stern Marshal",
            false,
        );
        assert!(matches!(&p.abilities[0], Ability::Activated(a)
            if a.condition == Some(Condition::YourTurnBeforeAttackers)));
        // "Cast this spell only during combat" (CR 601.3).
        let p = checked(
            "Cast this spell only during the declare attackers step and only if you've been attacked this step.\nTarget creature gets +2/+2 until end of turn.",
            "Zq Stand",
            true,
        );
        assert!(matches!(&p.abilities[0], Ability::Spell(s)
        if s.cast_condition == Some(Condition::Window {
            window: crate::ir::TurnWindow::DeclareAttackers,
            whose: PlayerRel::Any,
            attacked_you: true,
        })));
    }

    #[test]
    fn lint_caught_misparses_are_fixed() {
        // "another" in a trigger is kept (it doesn't trigger on itself).
        let p = checked(
            "Whenever another creature enters, you gain 1 life.",
            "X",
            false,
        );
        assert!(matches!(&p.abilities[0], Ability::Triggered(t)
            if matches!(&t.trigger, Trigger::Enters(f) if f.other)));
        // "sacrifice three creatures" sacrifices three.
        let p = checked("{2}, Sacrifice three creatures: Draw a card.", "X", false);
        assert!(matches!(&p.abilities[0], Ability::Activated(a)
            if matches!(a.cost.last(), Some(CostPart::Sacrifice(ObjectSet::ChosenFrom { count: Quantity::Fixed(3), .. })))));
        assert!(
            !parse_face_checked("{2}, Sacrifice three creature: Draw a card.", "X", false)
                .complete()
        );
        // "permanent card" excludes instants and sorceries.
        let p = checked(
            "Return target permanent card from your graveyard to your hand.",
            "X",
            true,
        );
        assert!(matches!(&p.abilities[0], Ability::Spell(s)
            if matches!(&s.targets[0].what, TargetKind::Object(f) if f.types.len() == 6)));
        // A target named again is "it".
        checked(
            "Target creature gets +2/+2 until end of turn. Untap it.",
            "X",
            true,
        );
        checked(
            "Target creature gets +1/+1 until end of turn. Another target creature gets -1/-1 until end of turn.",
            "X",
            true,
        );
    }

    #[test]
    fn evasion_and_restriction_templates() {
        checked("Swampwalk", "X", false);
        checked("Fear\nShadow\nHorsemanship\nIntimidate\nSkulk", "X", false);
        checked("This creature can't block.", "X", false);
        checked("This creature can't attack or block.", "X", false);
        checked(
            "This creature can block only creatures with flying.",
            "X",
            false,
        );
        checked(
            "Enchant creature\nEnchanted creature can't attack or block.",
            "X",
            false,
        );
        checked("Target creature can't block this turn.", "X", true);
        checked("Target creature can't be blocked this turn.", "X", true);
    }

    #[test]
    fn surveil_regenerate_exalted_delayed() {
        checked("When this creature enters, surveil 2.", "Test Card", false);
        checked("{B}: Regenerate this creature.", "Test Card", false);
        checked("Exalted", "Test Card", false);
        let p = checked(
            "Draw a card at the beginning of the next turn's upkeep.",
            "Test Card",
            true,
        );
        assert!(
            matches!(&p.abilities[0], Ability::Spell(s) if matches!(s.effect, Effect::Delayed { .. }))
        );
        // "its controller" in a trigger about another object is that object's.
        let p = checked(
            "Whenever a creature an opponent controls dies, its controller loses 2 life.",
            "Test Card",
            false,
        );
        assert!(matches!(&p.abilities[0], Ability::Triggered(t)
            if matches!(&t.effect, Effect::LoseLife { who: PlayerRef::ControllerOf(ObjectRef::Triggering), .. })));
    }

    #[test]
    fn corpus_one_line_templates() {
        big(corpus_one_line_templates_body);
    }

    fn corpus_one_line_templates_body() {
        let n = "Test Card";
        checked(
            "Pay 1 life, Sacrifice another creature: Create a Treasure token.",
            n,
            false,
        );
        checked(
            "Return a Forest you control to its owner's hand: Untap target creature.",
            n,
            false,
        );
        checked("Cycling—Pay 2 life.", n, false);
        checked(
            "Discard a card: You may tap or untap target artifact, creature, or land.",
            n,
            false,
        );
        checked(
            "Draw two cards, then discard two cards. Untap up to three lands.",
            n,
            true,
        );
        checked(
            "Equipped creature gets +1/+0 and has haste and ward {1}.",
            n,
            false,
        );
        checked(
            "Each player can't cast more than one spell each turn.",
            n,
            false,
        );
        checked("Nonbasic lands are Mountains.", n, false);
        checked(
            "Creatures and nonbasic lands your opponents control enter tapped.",
            n,
            false,
        );
        checked(
            "Attacking creatures you control have double strike.",
            n,
            false,
        );
        checked(
            "As long as you have 30 or more life, this creature gets +5/+5 and has flying.",
            n,
            false,
        );
        checked(
            "Look at the top five cards of your library. Put two of them into your hand and the rest on the bottom of your library in any order.",
            n,
            true,
        );
        checked(
            "Discard your hand. Search your library for three cards, put them into your hand, then shuffle.",
            n,
            true,
        );
    }

    #[test]
    fn evoke_energy_attach_shockland() {
        let n = "Test Card";
        checked("Evoke {1}{W}", n, false);
        checked("When this creature enters, you get {E}{E} .", n, false);
        checked(
            "When this Equipment enters, attach it to target creature you control.",
            n,
            false,
        );
        checked(
            "As this land enters, you may pay 2 life. If you don't, it enters tapped.",
            n,
            false,
        );
    }

    #[test]
    fn creature_type_filters() {
        big(creature_type_filters_body);
    }

    fn creature_type_filters_body() {
        set_creature_types(["Goblin", "Elf", "Vampire", "Wizard", "Kobold"].map(String::from));
        let n = "Test Card";
        checked("Sacrifice a Goblin: Add {R}.", n, false);
        checked("Other Elves you control get +1/+1.", n, false);
        let p = checked(
            "When this creature enters, you may return target Vampire or Wizard creature card from your graveyard to the battlefield.",
            n,
            false,
        );
        let _ = p;
    }

    #[test]
    fn plural_card_nouns() {
        let n = "Test Card";
        let p = parse_face_checked(
            "Return up to two target creature cards from your graveyard to your hand.",
            n,
            true,
        );
        assert!(
            p.complete(),
            "{:?} {:?} {:?}",
            p.lines,
            p.lint_failures,
            p.abilities
                .first()
                .map(|a| crate::render::render_abilities(std::slice::from_ref(a)))
        );
    }

    #[test]
    fn loyalty_abilities_cost_loyalty() {
        // CR 606.4: "+1", "−2" (Oracle's minus sign) and "0" are loyalty costs.
        let p = checked(
            "+1: Draw a card.\n−2: Each opponent loses 2 life.\n0: Mill two cards.",
            "Test Walker",
            false,
        );
        let costs: Vec<_> = p
            .abilities
            .iter()
            .map(|a| match a {
                Ability::Activated(x) => x.cost.clone(),
                _ => Vec::new(),
            })
            .collect();
        assert_eq!(
            costs,
            vec![
                vec![CostPart::Loyalty(1)],
                vec![CostPart::Loyalty(-2)],
                vec![CostPart::Loyalty(0)]
            ]
        );
    }

    #[test]
    fn a_failed_lookahead_leaves_no_target_slot() {
        // "target creature" is read while probing "… gets +N/+N"; the probe
        // fails and the gains-keyword template must not see a second slot.
        let p = checked("Target creature gains haste until end of turn.", "X", true);
        assert!(matches!(&p.abilities[0], Ability::Spell(s) if s.targets.len() == 1));
        let p = checked("Target player draws two cards.", "X", true);
        assert!(matches!(&p.abilities[0], Ability::Spell(s) if s.targets.len() == 1));
    }

    #[test]
    fn unsupported_lines_are_reported() {
        big(unsupported_lines_are_reported_body);
    }

    fn unsupported_lines_are_reported_body() {
        let p = parse_face("Spells you cast from exile have convoke.", "X", false);
        assert!(!p.complete());
    }
}
