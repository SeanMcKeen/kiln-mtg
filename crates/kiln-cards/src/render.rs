//! IR → canonical English renderer and lint (M3 spike, step A4).
//!
//! Renders IR back into templated Oracle-style text. Comparing the rendering
//! with the Oracle line catches mis-parses and mis-authored definitions: a
//! wrong number, type, player or target shows up as a text difference.
//! Comparison uses [`canonical`] tokens so harmless phrasing differences
//! ("and" vs a new sentence) don't count.

use crate::ir::{
    Ability, ChoiceSpec, Condition, CostPart, CounterKind, Destination, DiscardSpec, Effect,
    Keyword, ManaSpec, ObjectFilter, ObjectRef, ObjectSet, PlayerRef, PlayerRel, PlayerRuleKind,
    Quantity, QuantityExpr, Recipient, ReplaceEvent, RuleMod, StaticEffect, StepName, TargetKind,
    TargetSpec, Timing, TokenSpec, Trigger, ZoneName,
};
use crate::parse::LineIr;

/// Canonical tokens for comparison: lowercase, punctuation removed, number
/// words as digits, and the connectives "and", "then", "you" dropped;
/// "whenever" is folded into "when".
pub fn canonical(text: &str) -> Vec<String> {
    let mut lower = text.to_lowercase();
    // "until end of turn, [effect]" reads as "[effect] until end of turn",
    // and "gains trample and gets +x/+x" as "gets +x/+x and gains trample".
    if lower.contains("until end of turn, ") || lower.contains(" and get") {
        lower = lower
            .split(". ")
            .map(|s| {
                let s = crate::parse::hoist_until_eot(s).unwrap_or_else(|| s.to_owned());
                crate::parse::swap_gain_get(&s).unwrap_or(s)
            })
            .collect::<Vec<_>>()
            .join(". ");
    }
    // "each player returns all black and all red creature cards from their
    // graveyard to the battlefield" (Balthor) is every such card in every
    // graveyard returning under its owner's control.
    if let Some(i) = lower.find("each player returns all ")
        && let Some(j) = lower[i..]
            .find(" cards from their graveyard to the battlefield")
            .map(|j| i + j)
    {
        let mid = lower[i + "each player returns all ".len()..j].replace(" and all ", " or ");
        lower = format!(
            "{}return all {mid} cards from all graveyards to the battlefield under their owners' control{}",
            &lower[..i],
            &lower[j + " cards from their graveyard to the battlefield".len()..]
        );
    }
    // "target creature's owner puts it on their choice of the top or
    // bottom" (Misleading Motes) is "the owner of target creature puts it …".
    const CHOICE: &str = "'s owner puts it on their choice of the top or bottom";
    if let Some(j) = lower.find(CHOICE)
        && let Some(i) = lower[..j].rfind("target ")
    {
        lower = format!(
            "{}the owner of {} puts it on their choice of the top or bottom{}",
            &lower[..i],
            &lower[i..j],
            &lower[j + CHOICE.len()..]
        );
    }
    // "whenever you cycle or discard a card" is one discard trigger
    // (cycling discards the card; CR 702.29a).
    lower = lower.replace(
        "whenever you cycle or discard a card",
        "whenever you discard a card",
    );
    // "You control enchanted permanent/land/artifact" (Confiscate, Annex) is
    // control of whatever the Aura is attached to; its enchant line names
    // the kind (CR 303.4e).
    for kind in ["artifact creature", "permanent", "land", "artifact"] {
        lower = lower.replace(
            &format!("you control enchanted {kind}"),
            "you control enchanted creature",
        );
    }
    // "at the beginning of the upkeep of enchanted creature's controller,
    // put a -1/-1 counter on that creature": the enchanted creature.
    if lower.starts_with("at the beginning of the upkeep of enchanted creature's controller, ") {
        lower = lower.replace(" that creature", " enchanted creature");
    }
    // "destroy target creature. its owner gains 4 life" (Path of Peace):
    // the target's owner renders as "that player" (Recoil).
    lower = lower.replace(". its owner gains ", ". that player gains ");
    // "when this Aura enters, if enchanted creature is red, tap it" (Ray of
    // Frost): the enchanted creature.
    if lower.contains(", if enchanted creature is ") {
        lower = lower.replace(", tap it", ", tap enchanted creature");
    }
    // "as long as ~ is equipped, it gets +1/+1" (Leonin Lightbringer).
    for head in [
        "as long as ~ is equipped, it ",
        "as long as ~ is enchanted, it ",
    ] {
        if let Some(rest) = lower.strip_prefix(head) {
            lower = format!("{}~ {rest}", &head[..head.len() - 3]);
        }
    }
    // "as long as equipped creature is legendary, it has hexproof".
    for who in ["equipped creature", "enchanted creature"] {
        if lower.starts_with(&format!("as long as {who} is "))
            && let Some((head, tail)) = lower.split_once(", it ")
        {
            let tail = tail.replacen("gets an additional ", "gets ", 1);
            lower = format!("{head}, {who} {tail}");
        }
    }
    // "that creature gets -13/-13 until end of turn instead if a creature
    // died this turn" (Tragic Slip) is "if …, it gets … instead".
    if let Some((head, tail)) = lower.split_once(". that creature ")
        && let Some((body, cond)) = tail.split_once(" instead if ")
        && !cond.contains(". ")
    {
        let cond = cond.trim_end_matches('.');
        lower = format!("{head}. if {cond}, it {body} instead");
    }
    // "reveal those cards" (Cultivate) is "reveal them" (Troop of Ponies).
    lower = lower.replace(", reveal those cards,", ", reveal them,");
    // "As long as ~ is untapped, [static]" (K-9, Mark I) means "[static] as
    // long as it's untapped".
    if let Some(rest) = lower.strip_prefix("as long as ~ is untapped, ") {
        lower = format!("{} as long as it's untapped", rest.trim_end_matches('.'));
    }
    // "As long as you control four or more Humans, Humans you control get
    // +2/+2" (Greymond) means "[static] as long as you control …".
    if let Some(rest) = lower.strip_prefix("as long as you control ")
        && let Some((cond, effect)) = rest.split_once(", ")
        && !effect.contains(". ")
    {
        lower = format!(
            "{} as long as you control {cond}",
            effect.trim_end_matches('.')
        );
    }
    // "Create a token that's a copy of …. It gains haste": "it" is the token
    // (CR 111.10), which the renderer names "that token".
    // "~ deals 2 damage to target creature and 2 damage to target player or
    // planeswalker" (Injury) renders as two sentences.
    // "destroy target creature and target land" (Spiteful Blow) renders as
    // two sentences.
    if lower.starts_with("destroy target ")
        && let Some(i) = lower.find(" and target ")
        && !lower[..i].contains('.')
    {
        lower = format!(
            "{}. destroy target {}",
            &lower[..i],
            &lower[i + " and target ".len()..]
        );
    }
    // Arc Trail: "… damage to any target and 1 damage to any other target".
    if let Some(i) = lower.find(" damage to any target and ") {
        let rest = &lower[i + " damage to any target and ".len()..];
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if digits > 0 && rest[digits..].starts_with(" damage to any other target") {
            lower = format!("{} damage to any target. ~ deals {rest}", &lower[..i]);
        }
    }
    if let Some(i) = lower.find(" damage to target creature and ") {
        let rest = &lower[i + " damage to target creature and ".len()..];
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        // Chandra's Outrage: "… and 2 damage to that creature's controller".
        if digits > 0
            && (rest[digits..].starts_with(" damage to target ")
                || rest[digits..].starts_with(" damage to that creature's controller")
                || rest[digits..].starts_with(" damage to its controller"))
        {
            lower = format!("{} damage to target creature. ~ deals {rest}", &lower[..i]);
        }
    }
    // "~ deals damage to target creature equal to …" renders as "~ deals
    // damage equal to … to target creature".
    if let Some(i) = lower.find("deals damage to ")
        && let Some(j) = lower[i..].find(" equal to ")
    {
        let who = &lower[i + "deals damage to ".len()..i + j];
        let tail = &lower[i + j + " equal to ".len()..];
        let end = tail.find('.').unwrap_or(tail.len());
        if !who.contains(' ') || who.starts_with("target ") || who == "any target" {
            lower = format!(
                "{}deals damage equal to {} to {who}{}",
                &lower[..i],
                &tail[..end],
                &tail[end..]
            );
        }
    }
    for dealt in [
        "if a creature dealt damage this way would die this turn",
        "if a permanent dealt damage this way would die this turn",
    ] {
        if lower.contains(dealt) {
            lower = lower.replace(dealt, "if that creature would die this turn");
        }
    }
    if lower.contains("create a token that's a copy of ") {
        lower = lower.replace(". it gains haste", ". the token gains haste");
    }
    // "Create x tokens that are copies of …. They gain haste. Exile them …"
    // (Rionya): "they" and "them" are the tokens.
    if lower.contains(" tokens that are copies of ") {
        lower = lower
            .replace(". they gain haste", ". the token gains haste")
            .replace(
                ". exile them at the beginning of the next end step",
                ". exile it at the beginning of the next end step",
            );
    }
    // A sentence ending in a quoted ability: `draw a card." sacrifice it`.
    lower = lower.replace(".\". ", ".\" ").replace(
        ".\" sacrifice that token at the beginning of the next end step",
        ".\" sacrifice it at the beginning of the next end step",
    );
    // Phrasings with one meaning.
    for (from, to) in [
        // CR 700.4.
        ("is put into a graveyard from the battlefield", "dies"),
        ("as long as it's your turn", "during your turn"),
        ("shuffle your library", "shuffle"),
        ("that card", "it"),
        // The token just created (Inalla, Kiki-style copies).
        ("that token gain haste", "the token gains haste"),
        ("that token gains haste", "the token gains haste"),
        // "Create a 0/0 Fractal creature token. Put three +1/+1 counters
        // on it" (Additive Evolution).
        ("counters on that token", "counters on it"),
        ("counter on that token", "counter on it"),
        (
            "exile that token at the beginning of the next end step",
            "exile it at the beginning of the next end step",
        ),
        // A named character's pronoun: the renderer writes "~".
        (". when you do, he deals ", ". when you do, ~ deals "),
        (". when you do, she deals ", ". when you do, ~ deals "),
        (", he deals ", ", ~ deals "),
        (", she deals ", ", ~ deals "),
        // A pronoun for a named character: the renderer writes "it".
        (
            ", then return him to the battlefield transformed under his owner's control",
            ", then return it to the battlefield transformed under its owner's control",
        ),
        (
            ", then return her to the battlefield transformed under her owner's control",
            ", then return it to the battlefield transformed under its owner's control",
        ),
        ("and/or", "or"),
        // A filter's "another" after an article the renderer writes.
        ("a another ", "another "),
        ("the sacrificed artifact's", "the sacrificed creature's"),
        ("the sacrificed permanent's", "the sacrificed creature's"),
        ("the sacrificed enchantment's", "the sacrificed creature's"),
        // CR 505.1.
        ("first main phase", "precombat main phase"),
        (
            "if it would die this turn, exile it instead",
            "if that creature would die this turn, exile it instead",
        ),
        (
            " role token attached to it",
            " role token attached to that creature",
        ),
        (
            "return that card to the battlefield",
            "return it to the battlefield",
        ),
        (
            "you may exert it as it attacks",
            "you may exert ~ as it attacks",
        ),
        (
            "put the rest of the cards on the bottom of your library",
            "put the rest on the bottom of your library",
        ),
        ("whenever ~ attack,", "whenever ~ attacks,"),
        (
            "if that creature or planeswalker would die this turn, exile it instead",
            "if that creature would die this turn, exile it instead",
        ),
        // CR 301.6: a Fortification's "fortified land" is what it's attached to.
        ("fortified land", "enchanted land"),
        // One meaning, singular or plural (CR 122.1).
        (
            " with +1/+1 counters on them",
            " with a +1/+1 counter on it",
        ),
        (
            " with -1/-1 counters on them",
            " with a -1/-1 counter on it",
        ),
        (" from ~ and sacrifice it", " from ~, sacrifice ~"),
        ("add an additional {", "add {"),
        (" that land's controller", " its controller"),
        (" that artifact's controller", " its controller"),
        (" that enchantment's controller", " its controller"),
        (" that permanent's controller", " its controller"),
        (
            " damage to that creature's controller",
            " damage to its controller",
        ),
        (
            " counter from it at end of combat",
            " counter from ~ at end of combat",
        ),
        ("its controller adds an additional ", "that player adds "),
        // "add {w} for each storage counter removed this way" (Fountain of
        // Cho): the X its cost removed.
        (" {w} for each storage counter removed this way", " x {w}"),
        (" {w} for each charge counter removed this way", " x {w}"),
        (" {u} for each storage counter removed this way", " x {u}"),
        (" {u} for each charge counter removed this way", " x {u}"),
        (" {b} for each storage counter removed this way", " x {b}"),
        (" {b} for each charge counter removed this way", " x {b}"),
        (" {r} for each storage counter removed this way", " x {r}"),
        (" {r} for each charge counter removed this way", " x {r}"),
        (" {g} for each storage counter removed this way", " x {g}"),
        (" {g} for each charge counter removed this way", " x {g}"),
        (" {c} for each storage counter removed this way", " x {c}"),
        (" {c} for each charge counter removed this way", " x {c}"),
        (", they lose ", ", that player loses "),
        (", they get ", ", that player gets "),
        (", they draw ", ", that player draws "),
        (", they discard ", ", that player discards "),
        (", they mill ", ", that player mills "),
        (", they sacrifice ", ", that player sacrifices "),
        ("put all ", "return all "),
        (
            " from all graveyards onto the battlefield",
            " from all graveyards to the battlefield",
        ),
        (
            "exile all cards from target player's graveyard",
            "exile target player's graveyard",
        ),
        (
            "if a player would gain life, that player gains no life instead",
            "players can't gain life",
        ),
        (" of that type", " of the chosen type"),
        (", and/or ", ", or "),
        (
            ", then return it to the battlefield under your control",
            ", then return that card to the battlefield under your control",
        ),
        (
            ". exile that token at the beginning of the next end step",
            ". exile it at the beginning of the next end step",
        ),
        (
            ". sacrifice that token at the beginning of the next end step",
            ". sacrifice it at the beginning of the next end step",
        ),
        (
            ", except the token isn't legendary",
            ", except it isn't legendary",
        ),
        (", except it's not legendary", ", except it isn't legendary"),
        (
            " entering the battlefield causes a triggered ability",
            " entering causes a triggered ability",
        ),
        (
            " triggers, it triggers an additional time",
            " triggers, that ability triggers an additional time",
        ),
        (
            "nonland permanents that aren't legendary",
            "nonlegendary nonland permanents",
        ),
        ("creatures that aren't legendary", "nonlegendary creatures"),
        (
            "permanents that aren't legendary",
            "nonlegendary permanents",
        ),
        ("equal to that spell's ", "equal to its "),
        (" damage to them", " damage to that player"),
        // "target creature an opponent controls. that player loses 3 life"
        // (Dalek Drone): that opponent is the target's controller.
        (
            "an opponent controls. that player ",
            "an opponent controls. its controller ",
        ),
        // "protection from white and from black".
        (" and protection from ", " and from "),
        ("only to cast a ", "only to cast "),
        // CR 102.3: in free-for-all play every other player is an opponent.
        ("each other player ", "each opponent "),
        ("only to cast an ", "only to cast "),
        (
            "the beginning of each combat",
            "the beginning of combat on each player's turn",
        ),
        ("second main phase", "postcombat main phase"),
        ("the beginning of each player's ", "the beginning of each "),
        // "draws an additional card" is drawing a card (CR 121.1).
        (" additional cards", " cards"),
        (" additional card", " card"),
        ("the sacrificed land's", "the sacrificed creature's"),
        ("where x is ~'s ", "where x is its "),
        ("for each another ", "for each other "),
        (", then shuffle", ". shuffle"),
        ("you own to your hand", "you own to its owner's hand"),
        // "that creature's power" after "you may sacrifice a creature".
        ("where x is that creature's ", "where x is its "),
        ("where x is the sacrificed creature's ", "where x is its "),
        ("equal to that creature's ", "equal to its "),
        // "its power" names the source, a target or what was sacrificed.
        ("equal to the sacrificed creature's ", "equal to its "),
        ("equal to ~'s ", "equal to its "),
        (" of their choice", ""),
        ("you may have ", "you may "),
        (". that creature doesn't untap", ". it doesn't untap"),
        (
            "those creatures don't untap during their controller's next untap step",
            "it doesn't untap during its controller's next untap step",
        ),
        (" or pay {", " or {"),
        (
            "reveal that card, put it into your hand",
            "reveal it, put it into your hand",
        ),
        (" your opponents control", " an opponent controls"),
        ("those tokens gain", "that token gains"),
        (
            "+1/+1 counters are put on it instead",
            "+1/+1 counters are put on that creature instead",
        ),
        (
            "if one or more tokens would be created under your control, twice that many of those tokens are created instead",
            "if an effect would create one or more tokens under your control, it creates twice that many of those tokens instead",
        ),
        ("the exiled cards", "the exiled card"),
        (
            "where x is that spell's mana value",
            "where x is its mana value",
        ),
        (
            "equal to that spell's mana value",
            "equal to its mana value",
        ),
        // Leylines named for characters (Quicksilver, Brash Blur).
        ("begin the game with him on", "begin the game with it on"),
        ("begin the game with her on", "begin the game with it on"),
        ("one or more other ", "another "),
        ("one or more ", "a "),
        (". it can't be regenerated", ". they can't be regenerated"),
        (
            ". a creature destroyed this way can't be regenerated",
            ". they can't be regenerated",
        ),
        ("under their owner's control", "under its owner's control"),
        ("under their owners' control", "under its owner's control"),
        // "draw a card and lose 1 life" (the subject carries over).
        (" and lose ", " and you lose "),
        (
            "those creatures don't untap during their controllers' next untap steps",
            "it doesn't untap during its controller's next untap step",
        ),
        (
            "those permanents don't untap during their controllers' next untap steps",
            "it doesn't untap during its controller's next untap step",
        ),
        (
            "that player may search their library",
            "its controller may search their library",
        ),
        (
            "until end of turn, you may play those cards",
            "you may play them this turn",
        ),
        (
            "until end of turn, you may play them",
            "you may play them this turn",
        ),
        (
            "until end of turn, you may play it",
            "you may play it this turn",
        ),
        ("those cards", "them"),
        ("you don't control", "an opponent controls"),
        // "it explores, then it explores again" (Jadelight Ranger).
        ("explores again", "explores"),
        // CR 701.16a.
        ("investigate twice", "create two clue tokens"),
        ("investigate", "create a clue token"),
        // One meaning: "return two target creatures to their owners' hands".
        ("their owners' hands", "its owner's hand"),
        ("their owner's hand", "its owner's hand"),
        // A land that becomes a creature keeps its types (CR 305.7 reminder).
        (". it's still a land", ""),
        ("that spell", "it"),
        ("that creature", "it"),
        ("that permanent", "it"),
        ("that land", "it"),
        ("that artifact", "it"),
        ("the exiled card's colors", "the exiled cards' colors"),
        (
            "the beginning of the end step",
            "the beginning of each end step",
        ),
    ] {
        lower = lower.replace(from, to);
    }
    // "that Wizard" (the triggering creature) reads as "it", like "that card".
    let mut out = String::with_capacity(lower.len());
    let mut rest = lower.as_str();
    while let Some(i) = rest.find("that ") {
        let word = rest[i + 5..].split([' ', '.', ',']).next().unwrap_or("");
        if !word.is_empty() && crate::parse::is_creature_type_word(word) {
            out.push_str(&rest[..i]);
            out.push_str("it");
            rest = &rest[i + 5 + word.len()..];
        } else {
            out.push_str(&rest[..i + 5]);
            rest = &rest[i + 5..];
        }
    }
    out.push_str(rest);
    lower = out;
    // "you control a red permanent other than ~": "another red permanent".
    for color in ["", "white ", "blue ", "black ", "red ", "green "] {
        for noun in ["permanent", "creature", "artifact"] {
            for article in ["a ", "an "] {
                lower = lower.replace(
                    &format!("you control {article}{color}{noun} other than ~"),
                    &format!("you control another {color}{noun}"),
                );
            }
        }
    }
    // "support 2" (CR 701.41a) reads as its definition.
    if let Some(pos) = lower.find("support ")
        && let Some(d) = lower[pos + 8..].chars().next().filter(char::is_ascii_digit)
        && (lower[pos + 9..].is_empty() || lower[pos + 9..].starts_with('.'))
    {
        lower.replace_range(
            pos..pos + 9,
            &format!("put a +1/+1 counter on each of up to {d} other target creatures"),
        );
    }
    // "~ gets +1/+1 until end of turn and deals 1 damage …": the subject
    // carries to the second verb.
    if let Some(g) = lower.find("~ gets ")
        && let Some(d) = lower[g..].find(" and deals ")
    {
        lower.insert_str(g + d + " and ".len(), "~ ");
    }
    // A granted keyword in quotes: "have \"ward—pay 2 life.\"".
    if let Some(pos) = lower.find(" have \"ward")
        && let Some(end) = lower[pos..].find(".\"")
    {
        lower.replace_range(pos + end..pos + end + 2, "");
        lower.replace_range(pos + 6..pos + 7, "");
    }
    // "if ~ was kicked, instead [effect]" is "[effect] instead"; "it (also)
    // deals" is the spell (CR 702.33d).
    lower = lower
        .replace(
            "if ~ was kicked, it also deals ",
            "if ~ was kicked, ~ deals ",
        )
        .replace("if ~ was kicked, it deals ", "if ~ was kicked, ~ deals ")
        .replace(
            "if ~ was kicked, instead it deals ",
            "if ~ was kicked, instead ~ deals ",
        );
    // "… it deals 4 damage instead" (Burst Lightning): the same recipient,
    // which the rendering names as "it".
    if let Some(pos) = lower.find(", ~ deals ") {
        let at = pos + ", ~ deals ".len();
        let digits = lower[at..].bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && lower[at + digits..].starts_with(" damage instead") {
            lower.insert_str(at + digits + " damage".len(), " to it");
        }
    }
    // "if [condition], instead [effect]" (any condition, CR 608.2c).
    if let Some(comma) = lower.find(", instead ")
        && lower[..comma].rfind(". ").map_or(0, |p| p + 2).min(comma)
            == lower[..comma].rfind("if ").unwrap_or(usize::MAX)
    {
        let start = comma + ", ".len();
        lower.replace_range(start..start + "instead ".len(), "");
        let end = lower[start..]
            .find(". ")
            .map_or_else(|| lower.trim_end_matches('.').len(), |e| start + e);
        lower.insert_str(end, " instead");
    }
    // "whenever ~ attacks, it gets +1/+0": "it" is ~ in a trigger about ~.
    if (lower.starts_with("whenever ~ ") || lower.starts_with("when ~ "))
        && let Some(pos) = lower.find(", it ")
        && !lower[..pos].contains(" or another ")
    {
        lower.replace_range(pos..pos + 5, ", ~ ");
    }
    // "~ has first strike during your turn" reads as "during your turn, ~
    // has first strike" (CR 604.1).
    if let Some(head) = lower
        .trim_end_matches('.')
        .strip_suffix(" during your turn")
        && (head.starts_with("~ ") || head.starts_with("your opponents "))
        && !head.contains(". ")
        && !head.contains(':')
    {
        lower = format!("during your turn, {head}");
    }
    // "that player may pay {2}. if the player doesn't, you create a treasure
    // token" reads as "you create a treasure token unless that player pays
    // {2}" (CR 118.12).
    if let Some(pos) = lower.find("that player may pay ")
        && let Some(mid) = lower[pos..]
            .find(". if the player doesn't, ")
            .or_else(|| lower[pos..].find(". if they don't, "))
            .map(|m| pos + m)
    {
        let cost = lower[pos + "that player may pay ".len()..mid].to_owned();
        let skip = if lower[mid..].starts_with(". if the player doesn't, ") {
            ". if the player doesn't, ".len()
        } else {
            ". if they don't, ".len()
        };
        let then = lower[mid + skip..].trim_end_matches('.').to_owned();
        lower = format!("{}{then} unless that player pays {cost}", &lower[..pos]);
    }
    // "for each land you control, create a treasure token" reads as "create
    // a treasure token for each land you control".
    if let Some(rest) = lower.strip_prefix("for each ")
        && let Some((what, eff)) = rest.split_once(", create ")
        && !eff.contains(". ")
        && !what.contains(", ")
    {
        lower = format!("create {} for each {what}", eff.trim_end_matches('.'));
    }
    // "if you control two or more other lands, ~ enters tapped" reads as
    // "~ enters tapped unless you control one or fewer other lands".
    if let Some(rest) = lower.trim_end_matches('.').strip_prefix("if you control ")
        && let Some((n, rest)) = rest.split_once(" or more ")
        && let Some(what) = rest.strip_suffix(", ~ enters tapped")
        && let Some(n) = ["two", "three", "four", "five", "six", "seven"]
            .iter()
            .position(|w| *w == n)
    {
        lower = format!(
            "~ enters tapped unless you control {} or fewer {what}",
            n + 1
        );
    }
    // "until end of turn, ~ becomes a 3/2 … creature. it's still a land"
    // reads as "~ becomes a 3/2 … creature until end of turn. it's still a
    // land".
    if let Some(pos) = lower.find("until end of turn, ")
        && let end = lower[pos..]
            .find(". ")
            .map_or(lower.trim_end_matches('.').len(), |e| pos + e)
        && lower[pos..end].contains(" becomes a")
    {
        let body = lower[pos + "until end of turn, ".len()..end].to_owned();
        lower = format!("{}{body} until end of turn{}", &lower[..pos], &lower[end..]);
    }
    // "at the beginning of the next end step, sacrifice it" reads as
    // "sacrifice it at the beginning of the next end step".
    const NEXT_END: &str = "at the beginning of the next end step, ";
    while let Some(pos) = lower.find(NEXT_END) {
        let after = pos + NEXT_END.len();
        let end = lower[after..].find(". ").map_or(lower.len(), |e| after + e);
        let body = lower[after..end].trim_end_matches('.').to_owned();
        lower = format!(
            "{}{body} at the beginning of the next end step{}",
            &lower[..pos],
            &lower[end..]
        );
    }
    // "creature and enchantment spells": either type, as "or" renders it.
    for a in crate::parse::PERMANENT_TYPES
        .iter()
        .chain(["instant", "sorcery"].iter())
    {
        for b in crate::parse::PERMANENT_TYPES
            .iter()
            .chain(["instant", "sorcery"].iter())
        {
            // "instant and sorcery cards", "artifacts and enchantments": a
            // list of types reads alike with "and" or "or".
            for (x, y) in [
                (a.to_string(), b.to_string()),
                (format!("{a}s"), format!("{b}s")),
            ] {
                let from = format!("{x} and {y}");
                if lower.contains(&from) {
                    lower = lower.replace(&from, &format!("{x} or {y}"));
                }
            }
        }
    }
    // "if [condition], instead [effect]" reads as "if [condition], [effect]
    // instead" (CR 608.2c; both orders appear in Oracle text).
    if lower.contains(", instead ") {
        lower = lower
            .split(". ")
            .map(|s| match s.split_once(", instead ") {
                Some((head, body)) if s.starts_with("if ") => {
                    format!("{head}, {} instead", body.trim_end_matches('.'))
                }
                _ => s.to_owned(),
            })
            .collect::<Vec<_>>()
            .join(". ");
    }
    let cleaned: String = lower
        .chars()
        .map(|c| {
            if matches!(c, '.' | ',' | ':' | ';' | '—') {
                ' '
            } else {
                c
            }
        })
        .collect();
    cleaned
        .split_whitespace()
        // "all creatures get …" and "creatures get …" read alike.
        .filter(|w| !matches!(*w, "and" | "then" | "you" | "all" | "each"))
        .map(|w| match w {
            "a" | "an" | "one" => "1".to_owned(),
            "two" => "2".to_owned(),
            "three" => "3".to_owned(),
            "four" => "4".to_owned(),
            "five" => "5".to_owned(),
            "six" => "6".to_owned(),
            "seven" => "7".to_owned(),
            "eight" => "8".to_owned(),
            "nine" => "9".to_owned(),
            "ten" => "10".to_owned(),
            "eleven" => "11".to_owned(),
            "twelve" => "12".to_owned(),
            "thirteen" => "13".to_owned(),
            "fourteen" => "14".to_owned(),
            "fifteen" => "15".to_owned(),
            "sixteen" => "16".to_owned(),
            "seventeen" => "17".to_owned(),
            "eighteen" => "18".to_owned(),
            "nineteen" => "19".to_owned(),
            "twenty" => "20".to_owned(),
            "whenever" => "when".to_owned(),
            // "Enchanted/equipped creature gets/has": one meaning (attached).
            "equipped" => "enchanted".to_owned(),
            "gets" => "get".to_owned(),
            "has" => "have".to_owned(),
            "gains" => "gain".to_owned(),
            // "-2/-0" is "-2/+0".
            w if w.contains("-0") => w.replace("/-0", "/+0").replace("-0/", "+0/"),
            // "it" for the source itself; a target renders as "target …".
            "it" => "~".to_owned(),
            // "each creature" / "creatures": number is carried by the
            // number words, so a plural "s" is folded away.
            w if w.len() > 3 && w.ends_with('s') && !w.ends_with("ss") => {
                w[..w.len() - 1].to_owned()
            }
            other => other.to_owned(),
        })
        .collect()
}

/// Whether a rendering matches an Oracle line.
pub fn matches(rendered: &str, oracle_line: &str) -> bool {
    canonical(rendered) == canonical(oracle_line)
}

/// One effect with its target slots (a modal spell's mode).
pub fn render_effect(e: &Effect, targets: &[TargetSpec]) -> String {
    effect(e, targets)
}

/// A trigger condition: "when ~ enters".
pub fn render_trigger(t: &Trigger) -> String {
    trigger(t)
}

/// A cost list: "{1}, sacrifice a creature".
pub fn render_costs(c: &[CostPart]) -> String {
    costs(c)
}

pub fn render_line(l: &LineIr) -> String {
    let s = match l {
        LineIr::Abilities(a) => render_abilities(a),
        LineIr::Spell(targets, e) => effect(e, targets),
    };
    // "your Ring-bearer" takes no article (CR 701.54e).
    if s.contains("your ring-bearer") {
        s.replace("a your ring-bearer", "your ring-bearer")
            .replace("an your ring-bearer", "your ring-bearer")
    } else {
        s
    }
}

/// Renders abilities; consecutive keywords share a line, joined by commas.
pub fn render_abilities(abilities: &[Ability]) -> String {
    // Relentless Raptor.
    if let [
        Ability::Static(crate::ir::StaticAbility {
            effect: StaticEffect::Rule(RuleMod::AttacksEachCombat),
            condition: None,
        }),
        Ability::Static(crate::ir::StaticAbility {
            effect: StaticEffect::Rule(RuleMod::BlocksEachCombat),
            condition: None,
        }),
    ] = abilities
    {
        return "~ attacks or blocks each combat if able".into();
    }
    // "you may exert ~ as it attacks. when you do, …" (CR 701.43d).
    if let [
        Ability::Static(crate::ir::StaticAbility {
            effect: StaticEffect::Rule(RuleMod::MayExertAsAttacks { once_per_turn }),
            condition: None,
        }),
        rest @ ..,
    ] = abilities
    {
        let mut s = String::new();
        if *once_per_turn {
            s.push_str("if ~ hasn't been exerted this turn, ");
        }
        s.push_str("you may exert ~ as it attacks");
        if let [t @ Ability::Triggered(_)] = rest
            && let Some(e) = ability(t).strip_prefix("when you exert ~, ")
        {
            s.push_str(". when you do, ");
            s.push_str(e);
        } else if !rest.is_empty() {
            return String::new();
        }
        return s;
    }
    // Multiversal Passage: the choice and the shockland replacement.
    if let [
        Ability::AsEnters {
            choose: ChoiceSpec::BasicLandType,
            ..
        },
        pay @ Ability::Replacement(_),
    ] = abilities
        && let Some(rest) = ability(pay).strip_prefix("as ~ enters, you may pay ")
    {
        return format!("as ~ enters, choose a basic land type. then you may pay {rest}");
    }
    // A station symbol's section: "12+ | [abilities]" (CR 721.2a).
    if let Some(Ability::Static(crate::ir::StaticAbility {
        condition: Some(Condition::Station(n)),
        ..
    })) = abilities.first()
    {
        let inner: Option<Vec<Ability>> = abilities
            .iter()
            .map(|a| match a {
                Ability::Static(crate::ir::StaticAbility {
                    condition: Some(Condition::Station(m)),
                    effect: StaticEffect::Grant { affected, keyword },
                }) if m == n && affected.this => Some(Ability::Keyword(keyword.clone())),
                Ability::Static(crate::ir::StaticAbility {
                    condition: Some(Condition::Station(m)),
                    effect: StaticEffect::GrantAbility { affected, ability },
                }) if m == n && affected.this => Some((**ability).clone()),
                _ => None,
            })
            .collect();
        return match inner {
            Some(v) => format!("{n}+ | {}", render_abilities(&v)),
            None => "<station>".into(),
        };
    }
    let mut lines: Vec<String> = Vec::new();
    let mut keywords: Vec<String> = Vec::new();
    for a in abilities {
        if let Ability::Keyword(k) = a {
            keywords.push(keyword(k));
            continue;
        }
        if !keywords.is_empty() {
            lines.push(keywords.join(", "));
            keywords.clear();
        }
        lines.push(ability(a));
    }
    if !keywords.is_empty() {
        lines.push(keywords.join(", "));
    }
    // "…, and its activated abilities can't be activated" (Arrest).
    let mut i = 1;
    while i < lines.len() {
        if let Some(rest) = lines[i].strip_prefix('\u{1}') {
            let rest = rest.to_owned();
            lines[i - 1] = format!("{}, and {rest}", lines[i - 1]);
            lines.remove(i);
        } else if let Some(rest) = lines[i].strip_prefix('\u{2}') {
            // "enchanted creature gets +2/+2 and is goaded".
            let rest = rest.to_owned();
            lines[i - 1] = format!("{} and {rest}", lines[i - 1]);
            lines.remove(i);
        } else {
            i += 1;
        }
    }
    // "during your turn, your opponents can't cast spells or activate
    // abilities of …" (Myrel): one line.
    let mut i = 0;
    while i + 1 < lines.len() {
        if lines[i] == "during your turn, your opponents can't cast spells"
            && let Some(rest) = lines[i + 1]
                .strip_prefix("during your turn, your opponents can't activate abilities of ")
        {
            let merged = format!(
                "during your turn, your opponents can't cast spells or activate abilities of {rest}"
            );
            lines[i] = merged;
            lines.remove(i + 1);
        }
        i += 1;
    }
    // "~ enters tapped with two depletion counters on it": one line.
    let mut i = 0;
    while i + 1 < lines.len() {
        if lines[i] == "~ enters tapped"
            && let Some(rest) = lines[i + 1].strip_prefix("~ enters with ")
        {
            let merged = format!("~ enters tapped with {rest}");
            lines[i] = merged;
            lines.remove(i + 1);
        }
        i += 1;
    }
    // "equipped creature gets +1/+1 for each … and has vigilance": one line.
    let mut i = 1;
    while i < lines.len() {
        let merged = ["enchanted creature ", "equipped creature "]
            .iter()
            .find_map(|subject| {
                let tail = lines[i].strip_prefix(subject)?;
                let (verb, rest) = tail
                    .strip_prefix("has ")
                    .map(|r| ("has", r))
                    .or_else(|| tail.strip_prefix("have ").map(|r| ("have", r)))?;
                let prev = &lines[i - 1];
                let pump = prev.strip_prefix(subject)?;
                ((pump.starts_with("gets ") || pump.starts_with("get "))
                    && (pump.contains(" for each ") || rest.starts_with('"')))
                .then(|| format!("{prev} and {verb} {rest}"))
            });
        if let Some(m) = merged {
            lines[i - 1] = m;
            lines.remove(i);
        } else {
            i += 1;
        }
    }
    for l in &mut lines {
        if l == "~ can't attack, ~ can't block" {
            *l = "~ can't attack or block".into();
        }
    }
    lines.join("\n")
}

/// "a" or "an" before a word.
fn article(word: &str) -> &'static str {
    if word.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    }
}

/// A token's quoted ability: "\"when ~ dies, draw a card.\""; the
/// source text's "this token" is normalized to `~` too.
fn quoted_token_ability(a: &Ability) -> String {
    format!("\"{}.\"", ability(a).trim_end_matches('.'))
}

fn ability(a: &Ability) -> String {
    match a {
        Ability::Keyword(k) => keyword(k),
        // Evoke (CR 702.74a): the alternative cost and its sacrifice trigger.
        Ability::Spell(s)
            if matches!(&s.effect, Effect::Seq(v) if v.is_empty())
                && matches!(s.alternative_costs.as_slice(), [a] if a.evoke) =>
        {
            format!("evoke {}", costs(&s.alternative_costs[0].cost))
        }
        Ability::Triggered(t)
            if t.condition == Some(Condition::Evoked)
                && matches!(
                    t.effect,
                    Effect::Sacrifice {
                        what: ObjectSet::One(ObjectRef::This),
                        ..
                    }
                ) =>
        {
            String::new()
        }
        // "if an opponent controls an island and you control a mountain, you
        // may cast ~ without paying its mana cost".
        Ability::Spell(s)
            if matches!(&s.effect, Effect::Seq(v) if v.is_empty())
                && matches!(s.alternative_costs.as_slice(), [a] if a.cost.is_empty() && matches!(a.condition, Some(Condition::All(_)))) =>
        {
            let parts: Vec<String> = match &s.alternative_costs[0].condition {
                Some(Condition::All(v)) => v
                    .iter()
                    .map(|c| match c {
                        Condition::AtLeast(
                            Quantity::Expr(QuantityExpr::Count(f)),
                            Quantity::Fixed(1),
                        ) => {
                            let mut g = f.clone();
                            g.controller = PlayerRel::Any;
                            let who = if f.controller == PlayerRel::You {
                                "you control"
                            } else {
                                "an opponent controls"
                            };
                            format!("{who} a {}", filter_phrase(&g, false))
                        }
                        other => format!("<{other:?}>"),
                    })
                    .collect(),
                _ => Vec::new(),
            };
            format!(
                "if {}, you may cast ~ without paying its mana cost",
                parts.join(" and ")
            )
        }
        // "you may sacrifice a mountain rather than pay ~'s mana cost".
        Ability::Spell(s)
            if matches!(&s.effect, Effect::Seq(v) if v.is_empty())
                && matches!(s.alternative_costs.as_slice(), [a] if !a.evoke && !a.bestow && a.cost.len() == 1)
                && s.cost_reduction.is_none() =>
        {
            let part = match &s.alternative_costs[0].cost[0] {
                CostPart::ExileFromHandForX(f) => format!(
                    "exile a {} with mana value x from your hand",
                    card_phrase(f)
                ),
                CostPart::ExileFromHand(f) => {
                    format!(
                        "exile a {} card from your hand",
                        filter_phrase(f, false).replace(" permanent", "")
                    )
                }
                other => costs(std::slice::from_ref(other)),
            };
            format!("you may {part} rather than pay ~'s mana cost")
        }
        Ability::Spell(s) => effect(&s.effect, &s.targets),
        // Craft (CR 702.167a).
        Ability::Activated(x)
            if matches!(
                x.cost.as_slice(),
                [CostPart::Mana(_), CostPart::Craft { .. }]
            ) =>
        {
            match x.cost.as_slice() {
                [
                    CostPart::Mana(m),
                    CostPart::Craft {
                        materials,
                        min,
                        max,
                    },
                ] => {
                    let what = if *materials == ObjectFilter::default() {
                        "one or more".to_owned()
                    } else {
                        match (min, max) {
                            (1, Some(1)) => filter_phrase(materials, false),
                            (n, None) => format!(
                                "{} or more {}",
                                number_word(*n),
                                filter_phrase(materials, *n != 1)
                            ),
                            (n, Some(_)) => {
                                format!("{} {}", number_word(*n), filter_phrase(materials, true))
                            }
                        }
                    };
                    format!("craft with {what} {m}")
                }
                _ => String::new(),
            }
        }
        // Station (CR 702.184a).
        Ability::Activated(x)
            if x.timing == crate::ir::Timing::Sorcery
                && matches!(x.cost.as_slice(), [CostPart::TapUntapped { what, count: 1 }]
                    if what.other && what.types == ["creature"] && what.controller == PlayerRel::You)
                && matches!(&x.effect, Effect::PutCounters {
                    what: ObjectSet::One(ObjectRef::This),
                    counter: CounterKind::Charge,
                    amount: Quantity::Expr(QuantityExpr::PowerOf(ObjectRef::Remembered(r))),
                } if r == "tapped") =>
        {
            "station".into()
        }
        // Crew N (CR 702.122a).
        Ability::Activated(x)
            if matches!(x.cost.as_slice(), [CostPart::TapPower(_)])
                && matches!(&x.effect, Effect::Become { what: ObjectSet::One(ObjectRef::This), add_types, base_pt: None, permanent: false, .. }
                    if add_types == &["artifact", "creature"]) =>
        {
            match x.cost.as_slice() {
                [CostPart::TapPower(n)] => format!("crew {n}"),
                _ => String::new(),
            }
        }
        Ability::Activated(x)
            if x.zone == Some(crate::ir::ZoneName::Graveyard)
                && matches!(
                    &x.effect,
                    Effect::Move {
                        what: ObjectSet::One(ObjectRef::This),
                        to: Destination::Hand
                            | Destination::Battlefield
                            | Destination::BattlefieldTapped,
                        ..
                    }
                ) =>
        {
            let to = match &x.effect {
                Effect::Move {
                    to: Destination::Battlefield,
                    ..
                } => "the battlefield",
                Effect::Move {
                    to: Destination::BattlefieldTapped,
                    ..
                } => "the battlefield tapped",
                _ => "your hand",
            };
            // "Activate only during your upkeep" (Eternal Dragon), "activate
            // only if …" (Haunt of the Dead Marshes): CR 602.5b.
            let restriction = match &x.condition {
                Some(Condition::YourTurn) => ". activate only during your turn".to_owned(),
                Some(Condition::YourUpkeep) => ". activate only during your upkeep".to_owned(),
                Some(Condition::YourTurnBeforeAttackers) => {
                    ". activate only during your turn, before attackers are declared".to_owned()
                }
                Some(c) => format!(". activate only if {}", activation_phrase(c)),
                None => String::new(),
            };
            format!(
                "{}: return ~ from your graveyard to {to}{}{restriction}",
                costs(&x.cost),
                if x.timing == Timing::Sorcery {
                    ". activate only as a sorcery"
                } else {
                    ""
                }
            )
        }
        Ability::Activated(x) => {
            let mut s = format!(
                "{}{}: {}",
                if x.power_up { "power-up — " } else { "" },
                costs(&x.cost),
                effect(&x.effect, &x.targets)
            );
            match x.timing {
                Timing::Sorcery => s.push_str(". activate only as a sorcery"),
                Timing::Instant => s.push_str(". activate only as an instant"),
                Timing::Any | Timing::SpecialAction | Timing::SpecialActionSorcery => {}
            }
            // "activate only during your turn and only once each turn",
            // "activate only if … and only once each turn" (Nature's Chosen).
            let joined = x.once_per_turn
                && matches!(
                    &x.condition,
                    Some(Condition::YourTurn | Condition::AttachedToMatches(_))
                );
            if x.once_per_turn && !joined {
                s.push_str(". activate only once each turn");
            }
            match x.max_per_turn {
                2 => s.push_str(". activate no more than twice each turn"),
                3 => s.push_str(". activate no more than three times each turn"),
                _ => {}
            }
            match &x.condition {
                // CR 602.5b.
                Some(Condition::YourTurn) => s.push_str(". activate only during your turn"),
                Some(Condition::YourUpkeep) => s.push_str(". activate only during your upkeep"),
                Some(Condition::YourTurnBeforeAttackers) => {
                    s.push_str(". activate only during your turn, before attackers are declared");
                }
                Some(c) => {
                    s.push_str(". activate only if ");
                    s.push_str(&activation_phrase(c));
                }
                None => {}
            }
            if joined {
                s.push_str(" and only once each turn");
            }
            if x.x_min == Some(1) {
                s.push_str(". x can't be 0");
            }
            s
        }
        Ability::Triggered(t) => {
            let cond = match &t.condition {
                None => String::new(),
                Some(Condition::Not(c))
                    if matches!(
                        &**c,
                        Condition::AtLeast(
                            Quantity::Expr(QuantityExpr::ManaSpentToCast(ObjectRef::Triggering)),
                            Quantity::Fixed(1)
                        )
                    ) =>
                {
                    "if no mana was spent to cast it, ".into()
                }
                // The effect says "from your graveyard" (CR 113.6m).
                Some(Condition::ThisInGraveyard) => String::new(),
                // Part of the trigger: rendered after it.
                Some(Condition::WhileTriggered(_)) => String::new(),
                // "at the beginning of the upkeep of enchanted creature's
                // controller" (Stab Wound): part of the trigger.
                Some(Condition::ActivePlayerControlsAttached)
                    if matches!(
                        t.trigger,
                        Trigger::BeginningOf {
                            step: StepName::Upkeep,
                            whose: PlayerRel::Any
                        }
                    ) =>
                {
                    String::new()
                }
                // An intervening "if" (CR 603.4).
                Some(c) => format!("if {}, ", activation_phrase(c)),
            };
            let first_attack = t.once_each_turn
                && matches!(&t.trigger, Trigger::Attacks(f) if *f == ObjectFilter { this: true, ..ObjectFilter::default() });
            format!(
                "{}, {cond}{}{}",
                if first_attack {
                    "whenever ~ attacks for the first time each turn".to_owned()
                } else if let Some(Condition::WhileTriggered(w)) = &t.condition {
                    format!("{} while {}", trigger_of(t), activation_phrase(w))
                } else if t.condition == Some(Condition::ActivePlayerControlsAttached)
                    && matches!(
                        t.trigger,
                        Trigger::BeginningOf {
                            step: StepName::Upkeep,
                            whose: PlayerRel::Any
                        }
                    )
                {
                    "at the beginning of the upkeep of enchanted creature's controller".to_owned()
                } else {
                    trigger_of(t)
                },
                if t.condition == Some(Condition::ThisInGraveyard) {
                    effect(&t.effect, &t.targets).replace(
                        "return ~ to its owner's hand",
                        "return ~ from your graveyard to your hand",
                    )
                } else {
                    effect(&t.effect, &t.targets)
                },
                if t.once_each_turn && !first_attack {
                    ". this ability triggers only once each turn"
                } else {
                    ""
                }
            )
        }
        Ability::Static(s) => match &s.condition {
            None => static_effect(&s.effect),
            Some(Condition::MaxSpeed)
                if let StaticEffect::GrantAbility {
                    affected,
                    ability: a,
                } = &s.effect
                    && *affected
                        == (ObjectFilter {
                            this: true,
                            ..ObjectFilter::default()
                        }) =>
            {
                format!("max speed — {}", ability(a))
            }
            // "~ doesn't untap during your untap step if it has a depletion
            // counter on it" (Veldt).
            Some(c) if matches!(&s.effect, StaticEffect::DoesntUntap(f) if f.this) => format!(
                "{} if {}",
                static_effect(&s.effect),
                activation_phrase(c).replacen("~ has ", "it has ", 1)
            ),
            Some(Condition::ThisAttacking) => {
                format!("{} as long as it's attacking", static_effect(&s.effect))
            }
            Some(Condition::Not(c))
                if matches!(
                    &**c,
                    Condition::AtLeast(
                        Quantity::Expr(QuantityExpr::Devotion(_)),
                        Quantity::Fixed(_)
                    )
                ) && matches!(&s.effect, StaticEffect::RemoveTypes { affected, types } if affected.this && types == &["creature".to_owned()]) =>
            {
                let Condition::AtLeast(
                    Quantity::Expr(QuantityExpr::Devotion(cs)),
                    Quantity::Fixed(n),
                ) = &**c
                else {
                    return String::new();
                };
                let colors: Vec<&str> = cs.chars().map(|c| color_word(&c.to_string())).collect();
                format!(
                    "as long as your devotion to {} is less than {n}, ~ isn't a creature",
                    colors.join(" and ")
                )
            }
            Some(Condition::Not(c)) if **c == Condition::ThisTapped => {
                format!("{} as long as it's untapped", static_effect(&s.effect))
            }
            Some(Condition::AtLeast(
                Quantity::Expr(QuantityExpr::Count(f)),
                Quantity::Fixed(n),
            )) if f.controller == PlayerRel::You => {
                let mut g = f.clone();
                g.controller = PlayerRel::Any;
                if *n == 1 {
                    // "as long as you control a Swamp / another Human".
                    let p = filter_phrase(&g, false);
                    let p = if g.other || p.starts_with("another ") {
                        p
                    } else if p.starts_with(['a', 'e', 'i', 'o', 'u']) {
                        format!("an {p}")
                    } else {
                        format!("a {p}")
                    };
                    return format!("{} as long as you control {p}", static_effect(&s.effect));
                }
                format!(
                    "{} as long as you control {n} or more {}",
                    static_effect(&s.effect),
                    filter_phrase(&g, true)
                )
            }
            Some(Condition::YourTurn) => format!("during your turn, {}", static_effect(&s.effect)),
            Some(Condition::AtLeast(
                Quantity::Expr(QuantityExpr::CountersOn {
                    what: ObjectRef::This,
                    counter,
                }),
                Quantity::Fixed(n),
            )) => {
                let e = static_effect(&s.effect);
                let w = counter_word(counter);
                // "~ has trample as long as it has a +1/+1 counter on it".
                let one = if w.starts_with(['a', 'e', 'i', 'o', 'u']) {
                    format!("an {w} counter on it")
                } else {
                    format!("a {w} counter on it")
                };
                // "~ has trample as long as it has …"; "as long as ~ has …,
                // creatures you control get +5/+5" (Beastmaster Ascension).
                if *n == 1 && e.starts_with('~') {
                    format!("{e} as long as it has {one}")
                } else if *n == 1 {
                    format!("as long as ~ has {one}, {e}")
                } else if e.starts_with('~') {
                    format!(
                        "{e} as long as it has {n} or more {} counters on it",
                        counter_word(counter)
                    )
                } else {
                    format!(
                        "as long as ~ has {n} or more {} counters on it, {e}",
                        counter_word(counter)
                    )
                }
            }
            Some(Condition::AtLeast(
                Quantity::Expr(QuantityExpr::Count(f)),
                Quantity::Fixed(n),
            )) if f.zone == Some(crate::ir::ZoneName::Graveyard) => {
                format!(
                    "as long as there are {n} or more cards in your graveyard, {}",
                    static_effect(&s.effect)
                )
            }
            Some(Condition::All(v))
                if matches!(v.as_slice(), [Condition::AtLeast(Quantity::Expr(QuantityExpr::Count(f)), Quantity::Fixed(_))]
                    if f.zone == Some(crate::ir::ZoneName::Graveyard)) =>
            {
                match v.as_slice() {
                    [
                        Condition::AtLeast(
                            Quantity::Expr(QuantityExpr::Count(f)),
                            Quantity::Fixed(n),
                        ),
                    ] => {
                        let mut g = f.clone();
                        g.zone = None;
                        g.owner = PlayerRel::Any;
                        let what = if g.types.is_empty() {
                            "cards".to_owned()
                        } else {
                            card_phrase_n(&g, true)
                        };
                        format!(
                            "{} as long as there are {n} or more {what} in your graveyard",
                            static_effect(&s.effect)
                        )
                    }
                    _ => String::new(),
                }
            }
            // Delirium (CR 207.2c), kept as a suffix.
            Some(Condition::All(v))
                if matches!(
                    v.as_slice(),
                    [Condition::AtLeast(
                        Quantity::Expr(QuantityExpr::CardTypesInGraveyard(PlayerRef::You)),
                        Quantity::Fixed(_)
                    )]
                ) =>
            {
                format!(
                    "{} as long as {}",
                    static_effect(&s.effect),
                    activation_phrase(&v[0])
                )
            }
            Some(Condition::AtLeast(
                Quantity::Expr(QuantityExpr::LifeOf(PlayerRef::You)),
                Quantity::Fixed(n),
            )) => format!(
                "as long as you have {n} or more life, {}",
                static_effect(&s.effect)
            ),
            // "as long as equipped creature is legendary, it has hexproof"
            // (Champion's Helm).
            Some(c @ Condition::AttachedToMatches(_)) => format!(
                "as long as {}, {}",
                activation_phrase(c),
                static_effect(&s.effect)
            ),
            // "~ gets +2/+2 as long as you have the city's blessing" (CR
            // 702.131c).
            Some(c @ Condition::CitysBlessing) => format!(
                "{} as long as {}",
                static_effect(&s.effect),
                activation_phrase(c)
            ),
            // "~ gets +2/+2 as long as you have no cards in hand" (Gathan
            // Raiders); "as long as ~ is equipped, ~ gets +1/+1".
            Some(c) if activation_phrase(c) == "you have no cards in hand" => format!(
                "{} as long as {}",
                static_effect(&s.effect),
                activation_phrase(c)
            ),
            Some(c)
                if matches!(activation_phrase(c).as_str(), "~ is equipped" | "~ is enchanted") =>
            {
                format!("as long as {}, {}", activation_phrase(c), static_effect(&s.effect))
            }
            // "~ gets +2/+1 as long as you control no untapped lands" (Spur
            // Grappler).
            Some(c) if activation_phrase(c).starts_with("you control no ") => format!(
                "{} as long as {}",
                static_effect(&s.effect),
                activation_phrase(c)
            ),
            Some(c) => format!("<{c:?}> {}", static_effect(&s.effect)),
        },
        Ability::Replacement(r) => match (&r.event, &r.instead) {
            (ReplaceEvent::WouldEnter(f), Effect::Seq(v)) if f.this && devour_text(v).is_some() => {
                devour_text(v).unwrap_or_default()
            }
            (
                ReplaceEvent::WouldEnter(f),
                Effect::If {
                    then,
                    otherwise: Some(_),
                    ..
                },
            ) if f.this
                && matches!(&**then, Effect::Seq(v) if matches!(v.first(), Some(Effect::Sacrifice { .. }))) =>
            {
                let Effect::Seq(v) = &**then else {
                    unreachable!()
                };
                let Some(Effect::Sacrifice {
                    what: ObjectSet::ChosenFrom { filter, count, .. },
                    ..
                }) = v.first()
                else {
                    unreachable!()
                };
                let mut g = filter.clone();
                g.controller = PlayerRel::Any;
                format!(
                    "if ~ would enter, sacrifice {} {} instead. if you do, put ~ onto the battlefield. if you don't, put it into its owner's graveyard",
                    qty(count),
                    filter_phrase(&g, *count != Quantity::Fixed(1))
                )
            }
            (ReplaceEvent::WouldEnter(f), Effect::EntersTapped) if f.this => match &r.condition {
                None => "~ enters tapped".into(),
                Some(c) => format!("~ enters tapped unless {}", unless_phrase(c)),
            },
            (ReplaceEvent::WouldEnter(f), Effect::EntersTapped) => {
                format!("{} enter tapped", group_phrase(f))
            }
            (
                ReplaceEvent::WouldEnter(f),
                Effect::IfDoes {
                    action,
                    otherwise: Some(_),
                    ..
                },
            ) if f.this => match &**action {
                Effect::Pay { cost, .. } => match cost.as_slice() {
                    [CostPart::PayLife(Quantity::Fixed(n))] => {
                        format!("as ~ enters, you may pay {n} life. if you don't, ~ enters tapped")
                    }
                    _ => "<replacement>".into(),
                },
                Effect::Reveal(ObjectSet::ChosenFrom { filter, .. }) => format!(
                    "as ~ enters, you may reveal a {} from your hand. if you don't, ~ enters tapped",
                    card_phrase(filter)
                ),
                _ => "<replacement>".into(),
            },
            (
                ReplaceEvent::WouldEnter(f),
                Effect::EntersWithCounters {
                    counter,
                    amount: Quantity::Expr(QuantityExpr::ColorsSpentToCast(ObjectRef::This)),
                },
            ) if f.this && r.condition.is_none() => format!(
                "~ enters with a {} counter on it for each color of mana spent to cast it",
                counter_word(counter)
            ),
            (
                ReplaceEvent::WouldEnter(f),
                Effect::EntersWithCounters {
                    counter,
                    amount: Quantity::Expr(e),
                },
            ) if f.this && r.condition.is_none() && for_each_text(e).is_some() => format!(
                "~ enters with a {} counter on it for each {}",
                counter_word(counter),
                for_each_text(e).unwrap_or_default()
            ),
            (ReplaceEvent::WouldEnter(f), Effect::EntersWithCounters { counter, amount })
                if f.this =>
            {
                format!(
                    "{}~ {} with {} {} {} on it{}",
                    if r.condition == Some(Condition::Kicked) {
                        "if ~ was kicked, "
                    } else {
                        ""
                    },
                    if r.condition == Some(Condition::Escaped) {
                        "escapes"
                    } else {
                        "enters"
                    },
                    qty(amount),
                    counter_word(counter),
                    plural_word("counter", amount),
                    match &r.condition {
                        Some(Condition::Kicked | Condition::Escaped) | None => String::new(),
                        Some(c) => format!(" if {}", activation_phrase(c)),
                    }
                )
            }
            // Metallic Mimic.
            (
                ReplaceEvent::WouldEnter(f),
                Effect::EntersWithCounters {
                    counter,
                    amount: Quantity::Fixed(1),
                },
            ) if !f.this && r.condition.is_none() => {
                let mut g = f.clone();
                g.other = false;
                format!(
                    "each {}{} enters with an additional {} counter on it",
                    if f.other { "other " } else { "" },
                    filter_phrase(&g, false),
                    counter_word(counter)
                )
            }
            (
                ReplaceEvent::WouldGoToGraveyard(f),
                Effect::Exile {
                    what: ObjectSet::One(ObjectRef::Triggering),
                    ..
                },
            ) if f.zone == Some(crate::ir::ZoneName::Battlefield) && r.condition.is_none() => {
                let mut g = f.clone();
                g.zone = None;
                if g.this {
                    "if ~ would die, exile it instead".into()
                } else {
                    format!("if a {} would die, exile it instead", filter_phrase(&g, false))
                }
            }
            (
                ReplaceEvent::WouldGoToGraveyard(f),
                Effect::Exile {
                    what: ObjectSet::One(ObjectRef::Triggering),
                    ..
                },
            ) if f.this && r.condition.is_none() => {
                "if ~ would be put into a graveyard from anywhere, exile it instead".into()
            }
            (ReplaceEvent::WouldGoToGraveyard(f), e)
                if f.this
                    && r.condition.is_none()
                    && *e == crate::ir::shuffle_into_library_instead() =>
            {
                "if ~ would be put into a graveyard from anywhere, reveal ~ and shuffle it into its owner's library instead".into()
            }
            (
                ReplaceEvent::WouldGoToGraveyard(f),
                Effect::Exile {
                    what: ObjectSet::One(ObjectRef::Triggering),
                    ..
                },
            ) if f.dealt_damage_by_this && r.condition.is_none() => {
                "if a creature dealt damage by ~ this turn would die, exile it instead".into()
            }
            _ => "<replacement>".into(),
        },
        Ability::Escape(e) => format!("<escape {}>", e.function),
        Ability::OpeningHand(o)
            if !o.not_starting_player
                && o.effect
                    == Effect::Move {
                        what: ObjectSet::One(ObjectRef::This),
                        to: Destination::Battlefield,
                        under_owners: false,
                    } =>
        {
            "if ~ is in your opening hand, you may begin the game with it on the battlefield".into()
        }
        // Chancellor of the Tangle.
        Ability::OpeningHand(o)
            if !o.not_starting_player
                && let Effect::Seq(v) = &o.effect
                && let [
                    Effect::Reveal(ObjectSet::One(ObjectRef::This)),
                    Effect::Delayed {
                        at: at @ Trigger::BeginningOf { .. },
                        effect: e,
                        about: None,
                    },
                ] = v.as_slice()
                && let Some(rest) = trigger(at)
                    .strip_prefix("at the beginning of your precombat main phase")
                    .map(str::to_owned) =>
        {
            format!(
                "you may reveal ~ from your opening hand. if you do, at the beginning of your first main phase of the game{rest}, {}",
                effect(e, &[])
            )
        }
        Ability::OpeningHand(_) => "<opening hand>".into(),
        Ability::AsEnters {
            choose: ChoiceSpec::ColorOtherThan(l),
            ..
        } => format!("as ~ enters, choose a color other than {}", color_word(l)),
        Ability::AsEnters { choose, .. } => format!(
            "as ~ enters, choose {}",
            match choose {
                ChoiceSpec::CreatureType => "a creature type",
                ChoiceSpec::Color => "a color",
                ChoiceSpec::Opponent => "an opponent",
                ChoiceSpec::CardName => "a card name",
                ChoiceSpec::NonlandCardName => "a nonland card name",
                ChoiceSpec::Number { .. } | ChoiceSpec::LifeAmount => "a number",
                ChoiceSpec::PlayerMostLife => "a player with the most life",
                ChoiceSpec::ColorOtherThan(_) => "a color other than <color>",
                ChoiceSpec::ColorOrColorless => "colorless or a color",
                ChoiceSpec::BasicLandType => "a basic land type",
                ChoiceSpec::Named(_) => "<one of several options>",
            }
        ),
    }
}

pub fn counter_word(k: &CounterKind) -> String {
    match k {
        CounterKind::PlusOne => "+1/+1".into(),
        CounterKind::MinusOne => "-1/-1".into(),
        CounterKind::MinusZeroOne => "-0/-1".into(),
        CounterKind::PlusOneZero => "+1/+0".into(),
        CounterKind::PlusZeroOne => "+0/+1".into(),
        k if k.keyword().is_some() => k.keyword().map(|kw| keyword(&kw)).unwrap_or_default(),
        other => format!("{other:?}").to_lowercase(),
    }
}

fn keyword(k: &Keyword) -> String {
    match k {
        Keyword::Deathtouch => "deathtouch".into(),
        Keyword::Defender => "defender".into(),
        Keyword::DoubleStrike => "double strike".into(),
        Keyword::FirstStrike => "first strike".into(),
        Keyword::Flash => "flash".into(),
        Keyword::Flying => "flying".into(),
        Keyword::Haste => "haste".into(),
        Keyword::Hexproof => "hexproof".into(),
        Keyword::Indestructible => "indestructible".into(),
        Keyword::Lifelink => "lifelink".into(),
        Keyword::Menace => "menace".into(),
        Keyword::Reach => "reach".into(),
        Keyword::Shroud => "shroud".into(),
        Keyword::Trample => "trample".into(),
        Keyword::Vigilance => "vigilance".into(),
        Keyword::Ward(c) => format!("ward {}", costs(c)),
        Keyword::CumulativeUpkeep(c) => match c.as_slice() {
            [CostPart::PayLife(Quantity::Fixed(n))] => format!("cumulative upkeep—pay {n} life"),
            _ => format!("cumulative upkeep {}", costs(c)),
        },
        Keyword::Storm => "storm".into(),
        Keyword::Conspire => "conspire".into(),
        Keyword::Undaunted => "undaunted".into(),
        Keyword::Dethrone => "dethrone".into(),
        Keyword::Increment => "increment".into(),
        Keyword::Provoke => "provoke".into(),
        Keyword::SplitSecond => "split second".into(),
        Keyword::Bargain => "bargain".into(),
        Keyword::Gift => "gift".into(),
        Keyword::Kicker(c) => format!("kicker {}", costs(c)),
        Keyword::Buyback(c) => format!("buyback {}", costs(c)),
        Keyword::Splice { onto, cost } => format!("splice onto {onto} {}", costs(cost)),
        Keyword::HexproofFrom(c) => format!("hexproof from {c}"),
        Keyword::Dash(c) => format!("dash {}", costs(c)),
        Keyword::MoreThanMeetsTheEye(c) => format!("more than meets the eye {}", costs(c)),
        Keyword::Disturb(c) => format!("disturb {}", costs(c)),
        Keyword::LivingMetal => "living metal".into(),
        Keyword::Warp(c) => format!("warp {}", costs(c)),
        Keyword::Blitz(c) => format!("blitz {}", costs(c)),
        Keyword::Surge(c) => format!("surge {}", costs(c)),
        Keyword::Scavenge(c) => format!("scavenge {}", costs(c)),
        Keyword::Phasing => "phasing".into(),
        Keyword::EntersPrepared => "~ enters prepared".into(),
        Keyword::Morph(c) => format!("morph {}", costs(c)),
        Keyword::Megamorph(c) => format!("megamorph {}", costs(c)),
        Keyword::Disguise(c) => format!("disguise {}", costs(c)),
        Keyword::JumpStart => "jump-start".into(),
        Keyword::Flashback(c) => format!("flashback {}", costs(c)),
        Keyword::Harmonize(c) => format!("harmonize {}", costs(c)),
        Keyword::Emerge(c) => format!("emerge {}", costs(c)),
        Keyword::Spectacle(c) => format!("spectacle {}", costs(c)),
        Keyword::CantBeBlocked => "~ can't be blocked".into(),
        Keyword::CantBlock => "~ can't block".into(),
        Keyword::CantAttack => "~ can't attack".into(),
        Keyword::CanBlockOnlyFlying => "~ can block only creatures with flying".into(),
        Keyword::CanBlockAdditional => "~ can block an additional creature each combat".into(),
        Keyword::CanBlockAnyNumber => "~ can block any number of creatures".into(),
        Keyword::AttacksEachCombat => "~ attacks each combat if able".into(),
        Keyword::Fear => "fear".into(),
        Keyword::Exalted => "exalted".into(),
        Keyword::BattleCry => "battle cry".into(),
        Keyword::Riot => "riot".into(),
        Keyword::Unleash => "unleash".into(),
        Keyword::Extort => "extort".into(),
        Keyword::Changeling => "changeling".into(),
        Keyword::Undying => "undying".into(),
        Keyword::Cascade => "cascade".into(),
        Keyword::Typecycling { cost, filter } => {
            let kind = if filter.supertypes == ["basic"] {
                "basic land".to_owned()
            } else if filter.subtypes.len() == 1 && filter.types.is_empty() {
                filter.subtypes[0].to_lowercase()
            } else {
                filter
                    .subtypes
                    .first()
                    .map_or_else(String::new, |s| s.to_lowercase())
            };
            format!("{kind}cycling {}", costs(cost))
        }
        Keyword::Bushido(n) => format!("bushido {n}"),
        Keyword::Frenzy(n) => format!("frenzy {n}"),
        Keyword::Graft(n) => format!("graft {n}"),
        Keyword::Dredge(n) => format!("dredge {n}"),
        Keyword::Rampage(n) => format!("rampage {n}"),
        Keyword::Backup(n) => format!("backup {n}"),
        Keyword::ForMirrodin => "for mirrodin!".into(),
        Keyword::Reinforce { n, cost } => format!("reinforce {n}—{}", costs(cost)),
        Keyword::Myriad => "myriad".into(),
        Keyword::Fuse => "fuse".into(),
        Keyword::Aftermath => "aftermath".into(),
        Keyword::Ingest => "ingest".into(),
        Keyword::Sunburst => "sunburst".into(),
        Keyword::Unearth(c) => format!("unearth {}", costs(c)),
        Keyword::Encore(c) => format!("encore {}", costs(c)),
        Keyword::Embalm(c) => format!("embalm {}", costs(c)),
        Keyword::Transfigure(c) => format!("transfigure {}", costs(c)),
        Keyword::Eternalize(c) => format!("eternalize {}", costs(c)),
        Keyword::Afterlife(n) => format!("afterlife {n}"),
        Keyword::Mobilize(n) => format!("mobilize {n}"),
        Keyword::Evolve => "evolve".into(),
        Keyword::Fading(n) => format!("fading {n}"),
        Keyword::Afflict(n) => format!("afflict {n}"),
        Keyword::Training => "training".into(),
        Keyword::Exploit => "exploit".into(),
        Keyword::Melee => "melee".into(),
        Keyword::Enlist => "enlist".into(),
        Keyword::Renown(n) => format!("renown {n}"),
        Keyword::Daybound => "daybound".into(),
        Keyword::Nightbound => "nightbound".into(),
        Keyword::Mentor => "mentor".into(),
        Keyword::Bloodthirst(n) => format!("bloodthirst {n}"),
        Keyword::Annihilator(n) => format!("annihilator {n}"),
        Keyword::Fabricate(n) => format!("fabricate {n}"),
        Keyword::LivingWeapon => "living weapon".into(),
        Keyword::JobSelect => "job select".into(),
        Keyword::Rebound => "rebound".into(),
        Keyword::MayCastAsThoughFlash => "you may cast ~ as though it had flash".into(),
        Keyword::Delve => "delve".into(),
        Keyword::Soulshift(n) => format!("soulshift {n}"),
        Keyword::Madness(c) => format!("madness {}", costs(c)),
        Keyword::Modular(n) => format!("modular {n}"),
        Keyword::Retrace => "retrace".into(),
        Keyword::Foretell(c) => format!("foretell {}", costs(c)),
        Keyword::Plot(c) => format!("plot {}", costs(c)),
        Keyword::Ninjutsu(c) => format!("ninjutsu {}", costs(c)),
        Keyword::Outlast(c) => format!("outlast {}", costs(c)),
        Keyword::Offspring(c) => format!("offspring {}", costs(c)),
        Keyword::Squad(c) => format!("squad {}", costs(c)),
        Keyword::Multikicker(c) => format!("multikicker {}", costs(c)),
        Keyword::Replicate(c) => format!("replicate {}", costs(c)),
        Keyword::Escalate(c) => format!("escalate {}", costs(c)),
        Keyword::Entwine(c) => format!("entwine {}", costs(c)),
        Keyword::Sneak(c) => format!("sneak {}", costs(c)),
        Keyword::Suspend { time, cost } => format!("suspend {time}—{}", costs(cost)),
        Keyword::Echo(c) => format!("echo {}", costs(c)),
        Keyword::FlashSurcharge(c) => format!(
            "you may cast ~ as though it had flash if you pay {} more to cast it",
            costs(c)
        ),
        Keyword::Flanking => "flanking".into(),
        Keyword::Infect => "infect".into(),
        Keyword::Wither => "wither".into(),
        Keyword::Toxic(n) => format!("toxic {n}"),
        Keyword::Ascend => "ascend".into(),
        Keyword::StartYourEngines => "start your engines!".into(),
        Keyword::Casualty(n) => format!("casualty {n}"),
        Keyword::Persist => "persist".into(),
        Keyword::Intimidate => "intimidate".into(),
        Keyword::Shadow => "shadow".into(),
        Keyword::Horsemanship => "horsemanship".into(),
        Keyword::Skulk => "skulk".into(),
        Keyword::Landwalk(t) => format!("{}walk", t.to_lowercase()),
        Keyword::Convoke => "convoke".into(),
        Keyword::Devoid => "devoid".into(),
        Keyword::Improvise => "improvise".into(),
        Keyword::Partner => "partner".into(),
        Keyword::PartnerWith(n) => format!("partner with {n}"),
        Keyword::Deckbuilding(text) => text.clone(),
        Keyword::Protection(f)
            if *f
                == ObjectFilter {
                    multicolored: true,
                    ..ObjectFilter::default()
                } =>
        {
            "protection from multicolored".into()
        }
        Keyword::Protection(f) if f.color.is_none() => {
            format!("protection from {}", filter_phrase(f, true))
        }
        Keyword::Protection(f) if f.color.as_deref() == Some("WUBRG") => {
            "protection from each color".into()
        }
        Keyword::Protection(f) => format!(
            "protection from {}",
            color_word(f.color.as_deref().unwrap_or(""))
        ),
        Keyword::Equip(c) => format!("equip {}", costs(c)),
        Keyword::EquipOncePerTurn(c) => {
            format!("equip {}. activate only once each turn", costs(c))
        }
        Keyword::EquipWorthy(c) => format!("equip worthy {}", costs(c)),
        Keyword::EquipLegendary(c) => format!("equip legendary creature {}", costs(c)),
        Keyword::Vanishing(Some(n)) => format!("vanishing {n}"),
        Keyword::Vanishing(None) => "vanishing".into(),
        Keyword::Cipher => "cipher".into(),
        Keyword::Soulbond => "soulbond".into(),
        Keyword::Prowess => "prowess".into(),
        Keyword::Cycling(c) => format!("cycling {}", costs(c)),
        Keyword::Transmute(c) => format!("transmute {}", costs(c)),
        Keyword::Escape(c) => format!("escape—{}", costs(c)),
        Keyword::Reconfigure(c) => format!("reconfigure {}", costs(c)),
        Keyword::Enchant(TargetKind::Player(PlayerRel::Opponent)) => "enchant opponent".into(),
        Keyword::Enchant(TargetKind::Player(_)) => "enchant player".into(),
        Keyword::Enchant(TargetKind::Object(f)) => format!("enchant {}", filter_phrase(f, false)),
        Keyword::Enchant(k) => format!("enchant <{k:?}>"),
    }
}

/// "a, b, or c" (CR-style lists), "a or b".
fn or_list(items: impl IntoIterator<Item = String>) -> String {
    let items: Vec<String> = items.into_iter().collect();
    match items.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a} or {b}"),
        [rest @ .., last] => format!("{}, or {last}", rest.join(", ")),
    }
}

/// Color letters as words: "white", "white or blue".
fn colors_word(c: &str) -> String {
    or_list(c.chars().map(|ch| color_word(&ch.to_string()).to_owned()))
}

fn color_word(c: &str) -> &'static str {
    match c {
        "W" => "white",
        "U" => "blue",
        "B" => "black",
        "R" => "red",
        "G" => "green",
        _ => "?",
    }
}

fn costs(c: &[CostPart]) -> String {
    c.iter()
        .map(|p| match p {
            CostPart::Mana(m) => m.to_lowercase(),
            CostPart::ManaRepeated {
                mana,
                times: Quantity::Expr(e),
            } if for_each_text(e).is_some() => format!(
                "{} for each {}",
                mana.to_lowercase(),
                for_each_text(e).unwrap_or_default()
            ),
            CostPart::Tap => "{t}".into(),
            CostPart::Untap => "{q}".into(),
            CostPart::TapAttached => "tap enchanted creature".into(),
            CostPart::Exert => "exert ~".into(),
            CostPart::PayLife(Quantity::Expr(QuantityExpr::CommanderIdentityColors)) => {
                "pay life equal to the number of colors in your commanders' color identity".into()
            }
            CostPart::PayLife(q) => format!("pay {} life", qty(q)),
            CostPart::PayEnergy(Quantity::Fixed(n)) => {
                format!("pay {}", "{e}".repeat(usize::try_from(*n).unwrap_or(0)))
            }
            CostPart::Loyalty(n) if *n > 0 => format!("+{n}"),
            CostPart::Loyalty(n) if *n < 0 => format!("−{}", n.unsigned_abs()),
            CostPart::Loyalty(_) => "0".into(),
            CostPart::LoyaltyX => "−x".into(),
            // "Evoke—Exile a red card from your hand" (Fury).
            CostPart::ExileFromHand(f) => format!(
                "exile a {} card from your hand",
                filter_phrase(f, false).replace(" permanent", "")
            ),
            CostPart::ExileFromGraveyard {
                count,
                other: false,
                filter,
            } => format!(
                "exile {} {}{} from your graveyard",
                qty(&Quantity::Fixed(i64::from(*count))),
                filter.as_ref().map_or(String::new(), |f| format!(
                    "{} ",
                    filter_phrase(f, false).replace(" permanent", "")
                )),
                if *count == 1 { "card" } else { "cards" }
            ),
            // "exile three other cards from your graveyard" (escape).
            CostPart::ExileFromGraveyard {
                count,
                other: true,
                filter,
            } => format!(
                "exile {} other {}{} from your graveyard",
                qty(&Quantity::Fixed(i64::from(*count))),
                filter.as_ref().map_or(String::new(), |f| format!(
                    "{} ",
                    filter_phrase(f, false).replace(" permanent", "")
                )),
                if *count == 1 { "card" } else { "cards" }
            ),
            CostPart::Sacrifice(ObjectSet::One(ObjectRef::This)) => "sacrifice ~".into(),
            CostPart::PutCounters { counter, amount } => format!(
                "put {} {} {} on ~",
                qty(&Quantity::Fixed(i64::from(*amount))),
                counter_word(counter),
                if *amount == 1 { "counter" } else { "counters" }
            ),
            CostPart::Blight(n) => format!("blight {n}"),
            CostPart::RemoveCountersAmong { filter, amount } => format!(
                "remove {} {} from among {}",
                qty(&Quantity::Fixed(i64::from(*amount))),
                if *amount == 1 { "counter" } else { "counters" },
                filter_phrase(filter, true)
            ),
            CostPart::RemoveXCounters {
                counter,
                any_number,
            } => format!(
                "remove {} {} counters from ~",
                if *any_number { "any number of" } else { "x" },
                counter_word(counter)
            ),
            CostPart::RemoveCounters { counter, amount } => format!(
                "remove {} {} {} from ~",
                qty(&Quantity::Fixed(i64::from(*amount))),
                counter_word(counter),
                if *amount == 1 { "counter" } else { "counters" }
            ),
            CostPart::Sacrifice(ObjectSet::ChosenFrom {
                filter,
                count: Quantity::Fixed(1),
                ..
            }) if filter.other => format!("sacrifice {}", filter_phrase(filter, false)),
            CostPart::Sacrifice(ObjectSet::ChosenFrom {
                filter,
                count: Quantity::Fixed(1),
                ..
            }) => format!("sacrifice a {}", filter_phrase(filter, false)),
            CostPart::TapUntapped { what, count: 1 } => {
                format!("tap an untapped {}", filter_phrase(what, false))
            }
            CostPart::TapUntapped { what, count } => {
                format!("tap {count} untapped {}", filter_phrase(what, true))
            }
            CostPart::ExileSelf => "exile ~ from your graveyard".into(),
            CostPart::Exile { what, .. } if what.this => "exile ~".into(),
            CostPart::ReturnToHand { what, count: 1 } if what.other => {
                let mut g = what.clone();
                g.other = false;
                format!(
                    "return another {} to its owner's hand",
                    filter_phrase(&g, false)
                )
            }
            CostPart::ReturnToHand { what, count: 1 } => {
                format!(
                    "return a {} to its owner's hand",
                    filter_phrase(what, false)
                )
            }
            CostPart::ReturnToHand { what, count } => format!(
                "return {count} {} to their owner's hand",
                filter_phrase(what, true)
            ),
            CostPart::Sacrifice(ObjectSet::ChosenFrom { filter, count, .. }) => {
                format!("sacrifice {} {}", qty(count), filter_phrase(filter, true))
            }
            CostPart::SacrificeDifferentNames { what, count } => format!(
                "sacrifice {} {} with different names",
                qty(&Quantity::Fixed(i64::from(*count))),
                filter_phrase(what, true)
            ),
            CostPart::Discard(DiscardSpec::Hand) => "discard your hand".into(),
            CostPart::Discard(DiscardSpec::Chosen { filter, .. }) if filter.this => {
                "discard ~".into()
            }
            // "discard a land card" (Fallow Wurm).
            CostPart::Discard(DiscardSpec::Chosen {
                count: Quantity::Fixed(1),
                filter,
            }) if *filter != ObjectFilter::default() => {
                let p = card_phrase(filter);
                format!("discard {} {p}", article(&p))
            }
            CostPart::Discard(DiscardSpec::Chosen { count, .. }) => {
                format!("discard {} {}", qty(count), plural_word("card", count))
            }
            CostPart::Discard(DiscardSpec::Random(count)) => {
                format!(
                    "discard {} {} at random",
                    qty(count),
                    plural_word("card", count)
                )
            }
            other => format!("<{other:?}>"),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Impulse draw from any library, a counted number of cards, or "until
/// your next end step" (its own frame: `effect` recurses).
#[inline(never)]
fn impulse_text(v: &[Effect], t: &[TargetSpec]) -> String {
    let (
        Effect::Exile {
            what: ObjectSet::TopOfLibrary { owner, count },
            ..
        },
        Effect::MayPlay {
            any_mana,
            until_next_turn,
            until_end_step,
            free,
            ..
        },
    ) = (&v[0], &v[1])
    else {
        return String::new();
    };
    let lib = match owner {
        PlayerRef::You => "your library".to_owned(),
        p => format!("{}'s library", player(p, t)),
    };
    let (head, them) = match count {
        Quantity::Fixed(1) => (format!("exile the top card of {lib}"), "it"),
        Quantity::Fixed(n) => (format!("exile the top {n} cards of {lib}"), "them"),
        q => (
            format!(
                "exile cards equal to {} from the top of {lib}",
                equal_qty(q).unwrap_or_default()
            ),
            "them",
        ),
    };
    let when = if *until_end_step {
        "until your next end step, you may play"
    } else if *until_next_turn {
        "until the end of your next turn, you may play"
    } else {
        "until end of turn, you may play"
    };
    let spend = if *any_mana {
        if them == "it" {
            ", and mana of any type can be spent to cast that spell"
        } else {
            ", and mana of any type can be spent to cast those spells"
        }
    } else {
        ""
    };
    let free = match (*free, them) {
        (false, _) => "",
        (true, "it") => " without paying its mana cost",
        (true, _) => " without paying their mana costs",
    };
    format!("{head}. {when} {them}{free}{spend}")
}

fn qty(q: &Quantity) -> String {
    match q {
        Quantity::Fixed(n) => n.to_string(),
        Quantity::Expr(QuantityExpr::X) => "x".into(),
        // "loses that much life": the trigger event's amount.
        Quantity::Expr(QuantityExpr::TriggeringAmount) => "that much".into(),
        // "mills twice x cards" (Drown in Dreams).
        Quantity::Expr(QuantityExpr::Times(q, 2)) if **q == Quantity::Expr(QuantityExpr::X) => {
            "twice x".into()
        }
        Quantity::Expr(e) => format!("<{e:?}>"),
    }
}

/// "+2/+2", "+x/+0", "+x/+x": a pump's change.
fn pt_text(power: &Quantity, toughness: &Quantity) -> Option<String> {
    Some(match (power, toughness) {
        (Quantity::Fixed(p), Quantity::Fixed(t)) => format!("{p:+}/{t:+}"),
        (Quantity::Expr(QuantityExpr::X), Quantity::Fixed(0)) => "+x/+0".into(),
        (Quantity::Expr(QuantityExpr::X), Quantity::Expr(QuantityExpr::X)) => "+x/+x".into(),
        (Quantity::Expr(QuantityExpr::Neg(a)), Quantity::Expr(QuantityExpr::Neg(b)))
            if matches!(**a, Quantity::Expr(QuantityExpr::X))
                && matches!(**b, Quantity::Expr(QuantityExpr::X)) =>
        {
            "-x/-x".into()
        }
        _ => return None,
    })
}

/// A pump of N/M per thing counted: (N, M, what "for each" counts).
fn pump_per(power: &Quantity, toughness: &Quantity) -> Option<(i64, i64, String)> {
    fn per(q: &Quantity) -> Option<(Option<&Quantity>, i64)> {
        match q {
            Quantity::Expr(QuantityExpr::Times(c, n)) => Some((Some(&**c), *n)),
            Quantity::Fixed(0) => Some((None, 0)),
            _ => None,
        }
    }
    let ((a, p), (b, t)) = (per(power)?, per(toughness)?);
    let counted = match (a, b) {
        (Some(a), Some(b)) if a == b => a,
        (Some(a), None) | (None, Some(a)) => a,
        _ => return None,
    };
    Some((p, t, for_each_text_q(counted)?))
}

/// The objects a pump or keyword grant affects.
fn pump_target(e: &Effect) -> Option<&ObjectSet> {
    match e {
        Effect::Pump { what, .. } | Effect::GainKeyword { what, .. } => Some(what),
        _ => None,
    }
}

/// "flying, vigilance, and lifelink": keyword grants all to `what`.
fn gained_keywords(v: &[Effect], what: Option<&ObjectSet>) -> Option<String> {
    let what = what?;
    let words: Vec<String> = v
        .iter()
        .map(|e| match e {
            Effect::GainKeyword {
                what: w,
                keyword: k,
            } if w == what => Some(keyword(k)),
            _ => None,
        })
        .collect::<Option<_>>()?;
    Some(match words.as_slice() {
        [one] => one.clone(),
        [a, b] => format!("{a} and {b}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
        [] => return None,
    })
}

/// "sacrifices a creature of their choice" (another player's edict).
fn sacrifices(e: &Effect) -> String {
    match e {
        Effect::Sacrifice {
            what:
                ObjectSet::ChosenFrom {
                    filter,
                    count: Quantity::Fixed(n),
                    ..
                },
            ..
        } => {
            if *n == 1 {
                format!(
                    "sacrifices a {} of their choice",
                    filter_phrase(filter, false)
                )
            } else {
                format!(
                    "sacrifices {n} {} of their choice",
                    filter_phrase(filter, true)
                )
            }
        }
        _ => String::new(),
    }
}

/// The phrase after "equal to" for the quantities `parse::equal_qty` reads.
fn equal_qty(q: &Quantity) -> Option<String> {
    let Quantity::Expr(e) = q else {
        return None;
    };
    let of = |o: &ObjectRef, stat: &str| match o {
        ObjectRef::Remembered(n) if n == "sacrificed" => {
            Some(format!("the sacrificed creature's {stat}"))
        }
        ObjectRef::This => Some(format!("~'s {stat}")),
        // A reflexive trigger's sacrificed object (CR 603.12, Tip the Scales).
        ObjectRef::Target(_) | ObjectRef::Triggering => Some(format!("its {stat}")),
        ObjectRef::Remembered(n) if n == "became" => Some(format!("its {stat}")),
        _ => None,
    };
    match e {
        QuantityExpr::Var(n) if n == "life_lost" => Some("the life lost this way".into()),
        QuantityExpr::ManaValueOf(ObjectRef::Remembered(n)) if n == "exiled" => {
            Some("the mana value of the exiled card".into())
        }
        QuantityExpr::PowerOf(o) => of(o, "power"),
        QuantityExpr::ToughnessOf(o) => of(o, "toughness"),
        QuantityExpr::ManaValueOf(o) => of(o, "mana value"),
        QuantityExpr::CardsInHand(PlayerRef::You) => {
            Some("the number of cards in your hand".into())
        }
        QuantityExpr::CardsInHand(PlayerRef::Target(_)) => {
            Some("the number of cards in that player's hand".into())
        }
        QuantityExpr::CountersOn {
            what: ObjectRef::This,
            counter: CounterKind::PlusOne,
        } => Some("the number of +1/+1 counters on ~".into()),
        QuantityExpr::Opponents => Some("the number of opponents you have".into()),
        QuantityExpr::Domain => {
            Some("the number of basic land types among lands you control".into())
        }
        QuantityExpr::SpellsCastThisTurn {
            by: PlayerRel::You,
            color: None,
            types,
        } if types == &["instant", "sorcery"] => {
            Some("the number of instant and sorcery spells you've cast this turn".into())
        }
        QuantityExpr::Plus(q, n) if *n > 0 => Some(format!("{n} plus {}", equal_qty(q)?)),
        QuantityExpr::GreatestPower {
            filter: f,
            except: None,
        } => Some(format!(
            "the greatest power among {}",
            filter_phrase(f, true)
        )),
        QuantityExpr::LifeOf(PlayerRef::You) => Some("your life total".into()),
        // "the number of creatures on the battlefield": a plain kind, anyone's.
        QuantityExpr::Count(f)
            if f.zone.is_none()
                && *f
                    == ObjectFilter {
                        types: f.types.clone(),
                        subtypes: f.subtypes.clone(),
                        ..ObjectFilter::default()
                    } =>
        {
            Some(format!(
                "the number of {} on the battlefield",
                filter_phrase(f, true)
            ))
        }
        // "the number of creatures you control"; cards elsewhere.
        QuantityExpr::Count(f) if f.zone.is_none() => {
            Some(format!("the number of {}", filter_phrase(f, true)))
        }
        QuantityExpr::Count(f) => Some(format!("the number of {}", card_phrase_n(f, true))),
        _ => None,
    }
}

fn plural_word(w: &str, q: &Quantity) -> String {
    if matches!(q, Quantity::Fixed(1)) {
        w.to_owned()
    } else {
        format!("{w}s")
    }
}

/// "another nonland creature you control", "artifact or enchantment", "creatures".
/// "[instant and sorcery / aura and equipment / blue] spells" plus a
/// trailing " with power 4 or greater" qualifier.
fn spell_kinds(spells: &ObjectFilter) -> (String, String) {
    let mut g = spells.clone();
    g.controller = PlayerRel::Any;
    let qualifier = match (
        g.min_power.take(),
        g.max_power.take(),
        g.min_mana_value.take(),
        g.max_mana_value.take(),
    ) {
        (Some(n), None, None, None) => format!(" with power {n} or greater"),
        (None, Some(n), None, None) => format!(" with power {n} or less"),
        (None, None, Some(n), None) => format!(" with mana value {n} or greater"),
        (None, None, None, Some(n)) => format!(" with mana value {n} or less"),
        _ => String::new(),
    };
    let adj = if g.types.len() == 2 && g.color.is_none() && g.not_types.is_empty() {
        format!("{} and {}", g.types[0], g.types[1])
    } else if g.subtypes.len() == 2 && g.types.is_empty() && g.color.is_none() {
        format!("{} and {}", g.subtypes[0], g.subtypes[1])
    } else {
        spell_adjectives(&g)
    };
    (adj, qualifier)
}

/// The quantity after "equal to" in a search (Yisan, Vivien on the Hunt).
fn equal_phrase(q: &Quantity) -> String {
    match q {
        Quantity::Expr(QuantityExpr::CountersOn {
            what: ObjectRef::This,
            counter,
        }) => format!("the number of {} counters on ~", counter_word(counter)),
        Quantity::Expr(QuantityExpr::ManaValueOf(ObjectRef::Remembered(n)))
            if n == "sacrificed" =>
        {
            "the sacrificed creature's mana value".into()
        }
        other => format!("<{other:?}>"),
    }
}

fn number_word(n: u32) -> String {
    [
        "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    ]
    .get(n as usize)
    .map_or_else(|| n.to_string(), |w| (*w).to_owned())
}

pub(crate) fn filter_phrase(f: &ObjectFilter, plural: bool) -> String {
    if f.this {
        return "~".into();
    }
    if f.same_name {
        // "other creatures named ~ you control" (Seven Dwarves).
        let yours = f.controller == PlayerRel::You;
        let g = ObjectFilter {
            same_name: false,
            controller: if yours { PlayerRel::Any } else { f.controller },
            ..f.clone()
        };
        return format!(
            "{} named ~{}",
            filter_phrase(&g, plural),
            if yours { " you control" } else { "" }
        );
    }
    if f.ring_bearer {
        return "your ring-bearer".into();
    }
    // "Equipment attached to it" (Loxodon Punisher).
    if f.attached_to_this {
        let g = ObjectFilter {
            attached_to_this: false,
            ..f.clone()
        };
        return format!("{} attached to it", filter_phrase(&g, plural));
    }
    // "target enchanted permanent": one with an Aura attached (CR 303.4b).
    if f.enchanted {
        let g = ObjectFilter {
            enchanted: false,
            ..f.clone()
        };
        let rest = filter_phrase(&g, plural);
        return format!("enchanted {rest}");
    }
    // "enchanted creature" / "equipped creature" (the lint reads them alike).
    if f.attached && f.types == ["creature"] {
        return "enchanted creature".into();
    }
    if f.attached && f.types.len() <= 1 {
        return format!(
            "enchanted {}",
            f.types.first().map_or("permanent", String::as_str)
        );
    }
    let mut words: Vec<String> = Vec::new();
    if f.other || f.not_target.is_some() || f.not_triggering {
        words.push(if plural { "other" } else { "another" }.into());
    }
    if f.attacking {
        words.push("attacking".into());
    }
    if f.blocking {
        words.push("blocking".into());
    }
    if f.attacking_or_blocking {
        words.push("attacking or blocking".into());
    }
    match f.tapped {
        Some(true) => words.push("tapped".into()),
        Some(false) => words.push("untapped".into()),
        None => {}
    }
    for s in &f.supertypes {
        words.push(s.clone());
    }
    for s in &f.not_supertypes {
        words.push(format!("non{s}"));
    }
    if let Some(c) = &f.color {
        words.push(colors_word(c));
    }
    for t in &f.not_types {
        words.push(format!("non{t}"));
    }
    // "non-Vampire" (CR 205.3).
    for t in &f.not_subtypes {
        words.push(format!("non-{t}"));
    }
    for t in &f.also_types {
        words.push(t.clone());
    }
    if let Some(c) = &f.not_color {
        let nons: Vec<String> = c
            .chars()
            .map(|ch| format!("non{}", color_word(&ch.to_string())))
            .collect();
        words.push(nons.join(", "));
    }
    if f.token == Some(false) {
        words.push("nontoken".into());
    }
    if f.historic {
        words.push("historic".into());
    }
    if f.colorless {
        words.push("colorless".into());
    }
    if f.multicolored {
        words.push("multicolored".into());
    }
    let s = |t: &str| {
        if plural {
            format!("{t}s")
        } else {
            t.to_owned()
        }
    };
    let sub_word = |t: &str| {
        if t == "Plains" {
            "plains".to_owned()
        } else if matches!(t, "Mine" | "Power-Plant" | "Tower") {
            // "an Urza's Mine" (CR 205.3i).
            format!(
                "urza's {}{}",
                t.to_lowercase(),
                if plural { "s" } else { "" }
            )
        } else if plural {
            crate::parse::creature_type_plural(t)
        } else {
            t.to_lowercase()
        }
    };
    let noun = match f.types.as_slice() {
        // "an artifact or dragon card": a type or a subtype.
        // "instant, sorcery, or wizard": each type and subtype one item.
        [] if f.subtypes.is_empty() && !f.any_of.is_empty() => {
            or_list(f.any_of.iter().flat_map(|g| {
                let bare = ObjectFilter {
                    types: g.types.clone(),
                    subtypes: g.subtypes.clone(),
                    ..ObjectFilter::default()
                };
                if *g == bare && (g.types.is_empty() || g.subtypes.is_empty()) {
                    g.types
                        .iter()
                        .map(|t| s(t))
                        .chain(g.subtypes.iter().map(|t| sub_word(t)))
                        .collect::<Vec<_>>()
                } else {
                    vec![filter_phrase(g, plural)]
                }
            }))
        }
        // "a Forest you control", "Goblins", "skeleton, vampire, or zombie".
        [] if !f.subtypes.is_empty() => or_list(f.subtypes.iter().map(|t| sub_word(t))),
        // "a token" (CR 111.1).
        [] if f.token == Some(true) => s("token"),
        [] => s("permanent"),
        t if t == crate::parse::PERMANENT_TYPES => s("permanent"),
        [one] => s(one),
        // "artifacts and enchantments" (every one of either type).
        [a, b] if plural => format!("{} and {}", s(a), s(b)),
        [a, b] => format!("{} or {}", s(a), s(b)),
        many => {
            let (last, rest) = many.split_last().unwrap_or((&many[0], &[]));
            format!(
                "{}, or {}",
                rest.iter().map(|t| s(t)).collect::<Vec<_>>().join(", "),
                s(last)
            )
        }
    };
    // "goblin creature", "vampire or wizard creature card".
    if !f.types.is_empty() && !f.subtypes.is_empty() {
        words.push(
            f.subtypes
                .iter()
                .map(|t| t.to_lowercase())
                .collect::<Vec<_>>()
                .join(" or "),
        );
    }
    words.push(noun);
    if f.token == Some(true) && (!f.types.is_empty() || !f.subtypes.is_empty()) {
        words.push(if plural { "tokens" } else { "token" }.into());
    }
    match f.controller {
        PlayerRel::You => words.push("you control".into()),
        PlayerRel::Opponent if plural => words.push("your opponents control".into()),
        PlayerRel::Opponent => words.push("an opponent controls".into()),
        PlayerRel::Any => {}
    }
    if f.owner == PlayerRel::You && f.zone.is_none() && f.controller == PlayerRel::Any {
        words.push("you own".into());
    }
    if f.dealt_damage_this_turn {
        words.push("that was dealt damage this turn".into());
    }
    if f.attacked_this_turn {
        words.push("that attacked this turn".into());
    }
    if f.controller_triggering {
        words.push("that player controls".into());
    }
    if f.controller_defending {
        words.push("defending player controls".into());
    }
    if f.chosen_color {
        words.push("of the chosen color".into());
    }
    if f.chosen_subtype.is_some() && !f.not_chosen_subtype {
        words.push("of the chosen type".into());
    }
    if f.not_chosen_subtype {
        words.push("that aren't of the chosen type".into());
    }
    if let Some(m) = mana_value_suffix(f) {
        words.push(m);
    }
    if f.power_above_base {
        words.push(if plural {
            "each with power greater than its base power".into()
        } else {
            "with power greater than its base power".into()
        });
    }
    match (f.min_power, f.max_power) {
        (Some(n), None) => words.push(format!("with power {n} or greater")),
        (None, Some(n)) => words.push(format!("with power {n} or less")),
        _ => {}
    }
    if f.max_power_x {
        words.push("with power x or less".into());
    }
    if f.power_less_than_this {
        words.push("with power less than ~'s power".into());
    }
    if f.max_mana_value_x {
        words.push("with mana value x or less".into());
    }
    if f.mana_value_x {
        words.push("with mana value x".into());
    }
    if f.without_keyword.len() == 1 {
        words.push(format!("without {}", keyword(&f.without_keyword[0])));
    }
    if f.with_keyword.len() == 1 {
        words.push(format!("with {}", keyword(&f.with_keyword[0])));
    }
    if let Some(n) = f.max_toughness {
        words.push(format!("with toughness {n} or less"));
    }
    if let Some(n) = f.min_toughness {
        words.push(format!("with toughness {n} or greater"));
    }
    if f.with_mana_ability {
        words.push("with a mana ability".into());
    }
    if let Some(k) = &f.with_counter {
        words.push(format!("with a {} counter on it", counter_word(k)));
    }
    words.join(" ")
}

/// "with mana value 3 or less".
fn mana_value_suffix(f: &ObjectFilter) -> Option<String> {
    match (f.min_mana_value, f.max_mana_value) {
        (None, Some(n)) => Some(format!("with mana value {n} or less")),
        (Some(n), None) => Some(format!("with mana value {n} or greater")),
        _ => None,
    }
}

/// The words before "spell": "noncreature", "black permanent", "".
fn spell_adjectives(f: &ObjectFilter) -> String {
    let a = filter_phrase(f, false);
    if f.types.is_empty() {
        a.strip_suffix("permanent").unwrap_or(&a).trim().to_owned()
    } else {
        a
    }
}

/// "green card", "artifact card", "card of the chosen type": a card noun phrase.
fn card_phrase(f: &ObjectFilter) -> String {
    card_phrase_n(f, false)
}

/// [`card_phrase`], singular or plural: "creature cards with mana value 1 or less".
fn card_phrase_n(f: &ObjectFilter, plural: bool) -> String {
    let mut g = f.clone();
    g.min_mana_value = None;
    g.max_mana_value = None;
    // Qualifiers after the noun: "creature card with power 2 or less".
    let mut after: Vec<String> = Vec::new();
    if g.chosen_subtype.take().is_some() {
        after.push("of the chosen type".into());
    }
    match (g.min_power.take(), g.max_power.take()) {
        (Some(n), None) => after.push(format!("with power {n} or greater")),
        (None, Some(n)) => after.push(format!("with power {n} or less")),
        (a, b) => {
            g.min_power = a;
            g.max_power = b;
        }
    }
    if std::mem::take(&mut g.max_power_x) {
        after.push("with power x or less".into());
    }
    if std::mem::take(&mut g.max_mana_value_x) {
        after.push("with mana value x or less".into());
    }
    if std::mem::take(&mut g.mana_value_x) {
        after.push("with mana value x".into());
    }
    if let Some(q) = g.mana_value_is.take() {
        after.push(format!("with mana value equal to {}", equal_phrase(&q)));
    }
    if g.with_keyword.len() == 1 {
        after.push(format!("with {}", keyword(&g.with_keyword[0])));
        g.with_keyword.clear();
    }
    if std::mem::take(&mut g.with_mana_ability) {
        after.push("with a mana ability".into());
    }
    let mut a = filter_phrase(&g, false);
    // "all artifact and enchantment cards".
    if plural && g.types.len() == 2 {
        a = a.replacen(" or ", " and ", 1);
    }
    let card = if plural { "cards" } else { "card" };
    let mut out = if g.types.is_empty() && g.any_of.is_empty() && !g.subtypes.is_empty() {
        // "target elf card from your graveyard".
        format!("{a} {card}")
    } else if g.types.is_empty() && g.any_of.is_empty() {
        match a.strip_suffix("permanent") {
            Some(rest) => format!("{rest}{card}"),
            None => a.replacen("permanent", card, 1),
        }
    } else {
        format!("{a} {card}")
    };
    if let Some(m) = mana_value_suffix(f) {
        out.push(' ');
        out.push_str(&m);
    }
    for w in after {
        out.push(' ');
        out.push_str(&w);
    }
    out
}

/// "each other creature you control".
fn each_phrase(f: &ObjectFilter) -> String {
    let mut g = f.clone();
    let other = if g.other || g.not_target.is_some() || g.not_triggering {
        "other "
    } else {
        ""
    };
    g.other = false;
    g.not_target = None;
    g.not_triggering = false;
    format!("each {other}{}", filter_phrase(&g, false))
}

fn target_phrase(targets: &[TargetSpec], i: u8) -> String {
    let Some(t) = targets.get(usize::from(i)) else {
        return format!("<target {i}>");
    };
    let up_to = match t.up_to {
        // "up to x target cards" (Kozilek's Command).
        Some(_) if t.count_x => "up to x ".to_owned(),
        // "any number of target creatures" (Fire Covenant).
        Some(u32::MAX) => "any number of ".to_owned(),
        Some(1) => "up to one ".to_owned(),
        Some(2) if t.at_least == Some(1) => "one or two ".to_owned(),
        Some(n) if t.at_least == Some(n) => format!("{n} "),
        Some(n) => format!("up to {n} "),
        None => String::new(),
    };
    let many = t.up_to.is_some_and(|n| n > 1);
    let body = match &t.what {
        TargetKind::Any if t.different_from.is_some() && t.up_to.is_none() => {
            return "any other target".into();
        }
        TargetKind::Any => return format!("{up_to}any target"),
        TargetKind::Object(f) if f.zone == Some(ZoneName::Graveyard) => {
            let mut g = f.clone();
            g.zone = None;
            g.owner = PlayerRel::Any;
            let another = if g.other { "another " } else { "" };
            g.other = false;
            let noun = card_phrase_n(&g, many);
            let whose = if f.owner == PlayerRel::You {
                "your graveyard"
            } else if f.owner == PlayerRel::Opponent && !many {
                "an opponent's graveyard"
            } else if many && t.same_zone {
                // Unlicensed Hearse (CR 601.2c).
                "a single graveyard"
            } else if many {
                // "up to x target cards from graveyards" (Kozilek's Command).
                "graveyards"
            } else {
                "a graveyard"
            };
            format!("{another}target {noun} from {whose}")
        }
        TargetKind::Player(PlayerRel::Opponent) => "target opponent".to_owned(),
        TargetKind::Player(_) => "target player".to_owned(),
        // "up to two other target creatures" (support, CR 701.41a).
        TargetKind::Object(f) if f.other && t.up_to.is_some() => {
            let mut g = f.clone();
            g.other = false;
            format!("other target {}", filter_phrase(&g, many))
        }
        TargetKind::Object(f) if f.other => {
            let mut g = f.clone();
            g.other = false;
            format!("another target {}", filter_phrase(&g, false))
        }
        TargetKind::Object(f) if t.different_from.is_some() && t.up_to.is_none() => {
            format!("another target {}", filter_phrase(f, false))
        }
        TargetKind::Object(f) => format!("target {}", filter_phrase(f, many)),
        TargetKind::Ability => "target activated or triggered ability".to_owned(),
        TargetKind::AbilityControlledBy(rel) => format!(
            "target activated or triggered ability{}",
            match rel {
                PlayerRel::You => " you control",
                PlayerRel::Opponent => " an opponent controls",
                PlayerRel::Any => "",
            }
        ),
        TargetKind::PlayerDealtCombatDamageByThis => {
            "target player who was dealt combat damage by ~ this turn".to_owned()
        }
        TargetKind::PlayerOrPlaneswalker => "target player or planeswalker".to_owned(),
        TargetKind::OpponentOrPlaneswalker => "target opponent or planeswalker".to_owned(),
        TargetKind::SpellOrAbility(f) if f.types == ["instant", "sorcery"] && !f.single_target => {
            "target instant spell, sorcery spell, activated ability, or triggered ability"
                .to_owned()
        }
        TargetKind::SpellOrAbility(f) if f.single_target => {
            "target spell or ability with a single target".to_owned()
        }
        TargetKind::SpellOrAbility(_) => "target spell or ability".to_owned(),
        TargetKind::Spell(f)
            if *f
                == ObjectFilter {
                    single_target: true,
                    ..ObjectFilter::default()
                } =>
        {
            "target spell with a single target".to_owned()
        }
        TargetKind::Spell(f)
            if (f.min_mana_value.is_some() || f.max_mana_value.is_some())
                && *f
                    == ObjectFilter {
                        min_mana_value: f.min_mana_value,
                        max_mana_value: f.max_mana_value,
                        ..ObjectFilter::default()
                    } =>
        {
            match (f.min_mana_value, f.max_mana_value) {
                (Some(n), None) => format!("target spell with mana value {n} or greater"),
                (None, Some(n)) => format!("target spell with mana value {n} or less"),
                _ => "<target spell>".to_owned(),
            }
        }
        TargetKind::SpellOrPermanent(f) => format!("target spell or {}", filter_phrase(f, false)),
        TargetKind::Spell(f) => {
            let mut g = f.clone();
            let tail = match std::mem::take(&mut g.controller) {
                PlayerRel::You => " you control",
                PlayerRel::Opponent => " an opponent controls",
                PlayerRel::Any => "",
            };
            // "target spell with mana value x" (Spell Blast).
            let tail = if std::mem::take(&mut g.mana_value_x) {
                format!("{tail} with mana value x")
            } else {
                tail.to_owned()
            };
            // "target spell that targets a creature you control" (Turn Aside).
            let tail = match g.targets_matching.take() {
                Some(t) => {
                    let p = filter_phrase(&t, false);
                    let a = if p.starts_with(['a', 'e', 'i', 'o', 'u']) {
                        "an"
                    } else {
                        "a"
                    };
                    format!("{tail} that targets {a} {p}")
                }
                None => tail,
            };
            let adj = spell_adjectives(&g);
            if adj.is_empty() {
                format!("target spell{tail}")
            } else {
                format!("target {adj} spell{tail}")
            }
        }
    };
    format!("{up_to}{body}")
}

fn objects(o: &ObjectSet, targets: &[TargetSpec]) -> String {
    match o {
        ObjectSet::One(ObjectRef::This) => "~".into(),
        ObjectSet::One(ObjectRef::Target(i)) => target_phrase(targets, *i),
        ObjectSet::One(ObjectRef::Triggering) => "that card".into(),
        // The card a dying creature became (CR 400.7e).
        ObjectSet::One(ObjectRef::Remembered(name)) if name == "became" => "that card".into(),
        ObjectSet::One(ObjectRef::AttachedTo) => "enchanted creature".into(),
        ObjectSet::One(ObjectRef::Remembered(name)) if name == "token" => "that token".into(),
        ObjectSet::One(ObjectRef::Remembered(name)) if name == "exiled" => "the exiled card".into(),
        ObjectSet::All(f) => format!("all {}", filter_phrase(f, true)),
        ObjectSet::ControlledBy { who, filter } => format!(
            "all {} {} controls",
            filter_phrase(filter, true),
            player(who, targets)
        ),
        other => format!("<{other:?}>"),
    }
}

fn player(p: &PlayerRef, targets: &[TargetSpec]) -> String {
    match p {
        PlayerRef::You => "you".into(),
        PlayerRef::Target(i) => target_phrase(targets, *i),
        PlayerRef::ControllerOf(ObjectRef::Target(_) | ObjectRef::Triggering) => {
            "its controller".into()
        }
        // "return target permanent to its owner's hand, then that player
        // discards a card" (Recoil).
        PlayerRef::Triggering | PlayerRef::OwnerOf(ObjectRef::Target(_)) => "that player".into(),
        PlayerRef::Each => "each player".into(),
        PlayerRef::Defending => "defending player".into(),
        other => format!("<{other:?}>"),
    }
}

/// Verb agreement: "you draw" / "target player draws".
fn verb(subject: &str, base: &str) -> String {
    if subject == "you" {
        base.to_owned()
    } else {
        format!("{base}s")
    }
}

/// "~ becomes a 2/1 blue Faerie creature until end of turn. it's still a
/// land" (outside [`effect`] to keep its recursive stack frame small).
#[inline(never)]
fn becomes_creature_text(
    what: &ObjectSet,
    pt: &str,
    colors: Option<kiln_types::Colors>,
    add_subtypes: &[String],
    add_types: &[String],
    t: &[TargetSpec],
) -> String {
    let mut words = vec![format!("{} becomes a {pt}", subject(what, t))];
    if let Some(cs) = colors {
        // Oracle text orders a pair around the color wheel ("green and
        // white", "red and white", "green and blue"), not WUBRG.
        let mut letters = cs.to_string();
        if let Some(pair) = ["WU", "UB", "BR", "RG", "GW", "WB", "UR", "BG", "RW", "GU"]
            .iter()
            .find(|p| letters.len() == 2 && p.chars().all(|c| letters.contains(c)))
        {
            letters = (*pair).to_owned();
        }
        words.push(
            letters
                .chars()
                .map(|c| color_word(&c.to_string()))
                .collect::<Vec<_>>()
                .join(" and "),
        );
    }
    words.extend(add_subtypes.iter().map(|s| s.to_lowercase()));
    words.extend(add_types.iter().cloned());
    format!("{} until end of turn. it's still a land", words.join(" "))
}

/// A manland with keywords: "becomes a 1/1 … creature with flying and
/// infect until end of turn. it's still a land".
#[inline(never)]
fn manland_with_keywords(v: &[Effect], t: &[TargetSpec]) -> String {
    let head = effect(&v[0], t);
    let kws: Vec<String> = v[1..]
        .iter()
        .filter_map(|e| match e {
            Effect::GainKeyword { keyword: k, .. } => Some(keyword(k)),
            _ => None,
        })
        .collect();
    head.replacen(
        " until end of turn",
        &format!(" with {} until end of turn", kws.join(" and ")),
        1,
    )
}

/// "for each land you control".
fn for_phrase(f: &ObjectFilter) -> String {
    format!("for {}", each_phrase(f))
}

/// "devour 2", "devour land 3" (CR 702.82a).
fn devour_text(v: &[Effect]) -> Option<String> {
    let [
        Effect::SacrificeAnyNumber(f),
        Effect::MoveWithCounters {
            what: ObjectSet::One(ObjectRef::This),
            to: Destination::Battlefield,
            under_owners: false,
            counter: CounterKind::PlusOne,
            amount: Quantity::Expr(QuantityExpr::Times(q, n)),
        },
    ] = v
    else {
        return None;
    };
    if **q != Quantity::Expr(QuantityExpr::NumberRemembered("sacrificed".into()))
        || f.controller != PlayerRel::You
    {
        return None;
    }
    match f.types.as_slice() {
        [t] if t == "creature" => Some(format!("devour {n}")),
        [t] => Some(format!("devour {t} {n}")),
        _ => None,
    }
}

/// "target player creates two treasure tokens": the "create" text with the
/// creating player as its subject.
#[inline(never)]
fn others_create_text(e: &Effect, t: &[TargetSpec]) -> Option<String> {
    let Effect::CreateToken {
        token,
        count,
        controller,
        attacking: false,
        tapped,
        remember: None,
    } = e
    else {
        return None;
    };
    if *controller == PlayerRef::You {
        return None;
    }
    let mine = effect(
        &Effect::CreateToken {
            token: token.clone(),
            count: count.clone(),
            controller: PlayerRef::You,
            attacking: false,
            tapped: *tapped,
            remember: None,
        },
        t,
    );
    let rest = mine.strip_prefix("create ")?;
    let who = player(controller, t);
    Some(format!("{who} {} {rest}", verb(&who, "create")))
}

/// "choose up to one target artifact or creature card in your graveyard.
/// you get {e}{e}. then you may pay an amount of {e} equal to that card's
/// mana value. if you do, return it from your graveyard to the battlefield".
#[inline(never)]
fn jolted_text(v: &[Effect], t: &[TargetSpec]) -> Option<String> {
    let [
        Effect::GainEnergy {
            who: PlayerRef::You,
            amount: Quantity::Fixed(n),
        },
        Effect::IfDoes {
            who: PlayerRef::You,
            action,
            then,
            otherwise: None,
        },
    ] = v
    else {
        return None;
    };
    let Effect::Pay {
        who: PlayerRef::You,
        cost,
    } = &**action
    else {
        return None;
    };
    let [CostPart::PayEnergy(Quantity::Expr(QuantityExpr::ManaValueOf(ObjectRef::Target(i))))] =
        cost.as_slice()
    else {
        return None;
    };
    if **then
        != (Effect::Move {
            what: ObjectSet::One(ObjectRef::Target(*i)),
            to: Destination::Battlefield,
            under_owners: false,
        })
    {
        return None;
    }
    let spec = t.get(usize::from(*i))?;
    let TargetKind::Object(f) = &spec.what else {
        return None;
    };
    if spec.up_to != Some(1) || f.zone != Some(ZoneName::Graveyard) || f.owner != PlayerRel::You {
        return None;
    }
    let mut g = f.clone();
    g.zone = None;
    g.owner = PlayerRel::Any;
    let energy = "{e}".repeat(usize::try_from(*n).ok()?);
    Some(format!(
        "choose up to one target {} in your graveyard. you get {energy}. then you may pay an amount of {{e}} equal to that card's mana value. if you do, return it from your graveyard to the battlefield",
        card_phrase(&g)
    ))
}

fn effect(e: &Effect, t: &[TargetSpec]) -> String {
    if let Some(s) = others_create_text(e, t) {
        return s;
    }
    // "[effect] at end of combat" (CR 511.2).
    if let Effect::Delayed {
        at:
            Trigger::BeginningOf {
                step: StepName::EndOfCombat,
                whose: PlayerRel::Any,
            },
        effect: d,
        about: None,
    } = e
    {
        return format!("{} at end of combat", effect(d, t));
    }
    // "each creature that convoked ~ connives" (Lethal Scheme).
    if let Effect::ForEachObject {
        what: ObjectSet::All(f),
        effect: body,
    } = e
        && **body == crate::ir::connive(ObjectRef::Remembered("each_object".into()))
    {
        let mut g = f.clone();
        let convoked = std::mem::take(&mut g.convoked);
        return if convoked {
            if g.types == ["creature"]
                && g == (ObjectFilter {
                    types: vec!["creature".into()],
                    ..ObjectFilter::default()
                })
            {
                "each creature that convoked ~ connives".into()
            } else {
                "<each convoked>".into()
            }
        } else {
            format!("{} connives", each_phrase(&g))
        };
    }
    if let Effect::RemoveCounters {
        what: ObjectSet::One(ObjectRef::This),
        counter,
        amount: Quantity::Fixed(n),
    } = e
    {
        return if *n == 1 {
            format!("remove a {} counter from ~", counter_word(counter))
        } else {
            format!(
                "remove {} {} counters from ~",
                number_word(u32::try_from(*n).unwrap_or(0)),
                counter_word(counter)
            )
        };
    }
    if let Effect::NextSpellBoon {
        filter,
        flash: true,
        uncounterable: true,
        counter: Some(CounterKind::PlusOne),
    } = e
        && filter.types == ["creature"]
    {
        return "the next creature spell you cast this turn can be cast as though it had flash. that spell can't be countered. that creature enters with an additional +1/+1 counter on it".into();
    }
    if let Effect::OwnersGainControl(f) = e {
        return format!(
            "each player gains control of all {} they own",
            filter_phrase(f, true)
        );
    }
    if let Effect::CreateRole {
        role,
        on: ObjectRef::Target(i),
        that,
    } = e
    {
        let name = role.trim_end_matches(" Role").to_lowercase();
        let article = if name.starts_with(['a', 'e', 'i', 'o', 'u']) {
            "an"
        } else {
            "a"
        };
        let on = if *that {
            "that creature".to_owned()
        } else {
            target_phrase(t, *i)
        };
        return format!("create {article} {name} role token attached to {on}");
    }
    if let Effect::CreateTokenChoice(tokens) = e {
        let names: Vec<String> = tokens
            .iter()
            .map(|t| match t {
                TokenSpec::Predefined(n) => format!("a {} token", n.to_lowercase()),
                _ => "a token".into(),
            })
            .collect();
        let list = match names.as_slice() {
            [a, b] => format!("{a} or {b}"),
            [init @ .., last] => format!("{}, or {last}", init.join(", ")),
            [] => String::new(),
        };
        return format!("create your choice of {list}");
    }
    // Grinning Totem.
    if let Effect::Seq(v) = e
        && let [
            Effect::Search {
                library: Some(PlayerRef::Target(_)),
                to: Destination::Exile,
                ..
            },
            Effect::Shuffle(PlayerRef::Target(_)),
            Effect::MayPlayUntilYourUpkeep(_),
            Effect::Delayed { .. },
        ] = v.as_slice()
    {
        return "search target opponent's library for a card and exile it. then that player shuffles. until the beginning of your next upkeep, you may play that card. at the beginning of your next upkeep, if you haven't played it, put it into its owner's graveyard".into();
    }
    // Rowan, Scion of War.
    if let Effect::CostLessThisTurn { spells, amount } = e
        && spells.color.as_deref() == Some("BR")
        && *amount == Quantity::Expr(QuantityExpr::LifeLostThisTurn(PlayerRef::You))
    {
        return "spells you cast this turn that are black and/or red cost {x} less to cast, where x is the amount of life you lost this turn".into();
    }
    // Agadeem's Awakening.
    if let Effect::Move {
        what: ObjectSet::One(ObjectRef::Target(i)),
        to: Destination::Battlefield,
        under_owners: false,
    } = e
        && t.get(usize::from(*i))
            .is_some_and(|s| s.distinct_mana_values)
    {
        return "return from your graveyard to the battlefield any number of target creature cards that each have a different mana value x or less".into();
    }
    // The Black Gate.
    if let Effect::Seq(v) = e
        && let [
            Effect::Choose {
                what: crate::ir::ChoiceSpec::PlayerMostLife,
                ..
            },
            Effect::CantBeBlockedByPlayerThisTurn {
                what: ObjectSet::One(ObjectRef::Target(0)),
                player: PlayerRef::Chosen(_),
            },
        ] = v.as_slice()
    {
        return "choose a player with the most life or tied for most life. target creature can't be blocked by creatures that player controls this turn".into();
    }
    // Plunge into Darkness.
    if let Effect::Seq(v) = e
        && let [
            Effect::Choose {
                what: crate::ir::ChoiceSpec::LifeAmount,
                store,
            },
            Effect::Pay {
                who: PlayerRef::You,
                cost,
            },
            Effect::LookAtTop {
                who: PlayerRef::You,
                take: Some(take),
                rest: crate::ir::RestOrder::Exile,
                ..
            },
        ] = v.as_slice()
        && store == "life_paid"
        && matches!(cost.as_slice(), [CostPart::PayLife(_)])
        && take.exactly
        && take.up_to == 1
        && take.to == Destination::Hand
    {
        return "pay any amount of life, then look at that many cards from the top of your library. put one of those cards into your hand and exile the rest".into();
    }
    // Sarinth Steelseeker.
    if let Effect::LookAtTopEach {
        who: PlayerRef::You,
        count: Quantity::Fixed(1),
        takes,
        rest: crate::ir::RestOrder::TopAnyOrder,
    } = e
        && let [land, other] = takes.as_slice()
        && land.filter.types == ["land"]
        && land.to == Destination::Hand
        && other.filter == ObjectFilter::default()
        && other.to == Destination::Graveyard
        && land.up_to == 1
        && other.up_to == 1
        && !land.exactly
        && !other.exactly
    {
        return "look at the top card of your library. if it's a land card, you may reveal it and put it into your hand. if you don't put the card into your hand, you may put it into your graveyard".into();
    }
    // Sorceress's Schemes.
    let schemes = |x: &Effect| {
        matches!(x, Effect::Move {
            what: ObjectSet::One(ObjectRef::Target(i)),
            to: Destination::Hand,
            under_owners: false,
        } if t.get(usize::from(*i)).is_some_and(|s| matches!(&s.what,
            TargetKind::Object(f) if f.any_of.len() == 2
                && f.any_of.iter().all(|g| matches!(g.zone, Some(ZoneName::Graveyard | ZoneName::Exile))))))
    };
    const SCHEMES: &str = "return target instant or sorcery card from your graveyard or exiled card with flashback you own to your hand";
    if schemes(e) {
        return SCHEMES.into();
    }
    if let Effect::Seq(v) = e
        && let [first, then] = v.as_slice()
        && schemes(first)
    {
        return format!("{SCHEMES}. {}", effect(then, t));
    }
    // Surgical Extraction.
    if let Effect::Seq(v) = e
        && let [
            Effect::ExileSameName(ObjectRef::Target(0)),
            Effect::Shuffle(PlayerRef::OwnerOf(ObjectRef::Target(0))),
        ] = v.as_slice()
    {
        return "choose target card in a graveyard other than a basic land card. search its owner's graveyard, hand, and library for any number of cards with the same name as that card and exile them. then that player shuffles".into();
    }
    if *e == crate::parse::damage_each_other_opponent() {
        return "~ deals that much damage to each other opponent".into();
    }
    // "each opponent sacrifices a permanent of their choice unless they pay
    // {1}" (Rishadan Cutpurse).
    if let Effect::ForEachPlayer {
        players,
        effect: inner,
    } = e
        && let Effect::Unless {
            payer: PlayerRef::Each,
            cost,
            effect: body,
        } = &**inner
        && matches!(
            &**body,
            Effect::Sacrifice {
                who: PlayerRef::Each,
                ..
            }
        )
        && cost.iter().all(|p| matches!(p, CostPart::Mana(_)))
    {
        let each = Effect::ForEachPlayer {
            players: *players,
            effect: body.clone(),
        };
        return format!("{} unless they pay {}", effect(&each, t), costs(cost));
    }
    // Snort.
    if let Effect::ForEachPlayer {
        players: PlayerRel::Any,
        effect: inner,
    } = e
        && let Effect::IfDoes {
            who: PlayerRef::Each,
            action,
            then,
            otherwise: None,
        } = &**inner
        && **action
            == (Effect::Discard {
                who: PlayerRef::Each,
                what: crate::ir::DiscardSpec::Hand,
            })
        && let Effect::Seq(v) = &**then
        && let [
            Effect::Draw {
                who: PlayerRef::Each,
                amount: Quantity::Fixed(n),
            },
            Effect::If {
                condition: Condition::PlayerIsOpponent(PlayerRef::Each),
                then: dmg,
                otherwise: None,
            },
        ] = v.as_slice()
        && let Effect::DealDamage {
            to: crate::ir::Recipient::Player(PlayerRef::Each),
            amount: Quantity::Fixed(m),
        } = &**dmg
    {
        return format!(
            "each player may discard their hand and draw {} {}. then ~ deals {m} damage to each opponent who discarded their hand this way",
            number_word(u32::try_from(*n).unwrap_or(0)),
            if *n == 1 { "card" } else { "cards" }
        );
    }
    // Birthing Ritual.
    if let Effect::Seq(v) = e
        && let [
            Effect::LookAtCards(ObjectSet::TopOfLibrary {
                owner: PlayerRef::You,
                count: Quantity::Fixed(n),
            }),
            Effect::IfDoes {
                who: PlayerRef::You,
                action,
                then,
                otherwise: Some(otherwise),
            },
        ] = v.as_slice()
        && let Effect::Sacrifice {
            who: PlayerRef::You,
            what:
                ObjectSet::ChosenFrom {
                    who: PlayerRef::You,
                    zone: ZoneName::Battlefield,
                    filter: sac,
                    count: Quantity::Fixed(1),
                },
        } = &**action
        && let Effect::WithX { x, effect: inner } = &**then
        && let Effect::LookAtTop {
            who: PlayerRef::You,
            count: Quantity::Fixed(m),
            take:
                Some(crate::ir::TakeSpec {
                    filter: take,
                    up_to: 1,
                    to: Destination::Battlefield,
                    remember: None,
                    exactly: false,
                }),
            rest: crate::ir::RestOrder::BottomRandom,
        } = &**inner
        && m == n
        && **otherwise
            == (Effect::LookAtTop {
                who: PlayerRef::You,
                count: Quantity::Fixed(*n),
                take: None,
                rest: crate::ir::RestOrder::BottomRandom,
            })
        && take.max_mana_value_x
        && let Some(q) = equal_qty(x)
    {
        let mut t2 = take.clone();
        t2.max_mana_value_x = false;
        return format!(
            "look at the top {} cards of your library. then you may sacrifice a {}. if you do, you may put a {} with mana value x or less from among those cards onto the battlefield, where x is {q}. put the rest on the bottom of your library in a random order",
            number_word(u32::try_from(*n).unwrap_or(0)),
            filter_phrase(sac, false),
            card_phrase(&t2)
        );
    }
    // Emperor of Bones.
    if let Effect::Seq(v) = e
        && let [
            Effect::MoveWithCounters {
                what:
                    ObjectSet::ChosenFrom {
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
                what: ObjectSet::One(ObjectRef::Remembered(a)),
                keyword: Keyword::Haste,
            },
            Effect::Delayed {
                at:
                    Trigger::BeginningOf {
                        step: StepName::End,
                        whose: PlayerRel::Any,
                    },
                effect: sac,
                about: None,
            },
        ] = v.as_slice()
        && a == "put_onto_battlefield"
        && filter.remembered.as_deref() == Some("exiled")
        && **sac
            == (Effect::Sacrifice {
                who: PlayerRef::You,
                what: ObjectSet::One(ObjectRef::Remembered(a.clone())),
            })
    {
        let mut f = filter.clone();
        f.remembered = None;
        let p = card_phrase(&f);
        return format!(
            "put {} {p} exiled with ~ onto the battlefield under your control with a finality counter on it. it gains haste. sacrifice it at the beginning of the next end step",
            article(&p)
        );
    }
    // Famished Worldsire.
    if let Effect::WithX { x, effect: inner } = e
        && matches!(
            **inner,
            Effect::LookAtTop {
                count: Quantity::Expr(QuantityExpr::X),
                ..
            }
        )
        && let Some(q) = equal_qty(x)
        && let Some(rest) = effect(inner, t)
            .strip_prefix("look at the top x cards of your library")
            .map(str::to_owned)
    {
        return format!("look at the top x cards of your library, where x is {q}{rest}");
    }
    // Nissa, Resurgent Animist.
    if let Effect::Seq(v) = e
        && let [
            first,
            Effect::If {
                condition: Condition::ResolvedThisTurn(n),
                then,
                otherwise: None,
            },
        ] = v.as_slice()
    {
        let word = match n {
            2 => "second",
            3 => "third",
            _ => "fourth",
        };
        return format!(
            "{}. then if this is the {word} time this ability has resolved this turn, {}",
            effect(first, t),
            effect(then, t)
        );
    }
    // "put a flying counter, a first strike counter, and a lifelink counter
    // on that creature".
    if let Effect::Seq(v) = e
        && v.len() >= 2
        && let Some(Effect::PutCounters { what, .. }) = v.first()
        && v.iter().all(|x| {
            matches!(x, Effect::PutCounters { what: w, amount: Quantity::Fixed(1), .. } if w == what)
        })
    {
        let items: Vec<String> = v
            .iter()
            .filter_map(|x| match x {
                Effect::PutCounters { counter, .. } => {
                    Some(format!("a {} counter", counter_word(counter)))
                }
                _ => None,
            })
            .collect();
        let list = match items.as_slice() {
            [a, b] => format!("{a} and {b}"),
            [init @ .., last] => format!("{}, and {last}", init.join(", ")),
            [] => String::new(),
        };
        return format!("put {list} on {}", objects(what, t));
    }
    // "earthbend N" (CR 701.66a).
    if let Effect::Seq(v) = e
        && let Some(Effect::PutCounters {
            what: ObjectSet::One(ObjectRef::Target(i)),
            amount: Quantity::Fixed(n),
            ..
        }) = v.get(2)
        && crate::parse::earthbend(*i, *n).as_ref() == Some(e)
    {
        return format!("earthbend {n}");
    }
    // Malevolent Rumble.
    if let Effect::Seq(v) = e
        && let [
            Effect::Reveal(ObjectSet::TopOfLibrary {
                owner: PlayerRef::You,
                count,
            }),
            Effect::LookAtTop {
                who: PlayerRef::You,
                count: n,
                take:
                    Some(crate::ir::TakeSpec {
                        filter,
                        up_to: 1,
                        to: Destination::Hand,
                        remember: None,
                        exactly: false,
                    }),
                rest: crate::ir::RestOrder::Graveyard,
            },
        ] = v.as_slice()
        && count == n
    {
        let noun = card_phrase(filter);
        return format!(
            "reveal the top {} cards of your library. you may put {} {noun} from among them into your hand. put the rest into your graveyard",
            qty(count),
            article(&noun)
        );
    }
    // Cataclysm, Ajani's −4 (CR 701.21a).
    if let Effect::Seq(v) = e
        && let [
            Effect::ForEachPlayer {
                players,
                effect: keep,
            },
            Effect::ForEachPlayer { effect: sac, .. },
        ] = v.as_slice()
        && let Effect::KeepOneOfEach { types, among, .. } = &**keep
        && matches!(&**sac, Effect::Sacrifice { .. })
    {
        let who = if *players == crate::ir::PlayerRel::Opponent {
            "each opponent"
        } else {
            "each player"
        };
        let items: Vec<String> = types
            .iter()
            .map(|t| {
                let article = if t.starts_with(['a', 'e', 'i', 'o', 'u']) {
                    "an"
                } else {
                    "a"
                };
                format!("{article} {t}")
            })
            .collect();
        let list = match items.as_slice() {
            [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
            [] => String::new(),
        };
        return if among.not_types.is_empty() {
            format!(
                "{who} chooses from among the permanents they control {list}, then sacrifices the rest"
            )
        } else {
            format!(
                "{who} chooses {list} from among the nonland permanents they control, then sacrifices the rest"
            )
        };
    }
    // Finale of Promise.
    if let Effect::Seq(v) = e
        && let [Effect::May(a), Effect::May(_), Effect::If { .. }] = v.as_slice()
        && matches!(&**a, Effect::CastAndExile { .. })
    {
        return "you may cast up to one target instant card and/or up to one target sorcery card from your graveyard each with mana value x or less without paying their mana costs. if a spell cast this way would be put into your graveyard, exile it instead. if x is 10 or more, copy each of those spells twice. you may choose new targets for the copies".into();
    }
    // Saw in Half.
    if let Effect::Seq(v) = e
        && let [Effect::Destroy(_), Effect::If { then, .. }] = v.as_slice()
        && let Effect::Seq(w) = &**then
        && let [
            Effect::CreateTokenCopy { except, .. },
            Effect::CreateTokenCopy { .. },
        ] = w.as_slice()
        && except.half_pt
    {
        return "destroy target creature. if that creature dies this way, its controller creates two tokens that are copies of that creature, except their power is half that creature's power and their toughness is half that creature's toughness. round up each time".into();
    }
    // Ripples of Undeath.
    // "exile it, then return that card to its owner's hand".
    if let Effect::Seq(v) = e
        && let [
            Effect::Exile {
                what,
                face_down: false,
                remember: Some(m),
            },
            Effect::Move {
                what: ObjectSet::One(ObjectRef::Remembered(m2)),
                to: Destination::Hand,
                under_owners: false,
            },
        ] = v.as_slice()
        && m == "exiled_to_hand"
        && m2 == m
    {
        return format!(
            "exile {}, then return that card to its owner's hand",
            objects(what, t)
        );
    }
    if let Effect::Seq(v) = e
        && let [
            Effect::Mill {
                who: PlayerRef::You,
                count: Quantity::Fixed(n),
                remember: Some(m),
            },
            Effect::MoveAnyNumber {
                who: PlayerRef::You,
                zone: crate::ir::ZoneName::Graveyard,
                filter,
                to: Destination::Hand,
            },
        ] = v.as_slice()
        && filter.remembered.as_ref() == Some(m)
    {
        let mut f = filter.clone();
        f.remembered = None;
        return format!(
            "mill {n} cards, then put any number of {} milled this way into your hand",
            card_phrase_n(&f, true)
        );
    }
    // Six.
    if let Effect::Seq(v) = e
        && let [
            Effect::Mill {
                who: PlayerRef::You,
                count: Quantity::Fixed(n),
                remember: Some(m),
            },
            Effect::May(then),
        ] = v.as_slice()
        && m == "milled"
        && let Effect::Move {
            what:
                ObjectSet::ChosenFrom {
                    who: PlayerRef::You,
                    zone: ZoneName::Graveyard,
                    filter,
                    count: Quantity::Fixed(1),
                },
            to: Destination::Hand,
            under_owners: false,
        } = &**then
        && filter.remembered.as_deref() == Some("milled")
    {
        let mut g = filter.clone();
        g.remembered = None;
        let noun = card_phrase(&g);
        return format!(
            "mill {n} cards. you may put {} {noun} from among them into your hand",
            article(&noun)
        );
    }
    if let Effect::Seq(v) = e
        && let [
            Effect::Mill {
                count: Quantity::Fixed(n),
                remember: Some(m),
                ..
            },
            Effect::IfDoes {
                action,
                then,
                otherwise: None,
                ..
            },
        ] = v.as_slice()
        && m == "milled"
        && let Effect::Pay { cost, .. } = &**action
        && matches!(
            &**then,
            Effect::Move {
                to: Destination::Hand,
                ..
            }
        )
    {
        let parts: Vec<String> = cost
            .iter()
            .map(|c| match c {
                CostPart::PayLife(Quantity::Fixed(l)) => format!("{l} life"),
                other => costs(std::slice::from_ref(other)),
            })
            .collect();
        return format!(
            "mill {n} cards. then you may pay {}. if you do, put a card from among those cards into your hand",
            parts.join(" and ")
        );
    }
    // Tibalt's Trickery.
    if let Effect::Seq(v) = e
        && let [
            Effect::Counter(_),
            Effect::RandomNumber { min: 1, max: 3, .. },
            Effect::AsPlayer { .. },
        ] = v.as_slice()
    {
        return "counter target spell. choose 1, 2, or 3 at random. its controller mills that many cards, then exiles cards from the top of their library until they exile a nonland card with a different name than that spell. they may cast that card without paying its mana cost. then they put the exiled cards on the bottom of their library in a random order".into();
    }
    // Shallow Grave, Corpse Dance.
    if let Effect::Seq(v) = e
        && let [
            Effect::ReturnTopOfGraveyard { filter, .. },
            Effect::GainKeyword { .. },
            Effect::Delayed { .. },
        ] = v.as_slice()
        && filter.types == ["creature"]
    {
        return "return the top creature card of your graveyard to the battlefield. that creature gains haste until end of turn. exile it at the beginning of the next end step".into();
    }
    // A reflexive trigger after an effect (CR 603.12).
    if let Effect::Seq(v) = e
        && let [first, Effect::Reflexive(a)] = v.as_slice()
        && let Ability::Triggered(r) = &**a
        && r.trigger == crate::ir::Trigger::AnyOf(Vec::new())
    {
        let cond = r
            .condition
            .as_ref()
            .map(|c| format!("if {}, ", activation_phrase(c)))
            .unwrap_or_default();
        let mut body = effect(&r.effect, &r.targets);
        // The permanent the first effect returned (Back for More: "it fights").
        if matches!(
            first,
            Effect::Move {
                what: ObjectSet::One(ObjectRef::Target(0)),
                to: crate::ir::Destination::Battlefield,
                ..
            }
        ) && let Some(rest) = body.strip_prefix("that card ")
        {
            body = format!("it {rest}");
        }
        return format!("{}. when you do, {cond}{body}", effect(first, t));
    }
    // CR 712.14a (Ajani, Nacatl Pariah).
    if let Effect::Seq(v) = e
        && matches!(
            v.as_slice(),
            [
                Effect::Exile {
                    what: ObjectSet::One(ObjectRef::This),
                    face_down: false,
                    remember: None,
                },
                Effect::ReturnTransformed(ObjectSet::One(ObjectRef::This)),
            ]
        )
    {
        return "exile ~, then return it to the battlefield transformed under its owner's control"
            .into();
    }
    let top = ObjectSet::TopOfLibrary {
        owner: PlayerRef::You,
        count: Quantity::Fixed(1),
    };
    match e {
        // Spin Engine (CR 509.1b).
        Effect::CantBlockThisTurn {
            blockers,
            attacker: ObjectRef::This,
        } => format!("{} can't block ~ this turn", objects(blockers, t)),
        Effect::BlocksThisTurnIfAble {
            blockers,
            attacker: ObjectRef::This,
        } => format!("{} blocks ~ this turn if able", objects(blockers, t)),
        Effect::BlocksThisCombatIfAble {
            blockers,
            attacker: ObjectRef::This,
        } => format!("{} blocks ~ this combat if able", objects(blockers, t)),
        // Tolarian Winds (CR 701.9a).
        e if *e == crate::parse::winds() => crate::parse::WINDS.into(),
        // Worldspine Wurm (CR 701.24a).
        e if *e == crate::ir::shuffle_this_into_library() => {
            "shuffle it into its owner's library".into()
        }
        // Memory's Journey (CR 701.24a).
        Effect::Seq(v)
            if matches!(v.as_slice(), [Effect::Move {
                what: ObjectSet::One(ObjectRef::Target(_)),
                to: Destination::TopOfLibrary,
                under_owners: false,
            }, Effect::Shuffle(PlayerRef::You)]) =>
        {
            let Effect::Move { what, .. } = &v[0] else {
                return String::new();
            };
            format!("shuffle {} into your library", objects(what, t))
        }
        // "target player shuffles up to three target cards from their
        // graveyard into their library" (CR 701.24a).
        Effect::Seq(v)
            if let [Effect::Move {
                what: what @ ObjectSet::One(ObjectRef::Target(k)),
                to: Destination::TopOfLibrary,
                under_owners: true,
            }, Effect::Shuffle(who @ PlayerRef::Target(p))] = v.as_slice()
                && matches!(t.get(usize::from(*k)).map(|s| &s.what),
                    Some(TargetKind::Object(f)) if f.owner_controls_target == Some(*p)
                        && f.zone == Some(ZoneName::Graveyard)) =>
        {
            let mut mine = t.to_vec();
            if let Some(TargetKind::Object(f)) = mine.get_mut(usize::from(*k)).map(|s| &mut s.what) {
                f.owner_controls_target = None;
                f.owner = PlayerRel::You;
            }
            format!(
                "{} shuffles {} into their library",
                player(who, t),
                objects(what, &mine).replace(" from your graveyard", " from their graveyard")
            )
        }
        // Feldon's Cane (CR 701.24a).
        Effect::Seq(v)
            if matches!(v.last(), Some(Effect::Shuffle(who))
                if *e == crate::ir::shuffle_graveyard_into_library(who.clone())) =>
        {
            let Some(Effect::Shuffle(who)) = v.last() else {
                return String::new();
            };
            if *who == PlayerRef::You {
                "shuffle your graveyard into your library".into()
            } else if *who == PlayerRef::OwnerOf(ObjectRef::This) {
                "its owner shuffles their graveyard into their library".into()
            } else {
                format!(
                    "{} shuffles their graveyard into their library",
                    player(who, t)
                )
            }
        }
        // Dark Confidant.
        Effect::Seq(v)
            if matches!(v.first(), Some(Effect::Reveal(w)) if *w == top)
                && matches!(v.last(), Some(Effect::Move { what, to: Destination::Hand, under_owners: false }) if *what == top)
                && (v.len() == 2
                    || (v.len() == 3
                        && v[1]
                            == Effect::LoseLife {
                                who: PlayerRef::You,
                                amount: Quantity::Expr(QuantityExpr::TopOfLibraryManaValue(
                                    PlayerRef::You,
                                )),
                            })) =>
        {
            format!(
                "reveal the top card of your library and put that card into your hand{}",
                if v.len() == 3 {
                    ". you lose life equal to its mana value"
                } else {
                    ""
                }
            )
        }
        // "target creature gets +1/+1 for each creature you control and
        // gains trample until end of turn" (Chorus of Might).
        Effect::Seq(v)
            if v.len() >= 2
                && matches!(&v[0], Effect::Pump { power, toughness, .. } if pump_per(power, toughness).is_some())
                && gained_keywords(&v[1..], pump_target(&v[0])).is_some() =>
        {
            match &v[0] {
                Effect::Pump {
                    what,
                    power,
                    toughness,
                } => {
                    let (p, tough, each) = pump_per(power, toughness).unwrap_or_default();
                    format!(
                        "{} get {p:+}/{tough:+} for each {each} and gain {} until end of turn",
                        subject(what, t),
                        gained_keywords(&v[1..], Some(what)).unwrap_or_default()
                    )
                }
                _ => String::new(),
            }
        }
        // Moonlight Geist: the same preventions on itself.
        Effect::Seq(v)
            if matches!(v.as_slice(), [Effect::GainAbility { what: a, ability: x, permanent: false }, Effect::GainAbility { what: b, ability: y, permanent: false }]
                if a == b
                    && matches!(a, ObjectSet::One(ObjectRef::This))
                    && matches!(&**x, crate::ir::Ability::Static(crate::ir::StaticAbility { effect: StaticEffect::Rule(crate::ir::RuleMod::PreventAllCombatDamageToThis), condition: None }))
                    && matches!(&**y, crate::ir::Ability::Static(crate::ir::StaticAbility { effect: StaticEffect::Rule(crate::ir::RuleMod::PreventAllCombatDamageByThis), condition: None }))) =>
        {
            "prevent all combat damage that would be dealt to and dealt by ~ this turn".into()
        }
        // Maze of Ith: "prevent all combat damage that would be dealt to and
        // dealt by that creature this turn" (the earlier target).
        Effect::Seq(v)
            if matches!(v.as_slice(), [Effect::GainAbility { what: a, ability: x, permanent: false }, Effect::GainAbility { what: b, ability: y, permanent: false }]
                if a == b
                    && matches!(a, ObjectSet::One(ObjectRef::Target(_)))
                    && matches!(&**x, crate::ir::Ability::Static(crate::ir::StaticAbility { effect: StaticEffect::Rule(crate::ir::RuleMod::PreventAllCombatDamageToThis), condition: None }))
                    && matches!(&**y, crate::ir::Ability::Static(crate::ir::StaticAbility { effect: StaticEffect::Rule(crate::ir::RuleMod::PreventAllCombatDamageByThis), condition: None }))) =>
        {
            "prevent all combat damage that would be dealt to and dealt by that creature this turn".into()
        }
        // "target creature gets +1/+0 until end of turn. it can't be
        // blocked this turn" (Distortion Strike).
        Effect::Seq(v)
            if matches!(v.as_slice(), [Effect::Pump { what: a, power, toughness }, Effect::GainKeyword { what: b, keyword: Keyword::CantBeBlocked }]
                if a == b && matches!(a, ObjectSet::One(ObjectRef::Target(_))) && pt_text(power, toughness).is_some()) =>
        {
            match &v[0] {
                Effect::Pump {
                    what,
                    power,
                    toughness,
                } => format!(
                    "{} get {} until end of turn. it can't be blocked this turn",
                    subject(what, t),
                    pt_text(power, toughness).unwrap_or_default(),
                ),
                _ => String::new(),
            }
        }
        // "target creature gets +2/+2 and gains trample until end of turn".
        Effect::Seq(v)
            if v.len() >= 2
                && matches!(&v[0], Effect::Pump { power, toughness, .. } if pt_text(power, toughness).is_some())
                && gained_keywords(&v[1..], pump_target(&v[0])).is_some() =>
        {
            match &v[0] {
                Effect::Pump {
                    what,
                    power,
                    toughness,
                } => format!(
                    "{} get {} and gain {} until end of turn",
                    subject(what, t),
                    pt_text(power, toughness).unwrap_or_default(),
                    gained_keywords(&v[1..], Some(what)).unwrap_or_default()
                ),
                _ => String::new(),
            }
        }
        // "you and target opponent each draw a card".
        Effect::Seq(v)
            if matches!(v.as_slice(), [Effect::Draw { who: PlayerRef::You, amount: Quantity::Fixed(a) }, Effect::Draw { who: PlayerRef::Target(_), amount: Quantity::Fixed(b) }] if a == b) =>
        {
            match v.as_slice() {
                [Effect::Draw { amount, .. }, Effect::Draw { who: PlayerRef::Target(i), .. }] => format!(
                    "you and {} each draw {} {}",
                    target_phrase(t, *i),
                    qty(amount),
                    plural_word("card", amount)
                ),
                _ => String::new(),
            }
        }
        // Jolted Awake: energy, then a return paid with energy equal to the
        // target card's mana value.
        Effect::Seq(v)
            if jolted_text(v, t).is_some() =>
        {
            jolted_text(v, t).unwrap_or_default()
        }
        // "you and target opponent each create a tapped powerstone token".
        Effect::Seq(v)
            if matches!(v.as_slice(), [Effect::CreateToken { token: a, count: n, tapped: x, controller: PlayerRef::You, attacking: false, remember: None }, Effect::CreateToken { token: b, count: m, tapped: y, controller: PlayerRef::Target(_), attacking: false, remember: None }] if a == b && n == m && x == y) =>
        {
            let mine = effect(&v[0], t);
            let who = match &v[1] {
                Effect::CreateToken {
                    controller: PlayerRef::Target(i),
                    ..
                } => target_phrase(t, *i),
                _ => String::new(),
            };
            format!("you and {who} each {mine}")
        }
        // "you draw two cards and you lose 2 life".
        Effect::Seq(v)
            if matches!(v.as_slice(), [Effect::Draw { who: a, amount: Quantity::Fixed(_) }, Effect::LoseLife { who: b, amount: Quantity::Fixed(_) }] if a == b) =>
        {
            let lose = effect(&v[1], t);
            match &v[0] {
                Effect::Draw { who: PlayerRef::You, .. } => format!("{} and {lose}", effect(&v[0], t)),
                Effect::Draw { who, .. } => format!(
                    "{} and {}",
                    effect(&v[0], t),
                    lose.strip_prefix(&player(who, t)).unwrap_or(&lose).trim_start()
                ),
                _ => String::new(),
            }
        }
        // "target creature loses all landwalk abilities until end of turn"
        // (Hammerheim).
        Effect::Seq(v)
            if v.len() == crate::parse::BASIC_LANDWALKS.len()
                && v.iter().zip(crate::parse::BASIC_LANDWALKS).all(|(e, l)| matches!((e, &v[0]), (Effect::LoseKeyword { what: a, keyword: Keyword::Landwalk(k) }, Effect::LoseKeyword { what: b, .. }) if a == b && k == l)) =>
        {
            let Effect::LoseKeyword { what, .. } = &v[0] else {
                unreachable!()
            };
            let s = subject(what, t);
            format!("{s} {} all landwalk abilities until end of turn", verb(&s, "lose"))
        }
        // "permanents your opponents control lose hexproof and indestructible
        // until end of turn".
        Effect::Seq(v)
            if v.len() >= 2
                && v.iter().all(|e| matches!((e, &v[0]), (Effect::LoseKeyword { what: a, .. }, Effect::LoseKeyword { what: b, .. }) if a == b)) =>
        {
            let Effect::LoseKeyword { what, .. } = &v[0] else {
                unreachable!()
            };
            let kws: Vec<String> = v
                .iter()
                .filter_map(|e| match e {
                    Effect::LoseKeyword { keyword: k, .. } => Some(keyword(k)),
                    _ => None,
                })
                .collect();
            format!("{} lose {} until end of turn", subject(what, t), kws.join(" and "))
        }
        // "draw up to two cards".
        Effect::Seq(v)
            if matches!(v.as_slice(), [
                Effect::Choose { what: crate::ir::ChoiceSpec::Number { min: 0, .. }, store: a },
                Effect::Draw { who: PlayerRef::You, amount: Quantity::Expr(QuantityExpr::Var(b)) },
            ] if a == b && a == "draw_up_to") =>
        {
            let Effect::Choose {
                what: crate::ir::ChoiceSpec::Number { max, .. },
                ..
            } = &v[0]
            else {
                unreachable!()
            };
            format!("draw up to {max} {}", if *max == 1 { "card" } else { "cards" })
        }
        // "target creature gains flying and haste until end of turn".
        Effect::Seq(v)
            if v.len() >= 2
                && matches!(&v[0], Effect::GainKeyword { keyword: k, .. } if !matches!(k, Keyword::CantBlock | Keyword::CantBeBlocked))
                && gained_keywords(v, pump_target(&v[0])).is_some() =>
        {
            let what = pump_target(&v[0]).cloned().unwrap_or(ObjectSet::One(ObjectRef::This));
            format!(
                "{} gain {} until end of turn",
                subject(&what, t),
                gained_keywords(v, Some(&what)).unwrap_or_default()
            )
        }
        // "each player shuffles their hand and graveyard into their library,
        // then draws seven cards" (Timetwister).
        Effect::Seq(v)
            if matches!(v.as_slice(), [
                Effect::ForEachPlayer { players: PlayerRel::Any, effect: a },
                Effect::ForEachPlayer { players: PlayerRel::Any, effect: b },
            ] if matches!(&**a, Effect::Seq(w) if matches!(w.as_slice(), [
                    Effect::Move { what: ObjectSet::Zone { owner: PlayerRef::Each, zone: ZoneName::Hand }, to: Destination::TopOfLibrary, under_owners: false },
                    Effect::Move { what: ObjectSet::Zone { owner: PlayerRef::Each, zone: ZoneName::Graveyard }, to: Destination::TopOfLibrary, under_owners: false },
                    Effect::Shuffle(PlayerRef::Each),
                ])) && matches!(&**b, Effect::Draw { who: PlayerRef::Each, amount: Quantity::Fixed(_) })) =>
        {
            let n = match &v[1] {
                Effect::ForEachPlayer { effect, .. } => match &**effect {
                    Effect::Draw { amount: Quantity::Fixed(n), .. } => *n,
                    _ => 0,
                },
                _ => 0,
            };
            format!("each player shuffles their hand and graveyard into their library, then draws {n} cards")
        }
        // "each player discards their hand, then draws seven cards" (Wheel
        // of Fortune).
        Effect::Seq(v)
            if matches!(v.as_slice(), [
                Effect::ForEachPlayer { players: PlayerRel::Any, effect: a },
                Effect::ForEachPlayer { players: PlayerRel::Any, effect: b },
            ] if matches!(&**a, Effect::Discard { who: PlayerRef::Each, what: DiscardSpec::Hand })
                && matches!(&**b, Effect::Draw { who: PlayerRef::Each, amount: Quantity::Fixed(_) })) =>
        {
            let n = match &v[1] {
                Effect::ForEachPlayer { effect, .. } => match &**effect {
                    Effect::Draw { amount: Quantity::Fixed(n), .. } => *n,
                    _ => 0,
                },
                _ => 0,
            };
            format!(
                "each player discards their hand, then draws {n} {}",
                if n == 1 { "card" } else { "cards" }
            )
        }
        // "each player shuffles their graveyard into their library" (Survive).
        Effect::ForEachPlayer {
            players: PlayerRel::Any,
            effect,
        } if **effect == crate::ir::shuffle_graveyard_into_library(PlayerRef::Each) => {
            "each player shuffles their graveyard into their library".into()
        }
        Effect::Seq(v)
            if matches!(v.as_slice(), [Effect::DealDamage { to: Recipient::Each(f), .. }, Effect::ForEachPlayer { players: PlayerRel::Any, effect: inner }]
                if f.types == ["creature"] && matches!(**inner, Effect::DealDamage { .. })) =>
        {
            match v.first() {
                Some(Effect::DealDamage { to: Recipient::Each(f), amount }) => format!(
                    "~ deals {} damage to each creature{} and each player",
                    qty(amount),
                    if f.with_keyword == [Keyword::Flying] { " with flying" } else { "" }
                ),
                _ => String::new(),
            }
        }
        // "discard a card. if you do, draw a card".
        Effect::Seq(v)
            if matches!(v.as_slice(), [Effect::Discard { .. }, Effect::If { condition: Condition::RememberedMatches { name, filter }, otherwise: None, .. }]
                if name == "discarded" && *filter == ObjectFilter::default()) =>
        {
            match v.as_slice() {
                [d, Effect::If { then, .. }] => {
                    format!("{}. if you do, {}", effect(d, t), effect(then, t))
                }
                _ => String::new(),
            }
        }
        Effect::Seq(v)
            if matches!(v.as_slice(), [Effect::ForEachPlayer { players: PlayerRel::Opponent, effect: inner }, Effect::DealDamage { to: Recipient::Each(f), .. }]
                if f.types == ["creature", "planeswalker"] && f.controller == PlayerRel::Opponent
                    && matches!(**inner, Effect::DealDamage { to: Recipient::Player(PlayerRef::Each), .. })) =>
        {
            match v.get(1) {
                Some(Effect::DealDamage { amount, .. }) => format!(
                    "~ deals {} damage to each opponent and each creature and planeswalker they control",
                    qty(amount)
                ),
                _ => String::new(),
            }
        }
        // A manland with keywords: "becomes a 1/1 … creature with flying and
        // infect until end of turn. it's still a land".
        Effect::Seq(v)
            if matches!(v.first(), Some(Effect::Become { base_pt: Some(_), .. }))
                && v.len() > 1
                && v[1..].iter().all(|e| matches!((e, &v[0]), (Effect::GainKeyword { what: a, .. }, Effect::Become { what: b, .. }) if a == b)) =>
        {
            manland_with_keywords(v, t)
        }
        Effect::Seq(_) if crate::ir::connive_subject(e).is_some() => {
            let o = crate::ir::connive_subject(e).cloned().unwrap_or(ObjectRef::This);
            format!("{} connives", subject(&ObjectSet::One(o), t))
        }
        // "exile the top two cards of your library, then choose one of them.
        // you may play that card this turn" (Party Thrasher).
        Effect::Seq(v)
            if matches!(v.as_slice(), [
                Effect::Exile { what: ObjectSet::TopOfLibrary { owner: PlayerRef::You, count: Quantity::Fixed(_) }, face_down: false, remember: Some(a) },
                Effect::ChooseRemembered { from: b, count: 1, remember: c },
                Effect::MayPlay { what: ObjectSet::One(ObjectRef::Remembered(d)), lands: true, any_mana: false, while_exiled: false, until_next_turn: false, until_end_step: false, free: false, only: None, owner_draws: false, until_another_exiled: false, if_control: None },
            ] if a == b && c == d) =>
        {
            match v.first() {
                Some(Effect::Exile { what: ObjectSet::TopOfLibrary { count: Quantity::Fixed(n), .. }, .. }) => format!(
                    "exile the top {} cards of your library, then choose one of them. you may play that card this turn",
                    number_word(u32::try_from(*n).unwrap_or(0))
                ),
                _ => String::new(),
            }
        }
        // "exile the top card of your library. you may play it until you
        // exile another card with ~" (Unstable Amulet).
        Effect::Seq(v)
            if matches!(v.as_slice(), [
                Effect::Exile { what: ObjectSet::TopOfLibrary { owner: PlayerRef::You, count: Quantity::Fixed(1) }, face_down: false, remember: Some(a) },
                Effect::MayPlay { what: ObjectSet::One(ObjectRef::Remembered(b)), until_another_exiled: true, .. },
            ] if a == b) =>
        {
            "exile the top card of your library. you may play it until you exile another card with ~".into()
        }
        // Etali, Primal Conqueror.
        Effect::Seq(v)
            if let [
                Effect::ForEachPlayer {
                    players: PlayerRel::Any,
                    effect: each,
                },
                Effect::CastAnyNumberFree(ObjectSet::One(ObjectRef::Remembered(b))),
            ] = v.as_slice()
                && let Effect::AsPlayer {
                    who: PlayerRef::Each,
                    effect: x,
                } = &**each
                && let Effect::ExileUntil {
                    until,
                    named_differently_from: None,
                    hit,
                    ..
                } = &**x
                && hit == b
                && until.not_types == ["land"] =>
        {
            "each player exiles cards from the top of their library until they exile a nonland card. you may cast any number of spells from among the nonland cards exiled this way without paying their mana costs".into()
        }
        Effect::GetPoison {
            who: PlayerRef::Triggering,
            count: Quantity::Expr(QuantityExpr::TriggeringAmount),
        } => "that player gets that many poison counters".into(),
        // "exile the top three cards of your library. choose one. you may
        // play that card this turn" (Chandra, Flameshaper).
        Effect::Seq(v)
            if let [
                Effect::Exile {
                    what:
                        ObjectSet::TopOfLibrary {
                            owner: PlayerRef::You,
                            count: Quantity::Fixed(n),
                        },
                    face_down: false,
                    remember: Some(a),
                },
                Effect::ChooseOneOf {
                    what: ObjectSet::One(ObjectRef::Remembered(b)),
                    remember: c,
                },
                Effect::MayPlay {
                    what: ObjectSet::One(ObjectRef::Remembered(d)),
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
            ] = v.as_slice()
                && a == b
                && c == d =>
        {
            format!(
                "exile the top {n} cards of your library. choose one. you may play that card this turn"
            )
        }
        // "… you may play that card without paying its mana cost" (Mind's
        // Desire).
        Effect::Seq(v)
            if matches!(v.as_slice(), [
                Effect::Exile { what: ObjectSet::TopOfLibrary { .. }, face_down: false, remember: Some(a) },
                Effect::MayPlay { what: ObjectSet::One(ObjectRef::Remembered(b)), lands: true, while_exiled: false, free: true, only: None, owner_draws: false, until_another_exiled: false, if_control: None, .. },
            ] if a == b) =>
        {
            impulse_text(v, t)
        }
        // "shuffle your library. then [impulse]" (Mind's Desire).
        Effect::Seq(v)
            if matches!(v.as_slice(), [Effect::Shuffle(PlayerRef::You), Effect::Seq(w)]
                if matches!(w.as_slice(), [Effect::Exile { what: ObjectSet::TopOfLibrary { .. }, .. }, Effect::MayPlay { .. }])) =>
        {
            format!("shuffle your library. then {}", effect(&v[1], t))
        }
        // Impulse draw from any library, a counted number of cards, or
        // "until your next end step" (Rakdos, the Muscle).
        Effect::Seq(v)
            if matches!(v.as_slice(), [
                Effect::Exile { what: ObjectSet::TopOfLibrary { owner, count }, face_down: false, remember: Some(a) },
                Effect::MayPlay { what: ObjectSet::One(ObjectRef::Remembered(b)), lands: true, while_exiled: false, free: false, only: None, owner_draws: false, any_mana, until_end_step, .. },
            ] if a == b && (*owner != PlayerRef::You || *any_mana || *until_end_step || matches!(count, Quantity::Expr(e) if !matches!(e, QuantityExpr::TriggeringAmount)))) =>
        {
            impulse_text(v, t)
        }
        // Impulse draw: "exile the top two cards of your library. until the
        // end of your next turn, you may play those cards".
        Effect::Seq(v)
            if matches!(v.as_slice(), [
                Effect::Exile { what: ObjectSet::TopOfLibrary { owner: PlayerRef::You, count: Quantity::Fixed(_) | Quantity::Expr(QuantityExpr::TriggeringAmount) }, face_down: false, remember: Some(a) },
                Effect::MayPlay { what: ObjectSet::One(ObjectRef::Remembered(b)), lands: true, any_mana: false, while_exiled: false, free: false, only: None, owner_draws: false, .. },
            ] if a == b) =>
        {
            let (n, next) = match v.as_slice() {
                [
                    Effect::Exile {
                        what: ObjectSet::TopOfLibrary { count: Quantity::Fixed(n), .. },
                        ..
                    },
                    Effect::MayPlay { until_next_turn, .. },
                ] => (*n, *until_next_turn),
                [_, Effect::MayPlay { until_next_turn, .. }] => (0, *until_next_turn),
                _ => (1, false),
            };
            let (head, them) = match n {
                0 => ("exile that many cards from the top of your library".to_owned(), "them"),
                1 => ("exile the top card of your library".to_owned(), "it"),
                n => (format!("exile the top {n} cards of your library"), "them"),
            };
            if next {
                format!("{head}. until the end of your next turn, you may play {them}")
            } else {
                format!("{head}. you may play {them} this turn")
            }
        }
        Effect::Seq(v)
            if matches!(v.as_slice(), [
                Effect::Choose { what: crate::ir::ChoiceSpec::Color | crate::ir::ChoiceSpec::ColorOrColorless, store: a },
                Effect::ProtectionFromChosenColor { store: b, .. },
            ] if a == b) =>
        {
            let from = if matches!(
                &v[0],
                Effect::Choose {
                    what: crate::ir::ChoiceSpec::ColorOrColorless,
                    ..
                }
            ) {
                "colorless or from the color of your choice"
            } else {
                "the color of your choice"
            };
            match &v[1] {
                Effect::ProtectionFromChosenColor { what, .. } => format!(
                    "{} gains protection from {from} until end of turn",
                    objects(what, t)
                ),
                _ => String::new(),
            }
        }
        // A target already named is "it" afterwards ("… untap it").
        // "that token gains haste and \"when this token dies, draw a card.\"" (Jaxis).
        Effect::Seq(v)
            if let [
                Effect::GainKeywordForever {
                    what,
                    keyword: Keyword::Haste,
                },
                Effect::GainAbility {
                    what: w2,
                    ability,
                    permanent: true,
                },
            ] = v.as_slice()
                && what == w2 =>
        {
            format!(
                "{} gain haste and {}",
                subject(what, t),
                quoted_token_ability(ability)
            )
        }
        // Hall of the Bandit Lord's mana rider.
        Effect::Seq(v)
            if let [add @ Effect::AddMana { .. }, Effect::HasteIfSpentOnCreature { until_end_of_turn }] =
                v.as_slice() =>
        {
            if *until_end_of_turn {
                format!(
                    "{}. if any of that mana is spent on a creature spell, it gains haste until end of turn",
                    effect(add, t)
                )
            } else {
                format!(
                    "{}. if that mana is spent on a creature spell, it gains haste",
                    effect(add, t)
                )
            }
        }
        // "target player draws three cards, then discards three cards".
        Effect::Seq(v)
            if let [
                Effect::Draw { who, amount: d },
                Effect::Discard {
                    who: w2,
                    what: DiscardSpec::Chosen { count, filter },
                },
            ] = v.as_slice()
                && who == w2
                && *who != PlayerRef::You
                && *filter == ObjectFilter::default() =>
        {
            let s = player(who, t);
            format!(
                "{s} {} {} {}, then discards {} {}",
                verb(&s, "draw"),
                qty(d),
                plural_word("card", d),
                qty(count),
                plural_word("card", count)
            )
        }
        // Glimpse the Impossible.
        Effect::Seq(v)
            if let [first @ .., Effect::Delayed { effect: d, about: None, .. }] = v.as_slice()
                && first.len() == 2
                && let Effect::Seq(dv) = &**d
                && let [Effect::Move { to: Destination::Graveyard, .. }, Effect::CreateToken { .. }] = dv.as_slice() =>
        {
            format!(
                "{}{}",
                effect(&Effect::Seq(first.to_vec()), t),
                crate::parse::GLIMPSE_TAIL
            )
        }
        // Valakut Awakening.
        Effect::Seq(_) if *e == crate::parse::valakut_awakening() => {
            crate::parse::VALAKUT_AWAKENING.into()
        }
        // Hellkite Courser.
        Effect::May(_) if *e == crate::parse::hellkite_commander() => "you may put a commander you own from the command zone onto the battlefield. it gains haste. return it to the command zone at the beginning of the next end step".into(),
        // Flameshape.
        Effect::Seq(v)
            if let [Effect::Exile { what: ObjectSet::TopOfLibrary { owner: PlayerRef::You, count: Quantity::Fixed(n) }, face_down: true, remember: Some(a) }, Effect::MayPlay { what: ObjectSet::One(ObjectRef::Remembered(b)), lands: true, while_exiled: true, if_control: Some(f), .. }] =
                v.as_slice()
                && a == b =>
        {
            let mut f = f.clone();
            f.controller = PlayerRel::Any;
            let what = filter_phrase(&f, false);
            let article = if what.starts_with(['a', 'e', 'i', 'o', 'u']) { "an" } else { "a" };
            format!(
                "look at the top {} cards of your library and exile them face down. for as long as they remain exiled, you may play them if you control {article} {what}",
                number_word(u32::try_from(*n).unwrap_or(0)),
            )
        }
        // Discover N (CR 701.57a).
        e @ Effect::Seq(v)
            if let Some(Effect::CascadeExile { max: Some(q), hit, .. }) = v.first()
                && hit == "discover_hit"
                && *e == crate::parse::discover(q.clone()) =>
        {
            match q {
                Quantity::Fixed(n) => format!("discover {n}"),
                _ => "discover x".into(),
            }
        }
        // Zoyowa's Justice.
        Effect::Seq(v)
            if let [Effect::Move { what: ObjectSet::One(ObjectRef::Target(i)), to: Destination::TopOfLibrary, under_owners: false }, Effect::Shuffle(PlayerRef::OwnerOf(ObjectRef::Target(j))), rest @ ..] = v.as_slice()
                && i == j =>
        {
            let target = target_phrase(t, *i);
            let head = format!("the owner of {target} shuffles it into their library");
            match rest {
                [] => head,
                [Effect::AsPlayer { who: PlayerRef::OwnerOf(ObjectRef::Target(k)), effect: d }]
                    if k == i
                        && **d == crate::parse::discover(Quantity::Expr(QuantityExpr::ManaValueOf(ObjectRef::Target(*i)))) =>
                {
                    format!("{head}. then that player discovers x, where x is its mana value")
                }
                _ => format!("{head}. <then>"),
            }
        }
        // Spelunking.
        Effect::If {
            condition: Condition::RememberedMatches { name, filter: f },
            then,
            otherwise: None,
        } if name == "put_onto_battlefield"
            && f.zone == Some(ZoneName::Battlefield)
            && f.subtypes.len() == 1
            && *f == (ObjectFilter { zone: Some(ZoneName::Battlefield), subtypes: f.subtypes.clone(), ..ObjectFilter::default() }) =>
        {
            let w = f.subtypes[0].to_lowercase();
            format!(
                "if you put {} {w} onto the battlefield this way, {}",
                article(&w),
                effect(then, t)
            )
        }
        // Gogo, Mysterious Mime.
        Effect::Seq(v)
            if v.len() >= 2
                && let [Effect::Pump { what: ObjectSet::One(ObjectRef::This), power: Quantity::Fixed(p), toughness: Quantity::Fixed(q) }, Effect::Pump { what: ObjectSet::One(ObjectRef::Target(i)), power: Quantity::Fixed(p2), toughness: Quantity::Fixed(q2) }, rest @ ..] = v.as_slice()
                && p == p2
                && q == q2 =>
        {
            let this = ObjectSet::One(ObjectRef::This);
            let that = ObjectSet::One(ObjectRef::Target(*i));
            let haste = [
                Effect::GainKeyword { what: this.clone(), keyword: Keyword::Haste },
                Effect::GainKeyword { what: that.clone(), keyword: Keyword::Haste },
            ];
            let attack = [
                Effect::AttackThisTurnIfAble(this.clone()),
                Effect::AttackThisTurnIfAble(that.clone()),
            ];
            let (has_haste, rest) = match rest.strip_prefix(&haste[..]) {
                Some(r) => (true, r),
                None => (false, rest),
            };
            let (has_attack, rest) = match rest.strip_prefix(&attack[..]) {
                Some(r) => (true, r),
                None => (false, rest),
            };
            let sign = |n: i64| if n < 0 { format!("{n}") } else { format!("+{n}") };
            let mut s = format!("~ and that creature each get {}/{}", sign(*p), sign(*q));
            if has_haste {
                s.push_str(" and gain haste");
            }
            s.push_str(" until end of turn");
            if has_attack {
                s.push_str(" and attack this turn if able");
            }
            if !rest.is_empty() {
                s.push_str(" <more>");
            }
            s
        }
        // Clown Car.
        Effect::Seq(v)
            if let [Effect::RollDice { count, sides: 6, odd: o, even: ev }, a, b] = v.as_slice()
                && o == "odd"
                && ev == "even" =>
        {
            let one = |e: &Effect| match e {
                Effect::CreateToken { token, count: Quantity::Expr(QuantityExpr::Var(v)), controller, attacking, tapped, remember } if v == "odd" => Some(Effect::CreateToken {
                    token: token.clone(),
                    count: Quantity::Fixed(1),
                    controller: controller.clone(),
                    attacking: *attacking,
                    tapped: *tapped,
                    remember: remember.clone(),
                }),
                Effect::PutCounters { what, counter, amount: Quantity::Expr(QuantityExpr::Var(v)) } if v == "even" => Some(Effect::PutCounters {
                    what: what.clone(),
                    counter: *counter,
                    amount: Quantity::Fixed(1),
                }),
                _ => None,
            };
            let n = match count {
                Quantity::Expr(QuantityExpr::X) => "x".to_owned(),
                Quantity::Fixed(k) => number_word(u32::try_from(*k).unwrap_or(0)).to_owned(),
                _ => "<n>".to_owned(),
            };
            match (one(a), one(b)) {
                (Some(a), Some(b)) => format!(
                    "roll {n} six-sided dice. for each odd result, {}. for each even result, {}",
                    effect(&a, t),
                    effect(&b, t)
                ),
                _ => "<roll dice>".into(),
            }
        }
        // Bottle-Cap Blast.
        Effect::Seq(v)
            if let [damage @ Effect::DealDamage { .. }, Effect::CreateToken { count: Quantity::Expr(QuantityExpr::Var(var)), .. }] =
                v.as_slice()
                && var == "excess" =>
        {
            let Effect::CreateToken { token, controller, attacking, tapped, remember, .. } = &v[1] else {
                unreachable!()
            };
            let two = effect(
                &Effect::CreateToken {
                    token: token.clone(),
                    count: Quantity::Fixed(2),
                    controller: controller.clone(),
                    attacking: *attacking,
                    tapped: *tapped,
                    remember: remember.clone(),
                },
                t,
            );
            format!(
                "{}. if excess damage was dealt to a permanent this way, create that many {}",
                effect(damage, t),
                two.strip_prefix("create 2 ").or_else(|| two.strip_prefix("create two ")).unwrap_or(&two)
            )
        }
        // The Last Agni Kai.
        Effect::Seq(v)
            if let [fight @ Effect::Fight { .. }, Effect::AddMana { mana: ManaSpec::Times { mana, times: Quantity::Expr(QuantityExpr::Var(var)) }, .. }] =
                v.as_slice()
                && mana == "{R}"
                && var == "excess" =>
        {
            format!(
                "{}. if the creature the opponent controls is dealt excess damage this way, add that much {{r}}",
                effect(fight, t)
            )
        }
        Effect::KeepUnspentMana(sym) => {
            let word = match sym.as_str() {
                "{W}" => "white",
                "{U}" => "blue",
                "{B}" => "black",
                "{R}" => "red",
                "{G}" => "green",
                _ => "<mana>",
            };
            format!("until end of turn, you don't lose unspent {word} mana as steps and phases end")
        }
        // Goblin Welder.
        Effect::If {
            condition: Condition::TargetsLegal(2),
            then,
            otherwise: None,
        } if matches!(&**then, Effect::Seq(v) if matches!(v.as_slice(), [
                Effect::Sacrifice { who: PlayerRef::ControllerOf(ObjectRef::Target(0)), what: ObjectSet::One(ObjectRef::Target(0)) },
                Effect::Move { what: ObjectSet::One(ObjectRef::Target(1)), to: Destination::Battlefield, under_owners: true },
            ]))
            && matches!(t.get(1).map(|s| &s.what), Some(TargetKind::Object(f)) if f.owner_controls_target == Some(0)
                && f.zone == Some(ZoneName::Graveyard) && f.types == ["artifact"])
            && matches!(t.first().map(|s| &s.what), Some(TargetKind::Object(f)) if f.types == ["artifact"] && f.zone.is_none()) =>
        {
            "choose target artifact a player controls and target artifact card in that player's graveyard. if both targets are still legal as this ability resolves, that player simultaneously sacrifices the artifact and returns the artifact card to the battlefield".into()
        }
        // "target player scries x, then draws a card" (Kozilek's Command).
        Effect::Seq(v)
            if let [scry @ Effect::Scry { who, .. }, Effect::Draw { who: w2, amount: d }] =
                v.as_slice()
                && who == w2
                && *who != PlayerRef::You =>
        {
            let draws = if *d == Quantity::Fixed(1) {
                "a card".to_string()
            } else {
                format!("{} {}", qty(d), plural_word("card", d))
            };
            format!("{}, then draws {draws}", effect(scry, t))
        }
        // "attach an Equipment you control to ~" (Yuffie).
        Effect::Seq(v)
            if matches!(v.as_slice(), [
                Effect::ChooseOneOf { what: ObjectSet::All(_), remember: r },
                Effect::Attach { what: Some(ObjectRef::Remembered(w)), to: ObjectRef::This, bound: false },
            ] if r == "attach" && w == "attach") =>
        {
            let Effect::ChooseOneOf { what: ObjectSet::All(f), .. } = &v[0] else {
                return String::new();
            };
            let p = filter_phrase(f, false);
            format!("attach {} {p} to ~", article(&p))
        }
        // Winota: ". it gains indestructible until end of turn" on the taken card.
        Effect::Seq(v)
            if matches!(v.as_slice(), [Effect::LookAtTop {
                take: Some(crate::ir::TakeSpec { remember: Some(r), .. }),
                ..
            }, _] if r == "taken") =>
        {
            let mut look = v[0].clone();
            if let Effect::LookAtTop { take: Some(t), .. } = &mut look {
                t.remember = None;
            }
            let then = serde_json::to_string(&v[1])
                .ok()
                .map(|j| j.replace(r#"{"one":{"remembered":"taken"}}"#, r#"{"one":"this"}"#))
                .and_then(|j| serde_json::from_str::<Effect>(&j).ok())
                .map(|e| effect(&e, t))
                .unwrap_or_default();
            let look = effect(&look, t);
            match (look.split_once(". put the rest"), then.strip_prefix("~ ")) {
                (Some((a, b)), Some(then)) => format!("{a}. it {then}. put the rest{b}"),
                _ => String::new(),
            }
        }
        // "untap it and remove it from combat" (Gustcloak Runner).
        Effect::Seq(v)
            if matches!(v.as_slice(), [Effect::Untap(a), Effect::RemoveFromCombat(b)] if a == b) =>
        {
            let Effect::Untap(a) = &v[0] else { unreachable!() };
            format!("untap {} and remove it from combat", objects(a, t))
        }
        // "~ becomes the creature type of your choice until end of turn".
        Effect::Seq(v)
            if matches!(v.as_slice(), [Effect::Choose { what: ChoiceSpec::CreatureType, store }, Effect::BecomeChosenCreatureType { store: s2, .. }] if store == "become_type" && s2 == store) =>
        {
            let Some(Effect::BecomeChosenCreatureType { what, .. }) = v.get(1) else {
                unreachable!()
            };
            let who = match what {
                ObjectSet::One(ObjectRef::This) => "~".to_owned(),
                ObjectSet::One(ObjectRef::AttachedTo) => "enchanted creature".to_owned(),
                _ => format!("<{what:?}>"),
            };
            format!("{who} becomes the creature type of your choice until end of turn")
        }
        Effect::RemoveFromCombat(what) => format!("remove {} from combat", objects(what, t)),
        Effect::BecomeChosenCreatureType { what, store }
            if store == "chosen_type"
                && *what
                    == ObjectSet::All(ObjectFilter {
                        types: vec!["creature".into()],
                        controller: PlayerRel::You,
                        ..ObjectFilter::default()
                    }) =>
        {
            "each creature you control becomes that type until end of turn".into()
        }
        Effect::Seq(v) => {
            let mut seen: Vec<u8> = Vec::new();
            let mut parts = Vec::new();
            for x in v {
                let mut s = effect(x, t);
                let refs = target_refs(x);
                for i in refs.iter().filter(|i| seen.contains(i)) {
                    s = replace_phrase(&s, &target_phrase(t, *i), "it");
                }
                for i in refs {
                    if !seen.contains(&i) {
                        seen.push(i);
                    }
                }
                parts.push(s);
            }
            parts.join(". ")
        }
        Effect::May(x)
            if matches!(&**x, Effect::Cast { what: ObjectSet::ChosenFrom { zone: crate::ir::ZoneName::Hand, .. }, without_paying: true }) =>
        {
            match &**x {
                Effect::Cast {
                    what: ObjectSet::ChosenFrom { filter, .. },
                    ..
                } => format!(
                    "you may cast a {} from your hand without paying its mana cost",
                    card_phrase(filter).replacen("card", "spell", 1)
                ),
                _ => String::new(),
            }
        }
        // "you may have it fight target creature you don't control".
        Effect::May(x) if matches!(&**x, Effect::Fight { .. }) => match &**x {
            Effect::Fight { a, b } => {
                format!("you may have {} fight {}", objects(a, t), objects(b, t))
            }
            _ => String::new(),
        },
        Effect::May(x)
            if let Effect::WithX { x: q, effect: look } = &**x
                && let Effect::LookAtTop {
                    count: Quantity::Expr(QuantityExpr::X),
                    take: Some(crate::ir::TakeSpec { up_to, to: Destination::TopOfLibrary, .. }),
                    ..
                } = &**look
                && let Some(q) = equal_qty(q) =>
        {
            format!(
                "you may look at the top x cards of your library, where x is {q}. if you do, put {up_to} of them on top of your library and the rest on the bottom of your library in any order"
            )
        }
        Effect::May(x) => format!("you may {}", effect(x, t)),
        Effect::Detain(o) => format!("detain {}", objects(o, t)),
        Effect::RememberCardTypes { of, .. } => {
            format!("note the card types of {}", objects(&ObjectSet::One(of.clone()), t))
        }
        Effect::CostMoreUntilYourNextTurn { spells, amount }
        | Effect::CostLessUntilYourNextTurn { spells, amount } => {
            let mut g = spells.clone();
            let rel = g.controller;
            g.controller = PlayerRel::Any;
            let adj = spell_adjectives(&g);
            let sep = if adj.is_empty() { "" } else { " " };
            let (who, dir) = match (e, rel) {
                (Effect::CostMoreUntilYourNextTurn { .. }, PlayerRel::Opponent) => {
                    ("your opponents", "more")
                }
                (Effect::CostLessUntilYourNextTurn { .. }, PlayerRel::You) => ("you", "less"),
                _ => return format!("<{e:?}>"),
            };
            format!("until your next turn, {adj}{sep}spells {who} cast cost {{{amount}}} {dir} to cast")
        }
        Effect::WithX { x, effect: e } => {
            format!("{}, where x is {}", effect(e, t), equal_qty(x).unwrap_or_default())
        }
        Effect::WhileSourceTapped {
            effect: x,
            control,
            control_only,
        } => {
            let tail = if *control_only {
                "for as long as you control ~"
            } else if *control {
                "for as long as you control ~ and ~ remains tapped"
            } else {
                "for as long as ~ remains tapped"
            };
            let inner = effect(x, t);
            if let Some(head) = inner.strip_suffix("next untap step") {
                format!("{head}untap step {tail}")
            } else {
                inner
                    .replacen(" and gain ", " and have ", 1)
                    .replace("until end of turn", tail)
            }
        }
        Effect::DealDamage { to, amount } => {
            let to = match to {
                Recipient::Target(i) => target_phrase(t, *i),
                Recipient::Player(p) => player(p, t),
                Recipient::Object(ObjectRef::Triggering) => "that creature".into(),
                Recipient::Object(_) => "<object>".into(),
                Recipient::Each(f) => {
                    format!("each {}", filter_phrase(f, false).replacen("another ", "other ", 1))
                }
                Recipient::Set(s) => objects(s, t),
            };
            match equal_qty(amount) {
                Some(q) => format!("~ deals damage equal to {q} to {to}"),
                None => format!("~ deals {} damage to {to}", qty(amount)),
            }
        }
        Effect::ForEachPlayer {
            players: PlayerRel::Opponent,
            effect: inner,
        } if matches!(&**inner, Effect::DealDamageFrom { from: ObjectRef::Triggering, to: Recipient::Player(PlayerRef::Each), .. }) => {
            match &**inner {
                Effect::DealDamageFrom { amount, .. } => {
                    format!("that creature deals {} damage to each opponent", qty(amount))
                }
                _ => String::new(),
            }
        }
        Effect::ForEachPlayer { players, effect: inner }
            if matches!(
                &**inner,
                Effect::Exile {
                    what: ObjectSet::Zone {
                        owner: PlayerRef::Each,
                        zone: crate::ir::ZoneName::Graveyard,
                    },
                    face_down: false,
                    remember: None,
                }
            ) && matches!(players, crate::ir::PlayerRel::Any | crate::ir::PlayerRel::Opponent) =>
        {
            if *players == crate::ir::PlayerRel::Any {
                "exile all graveyards".into()
            } else {
                "exile each opponent's graveyard".into()
            }
        }
        Effect::ForEachPlayer {
            players,
            effect: inner,
        } => {
            let who = match players {
                PlayerRel::Opponent => "each opponent",
                PlayerRel::You => "you",
                PlayerRel::Any => "each player",
            };
            match &**inner {
                Effect::Seq(v)
                    if matches!(v.as_slice(), [Effect::Draw { amount: Quantity::Fixed(_), .. }, Effect::LoseLife { amount: Quantity::Fixed(_), .. }]) =>
                {
                    match v.as_slice() {
                        [Effect::Draw { amount: d, .. }, Effect::LoseLife { amount: l, .. }] => format!(
                            "{who} draws {} {} and loses {} life",
                            qty(d),
                            plural_word("card", d),
                            qty(l)
                        ),
                        _ => String::new(),
                    }
                }
                Effect::DealDamage { amount, .. } => match equal_qty(amount) {
                    Some(q) => format!("~ deals damage equal to {q} to {who}"),
                    None => format!("~ deals {} damage to {who}", qty(amount)),
                },
                Effect::LoseLife { amount, .. } => format!("{who} loses {} life", qty(amount)),
                Effect::GetPoison { count, .. } => format!(
                    "{who} gets {} poison {}",
                    qty(count),
                    plural_word("counter", count)
                ),
                Effect::Draw { amount, .. } => format!(
                    "{who} draws {} {}",
                    qty(amount),
                    plural_word("card", amount)
                ),
                Effect::Discard {
                    what: DiscardSpec::Chosen { count, .. },
                    ..
                } => format!(
                    "{who} discards {} {}",
                    qty(count),
                    plural_word("card", count)
                ),
                Effect::GainLife { amount, .. } => format!("{who} gains {} life", qty(amount)),
                e @ Effect::Sacrifice { .. } => format!("{who} {}", sacrifices(e)),
                Effect::Mill { count, .. } => {
                    format!("{who} mills {} {}", qty(count), plural_word("card", count))
                }
                Effect::Move {
                    what:
                        ObjectSet::ChosenFrom {
                            zone: crate::ir::ZoneName::Graveyard,
                            filter,
                            count: Quantity::Fixed(1),
                            ..
                        },
                    to: Destination::Battlefield,
                    under_owners: true,
                } => {
                    let c = card_phrase(filter);
                    let a = if c.starts_with(['a', 'e', 'i', 'o', 'u']) { "an" } else { "a" };
                    format!("{who} puts {a} {c} from their graveyard onto the battlefield")
                }
                other => format!("<each {other:?}>"),
            }
        }
        // "destroy all artifacts, creatures, and enchantments" (Nevinyrral's
        // Disk): every listed kind.
        Effect::Destroy(ObjectSet::All(f)) | Effect::DestroyNoRegen(ObjectSet::All(f))
            if f.any_of.len() >= 2 && f.controller == PlayerRel::Any =>
        {
            let kinds: Vec<String> = f.any_of.iter().map(|g| filter_phrase(g, true)).collect();
            let list = match kinds.as_slice() {
                [a, b] => format!("{a} and {b}"),
                [init @ .., last] => format!("{}, and {last}", init.join(", ")),
                [] => String::new(),
            };
            let no_regen = if matches!(e, Effect::DestroyNoRegen(_)) {
                ". they can't be regenerated"
            } else {
                ""
            };
            format!("destroy all {list}{no_regen}")
        }
        Effect::Destroy(o) => format!("destroy {}", objects(o, t)),
        Effect::DestroyNoRegen(o) => {
            format!("destroy {}. they can't be regenerated", objects(o, t))
        }
        Effect::Exile {
            what:
                ObjectSet::Zone {
                    owner: PlayerRef::Target(i),
                    zone: crate::ir::ZoneName::Graveyard,
                },
            ..
        } => format!("exile {}'s graveyard", target_phrase(t, *i)),
        Effect::Exile {
            what:
                ObjectSet::ChosenFrom {
                    who: who @ PlayerRef::Target(_),
                    zone: ZoneName::Graveyard,
                    filter,
                    count: Quantity::Fixed(1),
                },
            face_down: false,
            remember: None,
        } if *filter == ObjectFilter::default() => {
            format!("{} exiles a card from their graveyard", player(who, t))
        }
        Effect::Exile {
            what:
                ObjectSet::ChosenFrom {
                    who: who @ PlayerRef::Target(_),
                    zone: ZoneName::Hand,
                    filter,
                    count: Quantity::Fixed(1),
                },
            face_down: false,
            remember: None,
        } if *filter == ObjectFilter::default() => {
            format!("{} exiles a card from their hand", player(who, t))
        }
        Effect::Exile { what, .. } => format!("exile {}", objects(what, t)),
        Effect::Tap(o) => format!("tap {}", objects(o, t)),
        Effect::UntapUpTo { filter, count } => format!(
            "untap up to {count} {}",
            filter_phrase(filter, *count != 1)
        ),
        Effect::Discard {
            who: PlayerRef::You,
            what: DiscardSpec::Hand,
        } => "discard your hand".into(),
        Effect::LookAtTop {
            who: PlayerRef::You,
            count,
            take:
                Some(crate::ir::TakeSpec {
                    up_to,
                    to: Destination::Hand,
                    exactly: true,
                    remember: None,
                    filter,
                }),
            rest,
        } if *filter == ObjectFilter::default()
            && matches!(rest, crate::ir::RestOrder::BottomAnyOrder)
            && *count == Quantity::Fixed(i64::from(*up_to) + 1) =>
        {
            format!(
                "look at the top {} cards of your library. put {up_to} of them into your hand and the other on the bottom of your library",
                qty(count)
            )
        }
        Effect::LookAtTop {
            who: PlayerRef::You,
            count,
            take:
                Some(crate::ir::TakeSpec {
                    up_to,
                    to: Destination::Hand,
                    exactly: true,
                    remember: None,
                    filter,
                }),
            rest,
        } if *filter == ObjectFilter::default()
            && matches!(rest, crate::ir::RestOrder::BottomAnyOrder | crate::ir::RestOrder::BottomRandom) =>
        {
            format!(
                "look at the top {} cards of your library. put {up_to} of them into your hand and the rest on the bottom of your library in {}",
                qty(count),
                if matches!(rest, crate::ir::RestOrder::BottomAnyOrder) {
                    "any order"
                } else {
                    "a random order"
                }
            )
        }
        Effect::LookAtTop {
            who: PlayerRef::You,
            count,
            take:
                Some(crate::ir::TakeSpec {
                    up_to: u32::MAX,
                    to,
                    exactly: false,
                    remember: None,
                    filter,
                }),
            rest: crate::ir::RestOrder::Shuffle,
        } => {
            let place = match to {
                Destination::BattlefieldTapped => "onto the battlefield tapped",
                Destination::Battlefield => "onto the battlefield",
                _ => "into your hand",
            };
            format!(
                "look at the top {} cards of your library. put any number of {} from among them {place}, then shuffle",
                qty(count),
                card_phrase_n(filter, true)
            )
        }
        Effect::LookAtTop {
            who: PlayerRef::You,
            count,
            take:
                Some(crate::ir::TakeSpec {
                    up_to: 1,
                    to: to @ (Destination::Hand | Destination::Battlefield | Destination::BattlefieldTapped | Destination::BattlefieldAttacking),
                    exactly: false,
                    remember: None,
                    filter,
                }),
            rest,
        } if matches!(rest, crate::ir::RestOrder::BottomAnyOrder | crate::ir::RestOrder::BottomRandom) => {
            let how = match to {
                Destination::Hand => {
                    format!("reveal a {} from among them and put it into your hand", card_phrase(filter))
                }
                Destination::BattlefieldAttacking => format!(
                    "put a {} from among them onto the battlefield tapped and attacking",
                    card_phrase(filter)
                ),
                Destination::BattlefieldTapped => {
                    format!("put a {} from among them onto the battlefield tapped", card_phrase(filter))
                }
                _ => format!("put a {} from among them onto the battlefield", card_phrase(filter)),
            };
            format!(
                "look at the top {} cards of your library. you may {how}. put the rest on the bottom of your library in {}",
                qty(count),
                if matches!(rest, crate::ir::RestOrder::BottomAnyOrder) {
                    "any order"
                } else {
                    "a random order"
                }
            )
        }
        // Blossoming Tortoise.
        Effect::Move {
            what:
                ObjectSet::ChosenFrom {
                    who: PlayerRef::You,
                    zone: ZoneName::Graveyard,
                    filter,
                    count: Quantity::Fixed(1),
                },
            to: to @ (Destination::Battlefield | Destination::BattlefieldTapped | Destination::Hand),
            under_owners: false,
        } => {
            let noun = card_phrase(filter);
            format!(
                "return {} {noun} from your graveyard to {}",
                article(&noun),
                match to {
                    Destination::Hand => "your hand",
                    Destination::BattlefieldTapped => "the battlefield tapped",
                    _ => "the battlefield",
                }
            )
        }
        Effect::Move {
            what:
                ObjectSet::ChosenFrom {
                    who: PlayerRef::You,
                    zone: ZoneName::Hand,
                    filter,
                    count: Quantity::Fixed(1),
                },
            to: to @ (Destination::Battlefield | Destination::BattlefieldTapped),
            under_owners: false,
        } => format!(
            "put a {} from your hand onto the battlefield{}",
            card_phrase(filter),
            if matches!(to, Destination::BattlefieldTapped) { " tapped" } else { "" }
        ),
        Effect::If {
            condition:
                Condition::AtLeast(Quantity::Expr(QuantityExpr::Count(f)), Quantity::Fixed(n)),
            then,
            otherwise: None,
        } if f.zone == Some(ZoneName::Graveyard) && f.owner == PlayerRel::You => {
            let mut g = f.clone();
            g.zone = None;
            g.owner = PlayerRel::Any;
            let what = if g.types.is_empty() && g.any_of.is_empty() {
                "cards".to_owned()
            } else {
                card_phrase_n(&g, true)
            };
            format!(
                "if there are {n} or more {what} in your graveyard, {}",
                effect(then, t)
            )
        }
        Effect::LookAtTop {
            who: PlayerRef::Target(i),
            count: Quantity::Fixed(1),
            take: None,
            rest: crate::ir::RestOrder::TopAnyOrder,
        } => format!("look at the top card of {}'s library", target_phrase(t, *i)),
        // "look at the top three cards of your library, then put them back
        // in any order" (Halimar Depths).
        Effect::LookAtTop {
            who: PlayerRef::You,
            count,
            take: None,
            rest: crate::ir::RestOrder::TopAnyOrder,
        } => format!(
            "look at the top {} cards of your library, then put them back in any order",
            qty(count)
        ),
        // "put two of them into your hand and the rest into your graveyard"
        // (Strategic Planning).
        Effect::LookAtTop {
            who: PlayerRef::You,
            count,
            take:
                Some(crate::ir::TakeSpec {
                    up_to,
                    to: Destination::Hand,
                    exactly: true,
                    remember: None,
                    filter,
                }),
            rest: crate::ir::RestOrder::Graveyard,
        } if *filter == ObjectFilter::default() => format!(
            "look at the top {} cards of your library. put {up_to} of them into your hand and the rest into your graveyard",
            qty(count)
        ),
        // "look at the top three cards of your library. put one of them on
        // top of your library and the rest on the bottom of your library in
        // any order"; with "you may …, where x is …. if you do," (Cream of
        // the Crop).
        Effect::LookAtTop {
            who: PlayerRef::You,
            count,
            take:
                Some(crate::ir::TakeSpec {
                    up_to,
                    to: Destination::TopOfLibrary,
                    exactly: true,
                    remember: None,
                    filter,
                }),
            rest: crate::ir::RestOrder::BottomAnyOrder,
        } if *filter == ObjectFilter::default() => format!(
            "look at the top {} cards of your library. put {up_to} of them on top of your library and the rest on the bottom of your library in any order",
            qty(count)
        ),
        Effect::If {
            condition: Condition::Not(c),
            then,
            otherwise: None,
        } if matches!(&**c, Condition::AtLeast(Quantity::Expr(QuantityExpr::CountersOn { what: ObjectRef::This, .. }), Quantity::Fixed(1))) =>
        {
            let kind = match &**c {
                Condition::AtLeast(Quantity::Expr(QuantityExpr::CountersOn { counter, .. }), _) => {
                    counter_word(counter)
                }
                _ => String::new(),
            };
            format!("if there are no {kind} counters on ~, {}", effect(then, t))
        }
        // "if ~ was kicked, …" (CR 702.33d), "if you're the monarch, …
        // instead" (CR 608.2c).
        Effect::If {
            condition,
            then,
            otherwise: None,
        } if if_phrase(condition).is_some() => format!(
            "if {}, {}",
            if_phrase(condition).unwrap_or_default(),
            effect(then, t)
        ),
        Effect::If {
            condition,
            then,
            otherwise: Some(first),
        } if if_phrase(condition).is_some() => {
            // A target the first sentence named is "that creature" here.
            let mut s = effect(then, t);
            let later = target_refs(then);
            for i in target_refs(first).into_iter().filter(|i| later.contains(i)) {
                let again = match t.get(usize::from(i)).map(|x| &x.what) {
                    Some(TargetKind::Player(_)) => "that player",
                    _ => "it",
                };
                s = replace_phrase(&s, &target_phrase(t, i), again);
            }
            format!(
                "{}. if {}, {s} instead",
                effect(first, t),
                if_phrase(condition).unwrap_or_default()
            )
        }
        // "… if you controlled that permanent, draw a card" (Boomerang Basics).
        Effect::If {
            condition: Condition::TargetMatches { filter, .. },
            then,
            otherwise: Some(first),
        } if filter
            == &ObjectFilter {
                controller: PlayerRel::You,
                ..ObjectFilter::default()
            }
            && matches!(&**then, Effect::Seq(v) if v.len() == 2 && v[0] == **first) =>
        {
            let rest = match &**then {
                Effect::Seq(v) => effect(&v[1], t),
                _ => String::new(),
            };
            format!(
                "{}. if you controlled that permanent, {rest}",
                effect(first, t)
            )
        }
        Effect::Move {
            what: ObjectSet::All(f),
            to: Destination::Battlefield,
            under_owners,
        } if f.zone == Some(ZoneName::Graveyard) && f.owner == PlayerRel::Any => {
            let mut g = f.clone();
            g.zone = None;
            format!(
                "return all {} from all graveyards to the battlefield under {} control",
                card_phrase_n(&g, true),
                if *under_owners { "their owners'" } else { "your" }
            )
        }
        Effect::Move {
            what: ObjectSet::All(f),
            to: to @ (Destination::Battlefield | Destination::BattlefieldTapped | Destination::Hand),
            under_owners: false,
        } if f.zone == Some(ZoneName::Graveyard) && f.owner == PlayerRel::You => {
            let mut g = f.clone();
            g.zone = None;
            g.owner = PlayerRel::Any;
            format!(
                "return all {} from your graveyard to {}",
                card_phrase_n(&g, true),
                match to {
                    Destination::Hand => "your hand",
                    Destination::BattlefieldTapped => "the battlefield tapped",
                    _ => "the battlefield",
                }
            )
        }
        Effect::Untap(o) => format!("untap {}", objects(o, t)),
        Effect::TapOrUntap(o) => format!("tap or untap {}", objects(o, t)),
        Effect::Move {
            what:
                ObjectSet::ChosenFrom {
                    filter,
                    count: Quantity::Fixed(n),
                    ..
                },
            to: Destination::Hand,
            ..
        } => {
            if *n == 1 {
                format!("return a {} to its owner's hand", filter_phrase(filter, false))
            } else {
                format!("return {n} {} to their owner's hand", filter_phrase(filter, true))
            }
        }
        Effect::Move {
            what: what @ ObjectSet::One(ObjectRef::Target(i)),
            to: Destination::Hand,
            ..
        } if t.get(usize::from(*i)).is_some_and(|s| {
            matches!(&s.what, TargetKind::Object(f) if f.zone == Some(ZoneName::Graveyard) && f.owner == PlayerRel::You)
        }) =>
        {
            format!("return {} to your hand", objects(what, t))
        }
        Effect::Move {
            what: what @ ObjectSet::All(_),
            to: Destination::Hand,
            ..
        } => format!("return {} to their owners' hands", objects(what, t)),
        Effect::Move {
            what,
            to: Destination::Battlefield,
            under_owners: true,
        } => format!(
            "return {} to the battlefield under its owner's control",
            objects(what, t)
        ),
        // False Demise: the card the enchanted creature became.
        Effect::Move {
            what: ObjectSet::One(ObjectRef::Remembered(n)),
            to: Destination::Battlefield,
            under_owners: false,
        } if n == "became" => "return that card to the battlefield under your control".into(),
        Effect::MoveWithCounters {
            what,
            to: Destination::Battlefield,
            under_owners: true,
            counter,
            amount: Quantity::Fixed(amount),
        } => format!(
            "return {} to the battlefield under its owner's control with {} {} {} on it",
            objects(what, t),
            if *amount == 1 {
                "a".to_owned()
            } else {
                number_word(u32::try_from(*amount).unwrap_or(0))
            },
            counter_word(counter),
            if *amount == 1 { "counter" } else { "counters" }
        ),
        Effect::Move {
            what: what @ ObjectSet::One(ObjectRef::Target(i)),
            to: Destination::Battlefield,
            under_owners: false,
        } if t.get(usize::from(*i)).is_some_and(|s| {
            matches!(&s.what, TargetKind::Object(f) if f.owner == PlayerRel::You)
        }) =>
        {
            format!("return {} to the battlefield", objects(what, t))
        }
        Effect::Move {
            what,
            to: Destination::Hand,
            ..
        } => format!("return {} to its owner's hand", objects(what, t)),
        Effect::Sacrifice {
            who: PlayerRef::You,
            what:
                ObjectSet::ChosenFrom {
                    filter,
                    count: Quantity::Fixed(n),
                    ..
                },
        } => {
            if *n == 1 {
                format!("sacrifice a {}", filter_phrase(filter, false))
            } else {
                format!("sacrifice {n} {}", filter_phrase(filter, true))
            }
        }
        Effect::Sacrifice {
            who: PlayerRef::You,
            what,
        } => format!("sacrifice {}", objects(what, t)),
        // "target artifact creature's controller sacrifices it" (Arcum Dagsson).
        Effect::Sacrifice {
            who: PlayerRef::ControllerOf(ObjectRef::Target(i)),
            what: what @ ObjectSet::One(ObjectRef::Target(j)),
        } if i == j => format!("{}'s controller sacrifices it", objects(what, t)),
        Effect::Sacrifice { who, .. } if !sacrifices(e).is_empty() => {
            format!("{} {}", player(who, t), sacrifices(e))
        }
        Effect::Discard {
            who: PlayerRef::You,
            what: DiscardSpec::Chosen { count, .. },
        } => format!("discard {} {}", qty(count), plural_word("card", count)),
        Effect::Discard {
            who: PlayerRef::You,
            what: DiscardSpec::Random(count),
        } => format!(
            "discard {} {} at random",
            qty(count),
            plural_word("card", count)
        ),
        Effect::Discard {
            who,
            what: DiscardSpec::Chosen { count, .. },
        } => format!(
            "{} discards {} {}",
            player(who, t),
            qty(count),
            plural_word("card", count)
        ),
        // "target player discards x cards at random" (Mind Twist).
        Effect::Discard {
            who,
            what: DiscardSpec::Random(count),
        } => format!(
            "{} discards {} {} at random",
            player(who, t),
            qty(count),
            plural_word("card", count)
        ),
        Effect::PutCounters {
            what: ObjectSet::One(ObjectRef::This),
            counter,
            amount: Quantity::Expr(QuantityExpr::CountersOn { what: ObjectRef::This, counter: k }),
        } if k == counter => format!("double the number of {} counters on ~", counter_word(counter)),
        Effect::PutCounters {
            what: ObjectSet::ChosenFrom { filter, .. },
            counter: CounterKind::PlusOne,
            amount,
        } if filter.least_toughness => format!("bolster {}", qty(amount)),
        Effect::PutItsCounters { to, .. } => format!("put its counters on {}", objects(to, t)),
        // "put that many +1/+1 counters on it" (Westgate Regent).
        Effect::PutCounters {
            what,
            counter,
            amount: Quantity::Expr(QuantityExpr::TriggeringAmount),
        } => format!("put that many {} counters on {}", counter_word(counter), objects(what, t)),
        Effect::PutCounters {
            what,
            counter,
            amount,
        } => format!(
            "put {} {} {} on {}",
            qty(amount),
            counter_word(counter),
            plural_word("counter", amount),
            match what {
                // "on each creature you control".
                ObjectSet::All(f) => each_phrase(f),
                // "on each of up to two target creatures" (support).
                ObjectSet::One(ObjectRef::Target(i))
                    if t.get(usize::from(*i)).is_some_and(|s| s.up_to.is_some_and(|n| n > 1)) =>
                {
                    format!("each of {}", objects(what, t))
                }
                other => objects(other, t),
            }
        ),
        Effect::GainKeyword {
            what,
            keyword: Keyword::CanBlockAdditional,
        } => format!(
            "{} can block an additional creature this turn",
            subject(what, t)
        ),
        Effect::GainKeyword {
            what,
            keyword: Keyword::CanBlockAnyNumber,
        } => format!(
            "{} can block any number of creatures this turn",
            subject(what, t)
        ),
        Effect::GainKeyword {
            what,
            keyword: k @ (Keyword::CantBlock | Keyword::CantBeBlocked),
        } => format!(
            "{} {} this turn",
            subject(what, t),
            keyword(k).trim_start_matches("~ ")
        ),
        // Dwarven Armorer.
        Effect::IfDoes {
            who: PlayerRef::You,
            action,
            then,
            otherwise: Some(otherwise),
        } if matches!(&**then, Effect::Seq(v) if v.is_empty())
            && matches!(
                (&**action, &**otherwise),
                (
                    Effect::PutCounters { what: a, amount: Quantity::Fixed(1), .. },
                    Effect::PutCounters { what: b, amount: Quantity::Fixed(1), .. },
                ) if a == b
            ) =>
        {
            let (
                Effect::PutCounters {
                    what, counter: k1, ..
                },
                Effect::PutCounters { counter: k2, .. },
            ) = (&**action, &**otherwise)
            else {
                unreachable!()
            };
            format!(
                "put a {} counter or a {} counter on {}",
                counter_word(k1),
                counter_word(k2),
                objects(what, t)
            )
        }
        // Gingerbrute.
        Effect::GainAbility {
            what,
            ability,
            permanent: false,
        } if matches!(
            &**ability,
            crate::ir::Ability::Static(crate::ir::StaticAbility {
                effect: StaticEffect::Rule(crate::ir::RuleMod::CantBeBlockedExceptBy(_)),
                condition: None,
            })
        ) =>
        {
            let line = crate::render::render_line(&crate::parse::LineIr::Abilities(vec![(**ability).clone()]));
            let rest = line.strip_prefix("~ can't be blocked except by ").unwrap_or(&line);
            format!("{} can't be blocked this turn except by {rest}", subject(what, t))
        }
        // Restrain.
        Effect::GainAbility {
            what,
            ability,
            permanent: false,
        } if matches!(
            &**ability,
            crate::ir::Ability::Static(crate::ir::StaticAbility {
                effect: StaticEffect::Rule(crate::ir::RuleMod::PreventAllCombatDamageByThis),
                condition: None,
            })
        ) =>
        {
            format!(
                "prevent all combat damage that would be dealt by {} this turn",
                subject(what, t)
            )
        }
        // Compelled Duel.
        Effect::GainAbility {
            what,
            ability,
            permanent: false,
        } if matches!(
            &**ability,
            crate::ir::Ability::Static(crate::ir::StaticAbility {
                effect: StaticEffect::Rule(crate::ir::RuleMod::MustBeBlocked),
                condition: None,
            })
        ) =>
        {
            format!("{} must be blocked this turn if able", subject(what, t))
        }
        // Taunting Challenge.
        Effect::GainAbility {
            what,
            ability,
            permanent: false,
        } if matches!(
            &**ability,
            crate::ir::Ability::Static(crate::ir::StaticAbility {
                effect: StaticEffect::Rule(crate::ir::RuleMod::AllAbleBlockIt),
                condition: None,
            })
        ) =>
        {
            format!("all creatures able to block {} this turn do so", objects(what, t))
        }
        Effect::GainKeyword { what, keyword: k } => {
            format!("{} gain {} until end of turn", subject(what, t), keyword(k))
        }
        Effect::GainKeywordForever { what, keyword: k } => {
            format!("{} gain {}", subject(what, t), keyword(k))
        }
        Effect::LoseKeyword { what, keyword: k } => {
            format!("{} lose {} until end of turn", subject(what, t), keyword(k))
        }
        Effect::LoseAllAbilities { what, permanent } => {
            let s = subject(what, t);
            let v = if matches!(what, ObjectSet::All(_) | ObjectSet::ControlledBy { .. }) {
                "lose".to_owned()
            } else {
                verb(&s, "lose")
            };
            format!(
                "{s} {v} all abilities{}",
                if *permanent { "" } else { " until end of turn" }
            )
        }
        Effect::ReturnWithCounter { what, counter } => format!(
            "return {} to the battlefield with a {} counter on it",
            objects(what, t),
            counter_word(counter)
        ),
        Effect::PhaseOut { what } => format!("{} phase out", subject(what, t)),
        Effect::NoteManaSpent(_) => "note the type of mana spent to pay this activation cost".into(),
        Effect::GainActivatedAbilitiesOf {
            what: ObjectSet::One(ObjectRef::This),
            from: ObjectRef::Target(i),
        } => format!(
            "~ gains all activated abilities of {} until end of turn",
            target_phrase(t, *i)
        ),
        Effect::BecomePrepared(what) => format!("{} becomes prepared", subject(what, t)),
        Effect::Counter(o) => format!("counter {}", objects(o, t)),
        Effect::CounterToTopOfLibrary(o) => format!(
            "counter {}. if that spell is countered this way, put it on top of its owner's library instead of into that player's graveyard",
            objects(o, t)
        ),
        Effect::CounterAndExile(o) => format!("counter {}. if that spell is countered this way, exile it instead of putting it into its owner's graveyard", objects(o, t)),
        Effect::CounterAndSuspend { what, counters } => format!(
            "counter {}; exile it with {counters} time counters, and it gains suspend",
            objects(what, t)
        ),
        // "sacrifice ~ unless it escaped" (CR 702.138d).
        Effect::If {
            condition: Condition::Not(c),
            then,
            otherwise: None,
        } if **c == Condition::Escaped => format!("{} unless it escaped", effect(then, t)),
        // "sacrifice it unless {G} was spent to cast it" (Plaxmanta).
        Effect::If {
            condition: Condition::Not(c),
            then,
            otherwise: None,
        } if matches!(&**c, Condition::AtLeast(Quantity::Expr(QuantityExpr::ManaSpentOf { what: ObjectRef::This, .. }), Quantity::Fixed(1))) =>
        {
            let Condition::AtLeast(Quantity::Expr(QuantityExpr::ManaSpentOf { mana, .. }), _) = &**c else {
                unreachable!()
            };
            format!(
                "{} unless {} was spent to cast it",
                effect(then, t),
                mana.to_lowercase()
            )
        }
        Effect::Unless {
            payer,
            cost,
            effect: inner,
        } => {
            let who = player(payer, t);
            // "counter target spell unless its controller pays {1}. if that
            // spell is countered this way, exile it instead …" (Syncopate).
            if let Effect::CounterAndExile(o) = &**inner {
                return format!(
                    "counter {} unless {who} {} {}. if that spell is countered this way, exile it instead of putting it into its owner's graveyard",
                    objects(o, t),
                    verb(&who, "pay"),
                    costs(cost)
                );
            }
            // "unless you return a land you control to its owner's hand":
            // a non-mana cost is its own verb (CR 118.12).
            if matches!(cost.as_slice(), [CostPart::ReturnToHand { .. } | CostPart::Discard(_)]) {
                return format!("{} unless {who} {}", effect(inner, t), costs(cost));
            }
            format!(
                "{} unless {who} {} {}",
                effect(inner, t),
                verb(&who, "pay"),
                costs(cost)
            )
        }
        Effect::Draw {
            who: PlayerRef::You,
            amount: Quantity::Expr(QuantityExpr::TriggeringAmount),
        } => "draw that many cards".into(),
        Effect::Draw {
            who: PlayerRef::You,
            amount: Quantity::Expr(e),
        } if for_each_text(e).is_some() => format!(
            "draw a card for each {}",
            for_each_text(e).unwrap_or_default().replacen("another ", "other ", 1)
        ),
        Effect::GainLife {
            who: PlayerRef::You,
            amount: Quantity::Expr(QuantityExpr::TriggeringAmount),
        } => "you gain that much life".into(),
        Effect::GainLife {
            who: PlayerRef::You,
            amount: Quantity::Expr(e),
        } if for_each_text(e).is_some() => {
            format!("you gain 1 life for each {}", for_each_text(e).unwrap_or_default())
        }
        Effect::GainLife {
            who: PlayerRef::You,
            amount: Quantity::Expr(QuantityExpr::Times(q, n)),
        } if matches!(&**q, Quantity::Expr(e) if for_each_text(e).is_some()) => match &**q {
            Quantity::Expr(e) => format!(
                "you gain {n} life for each {}",
                for_each_text(e).unwrap_or_default()
            ),
            Quantity::Fixed(_) => String::new(),
        },
        Effect::PlayerRule {
            who: PlayerRef::You,
            rule: PlayerRuleKind::AdditionalLands(1),
            until_end_of_turn: true,
            for_rest_of_game: false,
        } => "you may play an additional land this turn".into(),
        Effect::PlayerRule {
            who,
            rule: PlayerRuleKind::CantPlayLands,
            until_end_of_turn: true,
            for_rest_of_game: false,
        } => format!("{} can't play lands this turn", player(who, t)),
        Effect::Draw { who, amount } if equal_qty(amount).is_some() => {
            let s = player(who, t);
            format!("{s} {} cards equal to {}", verb(&s, "draw"), equal_qty(amount).unwrap_or_default())
        }
        Effect::Draw { who, amount } => {
            let s = player(who, t);
            format!(
                "{s} {} {} {}",
                verb(&s, "draw"),
                qty(amount),
                plural_word("card", amount)
            )
        }
        Effect::GainLife { who, amount } => {
            let s = player(who, t);
            match amount {
                q if equal_qty(q).is_some() => format!(
                    "{s} {} life equal to {}",
                    verb(&s, "gain"),
                    equal_qty(q).unwrap_or_default()
                ),
                Quantity::Expr(QuantityExpr::PowerOf(_)) => {
                    format!("{s} {} life equal to its power", verb(&s, "gain"))
                }
                _ => format!("{s} {} {} life", verb(&s, "gain"), qty(amount)),
            }
        }
        // "you lose half your life, rounded up" (Infernal Contract).
        Effect::LoseLife {
            who,
            amount: Quantity::Expr(QuantityExpr::HalfRoundedUp(inner)),
        } if **inner == Quantity::Expr(QuantityExpr::LifeOf(who.clone())) => {
            let s = player(who, t);
            let whose = if s == "you" { "your" } else { "their" };
            format!("{s} {} half {whose} life, rounded up", verb(&s, "lose"))
        }
        Effect::LoseLife { who, amount } => {
            let s = player(who, t);
            match equal_qty(amount) {
                Some(q) => format!("{s} {} life equal to {q}", verb(&s, "lose")),
                None => format!("{s} {} {} life", verb(&s, "lose"), qty(amount)),
            }
        }
        Effect::AddMana {
            mana,
            spend_only_on: Some(f),
            for_abilities: false,
            also_abilities,
            ..
        } => {
            let mut g = f.clone();
            let chosen = g.chosen_subtype.take().is_some();
            format!(
                "add {}. spend this mana only to cast {} spells{}{}",
                mana_phrase(mana),
                spell_adjectives(&g),
                if chosen { " of the chosen type" } else { "" },
                if *also_abilities {
                    format!(" or activate abilities of {}", filter_phrase(&g, true))
                } else {
                    String::new()
                }
            )
        }
        Effect::AddMana {
            mana,
            spend_only_on: None,
            to: Some(PlayerRef::Triggering),
            ..
        } => format!("that player adds {}", mana_phrase(mana)),
        Effect::AddMana {
            mana: ManaSpec::DevotionOfChosen,
            ..
        } => "choose a color. add an amount of mana of that color equal to your devotion to that color"
            .into(),
        Effect::AddMana {
            mana: ManaSpec::PerRevealed { mana, filter },
            ..
        } => format!(
            "reveal any number of {} in your hand. add {} for each card revealed this way",
            card_phrase_n(filter, true),
            mana.to_lowercase()
        ),
        Effect::AddMana { mana, .. } => format!("add {}", mana_phrase(mana)),
        Effect::Scry {
            who: who @ (PlayerRef::Target(_) | PlayerRef::ControllerOf(_)),
            amount,
        } => format!("{} scries {}", player(who, t), qty(amount)),
        Effect::Scry { amount, .. } => format!("scry {}", qty(amount)),
        Effect::Surveil {
            who: PlayerRef::You,
            amount,
        } => format!("surveil {}", qty(amount)),
        Effect::Regenerate(o) => format!("regenerate {}", objects(o, t)),
        Effect::FlipCoin { won, lost }
            if matches!((&**won, &**lost), (Effect::Seq(a), Effect::Seq(b)) if a.is_empty() && b.is_empty()) =>
        {
            "flip a coin".into()
        }
        Effect::Proliferate => "proliferate".into(),
        Effect::Learn => "learn".into(),
        Effect::WinGame(PlayerRef::You) => "you win the game".into(),
        Effect::LoseGame(PlayerRef::You) => "you lose the game".into(),
        Effect::Adapt(n) => format!("adapt {n}"),
        Effect::Amass { subtype, amount } => format!(
            "amass {} {}",
            crate::parse::creature_type_plural(subtype),
            qty(amount)
        ),
        Effect::GetPoison { who, count } => format!(
            "{} {} {} poison {}",
            player(who, t),
            verb(&player(who, t), "get"),
            qty(count),
            plural_word("counter", count)
        ),
        Effect::Mill {
            who: PlayerRef::You,
            count,
            remember: None,
        } => format!("mill {} {}", qty(count), plural_word("card", count)),
        Effect::Mill {
            who,
            count: Quantity::Expr(QuantityExpr::HalfRoundedDown(q)),
            remember: None,
        } if **q == Quantity::Expr(QuantityExpr::CardsInLibrary(who.clone())) => {
            format!("{} mills half their library, rounded down", player(who, t))
        }
        Effect::Mill {
            who,
            count: Quantity::Expr(QuantityExpr::TriggeringAmount),
            remember: None,
        } => format!(
            "{} {} that many cards",
            player(who, t),
            verb(&player(who, t), "mill")
        ),
        Effect::Mill {
            who,
            count,
            remember: None,
        } if equal_qty(count).is_some() => format!(
            "{} {} cards equal to {}",
            player(who, t),
            verb(&player(who, t), "mill"),
            equal_qty(count).unwrap_or_default()
        ),
        Effect::Mill {
            who,
            count,
            remember: None,
        } => format!(
            "{} mills {} {}",
            player(who, t),
            qty(count),
            plural_word("card", count)
        ),
        Effect::LookAtRandomCard(PlayerRef::Target(i)) => {
            format!("look at a card at random in {}'s hand", target_phrase(t, *i))
        }
        Effect::SwitchPt(what) => format!(
            "switch {}'s power and toughness until end of turn",
            objects(what, t)
        ),
        Effect::DoesntUntapNext(ObjectSet::One(ObjectRef::This)) => {
            "~ doesn't untap during your next untap step".into()
        }
        Effect::DoesntUntapNext(_) => {
            "it doesn't untap during its controller's next untap step".into()
        }
        Effect::ProtectionFromChosenColor { what, .. } => {
            format!("{} gains protection from the chosen color", objects(what, t))
        }
        Effect::Discard {
            who: PlayerRef::Target(i),
            what: crate::ir::DiscardSpec::YouChoose { filter },
        } => {
            let mut g = filter.clone();
            let mv = g.max_mana_value.take();
            format!(
                "{} reveals their hand. you choose a {} from it{}. that player discards that card",
                target_phrase(t, *i),
                card_phrase(&g),
                mv.map(|n| format!(" with mana value {n} or less")).unwrap_or_default()
            )
        }
        Effect::SuspendThis(n) => format!("<suspend {n}>"),
        Effect::CastForMadness => "<cast for madness>".into(),
        Effect::ForetellThis => "<foretell>".into(),
        Effect::PlotThis => "<plot>".into(),
        Effect::ExilePlotted(what) => format!("exile {}. it becomes plotted", objects(what, t)),
        Effect::Ninjutsu => "<ninjutsu>".into(),
        Effect::PreventAllCombatDamage => {
            "prevent all combat damage that would be dealt this turn".into()
        }
        Effect::PreventAllCombatDamageToPlayers => {
            "prevent all combat damage that would be dealt to players this turn".into()
        }
        Effect::PreventDamage { target, amount } => {
            let who = target_phrase(t, *target);
            match amount {
                Some(n) => format!(
                    "prevent the next {} damage that would be dealt to {who} this turn",
                    qty(n)
                ),
                None => format!("prevent all damage that would be dealt to {who} this turn"),
            }
        }
        // "~ deals 8 damage divided as you choose among any number of target
        // creatures and/or planeswalkers" (CR 601.2d).
        Effect::DealDividedDamage {
            slot,
            amount: Quantity::Fixed(n),
            most: Some(most @ (2 | 3)),
        } if let Some(spec) = t.get(usize::from(*slot))
            && spec.at_least == Some(1)
            && spec.up_to == Some((*most).min(u32::try_from(*n).unwrap_or(0)))
            && spec.what == TargetKind::Any =>
        {
            format!(
                "~ deals {n} damage divided as you choose among {} targets",
                if *most == 2 { "one or two" } else { "one, two, or three" }
            )
        }
        Effect::DealDividedDamage {
            slot,
            amount: Quantity::Fixed(n),
            most: None,
        } if let Some(spec) = t.get(usize::from(*slot))
            && spec.at_least == Some(1)
            && spec.up_to == u32::try_from(*n).ok() =>
        {
            let among = match &spec.what {
                TargetKind::Any => "targets".to_owned(),
                TargetKind::Object(f)
                    if *f
                        == ObjectFilter {
                            types: f.types.clone(),
                            ..ObjectFilter::default()
                        } =>
                {
                    match f.types.as_slice() {
                        [a] if a == "creature" => "target creatures".to_owned(),
                        [a, b] if a == "creature" && b == "planeswalker" => {
                            "target creatures and/or planeswalkers".to_owned()
                        }
                        _ => return format!("<{e:?}>"),
                    }
                }
                _ => return format!("<{e:?}>"),
            };
            format!("~ deals {n} damage divided as you choose among any number of {among}")
        }
        Effect::DealDividedDamage { slot, amount, .. } => format!(
            "~ deals {} damage divided as you choose among {}",
            qty(amount),
            target_phrase(t, *slot)
        ),
        Effect::DealDamageFrom {
            from: ObjectRef::Target(a),
            to: Recipient::Target(b),
            amount: Quantity::Expr(QuantityExpr::PowerOf(ObjectRef::Target(c))),
        } if a == c && a == b => format!(
            "{} deals damage to itself equal to its power",
            target_phrase(t, *a)
        ),
        Effect::DealDamageFrom {
            from: ObjectRef::Target(a),
            to: Recipient::Target(b),
            amount: Quantity::Expr(QuantityExpr::PowerOf(ObjectRef::Target(c))),
        } if a == c => format!(
            "{} deals damage equal to its power to {}",
            target_phrase(t, *a),
            target_phrase(t, *b)
        ),
        Effect::Transform(ObjectSet::One(ObjectRef::This)) => "transform ~".into(),
        Effect::Convert(ObjectSet::One(ObjectRef::This)) => "convert ~".into(),
        Effect::CantBeSacrificedThisTurn(what) => {
            format!("{} can't be sacrificed this turn", objects(what, t))
        }
        Effect::Monstrosity(n) => format!("monstrosity {}", qty(n)),
        Effect::ExileIfDiesThisTurn(ObjectSet::One(ObjectRef::Remembered(n))) if n == "damaged" => {
            "if a creature dealt damage this way would die this turn, exile it instead".into()
        }
        Effect::ExileIfDiesThisTurn(_) => {
            "if that creature would die this turn, exile it instead".into()
        }
        Effect::Explore(what) => {
            let s = objects(what, t);
            format!("{s} explores")
        }
        Effect::Fight { a, b } => {
            format!("{} fights {}", objects(a, t), objects(b, t))
        }
        Effect::FlickerTapped(what) => format!(
            "exile {}, then return it to the battlefield tapped under its owner's control",
            objects(what, t)
        ),
        // "exile up to two target creatures you control, then return those
        // cards …" (Displace).
        Effect::Flicker(what @ ObjectSet::One(ObjectRef::Target(i)))
            if t.get(usize::from(*i)).is_some_and(|s| s.up_to.is_some_and(|n| n > 1)) =>
        {
            format!(
                "exile {}, then return those cards to the battlefield under their owners' control",
                objects(what, t)
            )
        }
        Effect::Flicker(what @ ObjectSet::One(_)) => format!(
            "exile {}, then return it to the battlefield under its owner's control",
            objects(what, t)
        ),
        Effect::Flicker(what) => format!(
            "exile {}, then return those cards to the battlefield under their owners' control",
            objects(what, t)
        ),
        Effect::FlickerYours(what @ ObjectSet::One(ObjectRef::Target(i)))
            if t.get(usize::from(*i)).is_some_and(|s| s.up_to.is_some_and(|n| n > 1)) =>
        {
            format!(
                "exile {}, then return those cards to the battlefield under your control",
                objects(what, t)
            )
        }
        Effect::FlickerYours(what @ ObjectSet::One(_)) => format!(
            "exile {}, then return that card to the battlefield under your control",
            objects(what, t)
        ),
        Effect::FlickerYours(what) => format!(
            "exile {}, then return those cards to the battlefield under your control",
            objects(what, t)
        ),
        Effect::Unearthed => "<unearthed>".into(),
        Effect::CopySpell {
            what,
            new_targets: true,
            count: None,
            controller: None,
        } => format!("copy {}. you may choose new targets for the copy", objects(what, t)),
        Effect::CopySpell {
            what: ObjectSet::One(ObjectRef::Triggering),
            new_targets: true,
            count: None,
            controller: Some(PlayerRef::Triggering),
        } => "that player copies it and may choose new targets for the copy".into(),
        Effect::Delayed {
            at: Trigger::ThisTurn(at),
            effect: inner,
            about: None,
        } => format!("until end of turn, {}, {}", trigger(at), effect(inner, t)),
        Effect::Delayed {
            at: Trigger::NextThisTurn(at),
            effect: inner,
            about: None,
        } => {
            let tr = trigger(at);
            let what = tr.strip_prefix("whenever you cast ").unwrap_or(&tr);
            format!("when you next cast {what} this turn, {}", effect(inner, t))
        }
        Effect::CopyTarget {
            what,
            new_targets: true,
        } => format!(
            "copy {}. you may choose new targets for the copy",
            objects(&ObjectSet::One(what.clone()), t)
        ),
        Effect::ChangeTarget(r) => format!(
            "change the target of {}",
            objects(&ObjectSet::One(r.clone()), t)
        ),
        Effect::GainControl {
            what,
            until_end_of_turn,
            to: None,
        } => format!(
            "gain control of {}{}",
            objects(what, t),
            if *until_end_of_turn { " until end of turn" } else { "" }
        ),
        Effect::Become {
            what,
            base_pt: None,
            add_subtypes,
            add_types,
            remove_types,
            permanent: false,
            colors: None,
            x_pt: false,
            all_creature_types: false,
        } if add_subtypes.is_empty() && remove_types.is_empty() && add_types.len() == 1 && !matches!(what, ObjectSet::One(ObjectRef::This)) => {
            let ty = &add_types[0];
            let article = if ty.starts_with(['a', 'e', 'i', 'o', 'u']) { "an" } else { "a" };
            format!(
                "{} becomes {article} {ty} in addition to its other types until end of turn",
                objects(what, t)
            )
        }
        Effect::Become {
            what,
            base_pt: None,
            add_subtypes,
            add_types,
            remove_types,
            permanent: true,
            colors: Some(cs),
            x_pt: false,
            all_creature_types: false,
        } if add_types.is_empty() && remove_types.is_empty() && add_subtypes.len() == 1 && cs.to_string().len() == 1 => {
            let sub = add_subtypes[0].to_lowercase();
            let article = if sub.starts_with(['a', 'e', 'i', 'o', 'u']) { "an" } else { "a" };
            format!(
                "{} is {} and is {article} {sub} in addition to its other creature types",
                objects(what, t),
                color_word(&cs.to_string())
            )
        }
        Effect::Become {
            what,
            base_pt: None,
            add_subtypes,
            add_types,
            remove_types,
            permanent: false,
            colors: Some(cs),
            x_pt: false,
            all_creature_types: false,
        } if add_subtypes.is_empty() && add_types.is_empty() && remove_types.is_empty() && *cs == kiln_types::Colors::COLORLESS => {
            format!("{} becomes colorless until end of turn", objects(what, t))
        }
        // "it's a Phyrexian in addition to its other types" (Portal to Phyrexia).
        Effect::Become {
            what: ObjectSet::One(ObjectRef::Target(_)),
            base_pt: None,
            add_subtypes,
            add_types,
            remove_types,
            permanent: true,
            colors: None,
            x_pt: false,
            all_creature_types: false,
        } if add_subtypes.len() == 1 && add_types.is_empty() && remove_types.is_empty() => {
            let sub = add_subtypes[0].to_lowercase();
            let article = if sub.starts_with(['a', 'e', 'i', 'o', 'u']) { "an" } else { "a" };
            format!("it's {article} {sub} in addition to its other types")
        }
        // "target creature has base power and toughness 4/4 until end of
        // turn" (Square Up).
        Effect::Become {
            what,
            base_pt: Some([p, tough]),
            add_subtypes,
            add_types,
            remove_types,
            permanent: false,
            colors: None,
            x_pt: false,
            all_creature_types: false,
        } if add_subtypes.is_empty() && add_types.is_empty() && remove_types.is_empty() => format!(
            "{} {} base power and toughness {p}/{tough} until end of turn",
            objects(what, t),
            if matches!(what, ObjectSet::All(_)) { "have" } else { "has" }
        ),
        // Tezzeret the Seeker's −5.
        Effect::Become {
            what: what @ ObjectSet::All(_),
            base_pt: Some([p, tough]),
            add_subtypes,
            add_types,
            remove_types,
            permanent: false,
            colors: None,
            x_pt: false,
            all_creature_types: false,
        } if add_subtypes.is_empty() && remove_types.is_empty() && add_types == &["artifact", "creature"] => format!(
            "{} become artifact creatures with base power and toughness {p}/{tough} until end of turn",
            objects(what, t)
        ),
        Effect::Become {
            what,
            base_pt: Some([p, tough]),
            add_subtypes,
            add_types,
            remove_types,
            permanent: false,
            colors,
            x_pt,
            all_creature_types,
        } if remove_types.is_empty() => {
            let pt = if *x_pt { "x/x".to_owned() } else { format!("{p}/{tough}") };
            let s = becomes_creature_text(what, &pt, *colors, add_subtypes, add_types, t);
            // "a 2/2 creature with all creature types" (Mutavault).
            if *all_creature_types {
                s.replacen(
                    " creature until end of turn",
                    " creature with all creature types until end of turn",
                    1,
                )
            } else {
                s
            }
        }
        Effect::Move {
            what,
            to: Destination::TopOfLibrary,
            under_owners: false,
        } => {
            // A card from your graveyard goes on top of your library.
            let yours = matches!(what, ObjectSet::One(ObjectRef::Target(i))
                if matches!(t.get(usize::from(*i)).map(|s| &s.what),
                    Some(crate::ir::TargetKind::Object(f)) if f.owner == PlayerRel::You));
            format!(
                "put {} on top of {} library",
                objects(what, t),
                if yours { "your" } else { "its owner's" }
            )
        }
        Effect::Move {
            what,
            to: Destination::SecondFromTop,
            under_owners: false,
        } => format!(
            "put {} into its owner's library second from the top",
            objects(what, t)
        ),
        Effect::Move {
            what,
            to: Destination::BottomOfLibrary,
            under_owners: false,
        } => {
            // "When ~ dies, put it on the bottom of its owner's library"
            // (Murderous Rider; CR 400.3).
            if matches!(what, ObjectSet::One(ObjectRef::This | ObjectRef::Triggering))
                || matches!(what, ObjectSet::One(ObjectRef::Remembered(n)) if n == "became")
            {
                return "put it on the bottom of its owner's library".into();
            }
            // A target that may be anyone's goes to its owner's library.
            let theirs = matches!(what, ObjectSet::One(ObjectRef::Target(i))
                if matches!(t.get(usize::from(*i)).map(|s| &s.what),
                    Some(crate::ir::TargetKind::Object(f)) if f.owner != PlayerRel::You));
            format!(
                "put {} on the bottom of {} library",
                objects(what, t),
                if theirs { "its owner's" } else { "your" }
            )
        }
        Effect::Move {
            what: what @ ObjectSet::One(ObjectRef::Target(i)),
            to: Destination::Battlefield,
            under_owners: false,
        } if t.get(usize::from(*i)).is_some_and(|s| {
            matches!(&s.what, TargetKind::Object(f) if f.zone == Some(ZoneName::Graveyard) && f.owner == PlayerRel::Any)
        }) =>
        {
            format!("put {} onto the battlefield under your control", objects(what, t))
        }
        Effect::BecomeMonarch(PlayerRef::You) => "you become the monarch".into(),
        Effect::Goad(what) => format!("goad {}", objects(what, t)),
        Effect::RingTemptsYou => "the ring tempts you".into(),
        Effect::AttackThisCombatIfAble(what) => {
            let who = objects(what, t);
            let plural = who.starts_with("those ") || who.starts_with("they");
            format!(
                "{who} {} this combat if able",
                if plural { "attack" } else { "attacks" }
            )
        }
        Effect::AttackThisTurnIfAble(what) => {
            let who = objects(what, t);
            let plural = matches!(what, ObjectSet::All(_))
                || who.starts_with("those ")
                || who.starts_with("they");
            format!(
                "{who} {} this turn if able",
                if plural { "attack" } else { "attacks" }
            )
        }
        Effect::IncreaseSpeed(p) => {
            let who = player(p, t);
            if who == "you" {
                "your speed increases by 1".into()
            } else {
                format!("{who}'s speed increases by 1")
            }
        }
        Effect::LookAtHand(who) => format!("look at {}'s hand", player(who, t)),
        Effect::DoubleLifeTotal(who) => format!("double {}'s life total", player(who, t)),
        Effect::Choose {
            what: crate::ir::ChoiceSpec::CreatureType,
            ..
        } => "choose a creature type".into(),
        // "create x tokens that are copies of …" (Rionya).
        Effect::CreateTokenCopy {
            of,
            except,
            count: Some(n),
            remember: _,
            controller: None,
        } if *except == crate::ir::CopyExcept::default() => {
            format!("create {} tokens that are copies of {}", qty(n), objects(of, t))
        }
        Effect::CreateTokenCopy { of, except, .. }
            if *except
                == crate::ir::CopyExcept {
                    not_legendary: except.not_legendary,
                    abilities: except.abilities.clone(),
                    ..crate::ir::CopyExcept::default()
                }
                && (except.abilities.is_empty()
                    || (!except.not_legendary
                        && except.abilities == [Ability::Keyword(Keyword::Haste)])) =>
        {
            format!(
                "create a token that's a copy of {}{}",
                objects(of, t),
                if except.not_legendary {
                    ", except it isn't legendary"
                } else if except.abilities.is_empty() {
                    ""
                } else {
                    ", except it has haste"
                }
            )
        }
        // "…, except it has haste and \"[ability]\"" (Electroduplicate).
        Effect::CreateTokenCopy { of, except, .. }
            if *except
                == crate::ir::CopyExcept {
                    abilities: except.abilities.clone(),
                    ..crate::ir::CopyExcept::default()
                }
                && let [Ability::Keyword(Keyword::Haste), quoted] = except.abilities.as_slice() =>
        {
            format!(
                "create a token that's a copy of {}, except it has haste and {}",
                objects(of, t),
                quoted_token_ability(quoted)
            )
        }
        // "…, except it's an artifact in addition to its other types".
        Effect::CreateTokenCopy { of, except, .. }
            if *except
                == crate::ir::CopyExcept {
                    types: except.types.clone(),
                    ..crate::ir::CopyExcept::default()
                }
                && let [ty] = except.types.as_slice() =>
        {
            format!(
                "create a token that's a copy of {}, except it's {} {ty} in addition to its other types",
                objects(of, t),
                article(ty)
            )
        }
        // "…, except it's a 4/4 black zombie" (Lazotep Quarry).
        Effect::CreateTokenCopy { of, except, .. }
            if let (Some([p, q]), Some(letters), [sub]) =
                (except.base_pt, &except.colors, except.subtypes.as_slice())
                && except.set_creature_types
                && *except
                    == (crate::ir::CopyExcept {
                        base_pt: except.base_pt,
                        colors: except.colors.clone(),
                        subtypes: except.subtypes.clone(),
                        set_creature_types: true,
                        ..crate::ir::CopyExcept::default()
                    })
                && let Some(color) = match letters.as_str() {
                    "W" => Some("white"),
                    "U" => Some("blue"),
                    "B" => Some("black"),
                    "R" => Some("red"),
                    "G" => Some("green"),
                    _ => None,
                } =>
        {
            format!(
                "create a token that's a copy of {}, except it's a {p}/{q} {color} {}",
                objects(of, t),
                sub.to_lowercase()
            )
        }
        Effect::AdditionalCombatPhase => {
            "after this phase, there is an additional combat phase".into()
        }
        Effect::AdditionalCombatAndMainAfterMain => "after this main phase, there is an additional combat phase followed by an additional main phase".into(),
        Effect::ExileUntilSourceLeaves(o) => {
            format!("exile {} until ~ leaves the battlefield", objects(o, t))
        }
        Effect::IfDoes {
            who: PlayerRef::You,
            action,
            then,
            otherwise: None,
        } => format!("you may {}. if you do, {}", effect(action, t), effect(then, t)),
        // "you may [a] or [b]. if you do, [then]" (Highway Robbery).
        Effect::IfDoes {
            who: PlayerRef::You,
            action: a,
            then,
            otherwise: Some(other),
        } if matches!(&**other, Effect::IfDoes { who: PlayerRef::You, then: t2, otherwise: None, .. } if t2 == then) =>
        {
            let Effect::IfDoes { action: b, .. } = &**other else {
                unreachable!()
            };
            format!(
                "you may {} or {}. if you do, {}",
                effect(a, t),
                effect(b, t),
                effect(then, t)
            )
        }
        // "it endures 2" (CR 701.63a).
        Effect::IfDoes {
            who: PlayerRef::You,
            action,
            then,
            otherwise: Some(otherwise),
        } if matches!(&**then, Effect::Seq(v) if v.is_empty())
            && matches!(&**action, Effect::PutCounters { amount: Quantity::Fixed(n), .. }
                if *e == crate::parse::endure((**action).clone(), *n as i32))
            && effect(action, t).starts_with("put ") =>
        {
            let Effect::PutCounters {
                amount: Quantity::Fixed(n),
                ..
            } = &**action
            else {
                unreachable!()
            };
            let put = effect(action, t);
            let on = put
                .split_once(" counters on ")
                .map_or("it", |(_, w)| w)
                .to_owned();
            format!("{on} endures {n}")
        }
        // Dwarven Scorcher: "[effect] unless that creature's controller has ~
        // deal N damage to them".
        Effect::IfDoes {
            who: who @ PlayerRef::ControllerOf(ObjectRef::Target(_)),
            action,
            then,
            otherwise: Some(otherwise),
        } if matches!(&**then, Effect::Seq(v) if v.is_empty())
            && matches!(&**action, Effect::DealDamage { to: Recipient::Player(w), amount: Quantity::Fixed(_) } if w == who) =>
        {
            let Effect::DealDamage {
                amount: Quantity::Fixed(n),
                ..
            } = &**action
            else {
                unreachable!()
            };
            format!(
                "{} unless that creature's controller has ~ deal {n} damage to them",
                effect(otherwise, t)
            )
        }
        // Moonsnare Prototype: the owner chooses the top or the bottom.
        Effect::IfDoes {
            who: PlayerRef::OwnerOf(ObjectRef::Target(i)),
            action,
            then,
            otherwise: Some(otherwise),
        } if matches!(&**then, Effect::Seq(v) if v.is_empty())
            && matches!(&**action, Effect::Move { what: ObjectSet::One(ObjectRef::Target(j)), to: Destination::BottomOfLibrary, .. } if j == i)
            && matches!(&**otherwise, Effect::Move { what: ObjectSet::One(ObjectRef::Target(j)), to: Destination::TopOfLibrary, .. } if j == i) =>
        {
            format!(
                "the owner of {} puts it on their choice of the top or bottom of their library",
                objects(&ObjectSet::One(ObjectRef::Target(*i)), t)
            )
        }
        Effect::Pay {
            who: PlayerRef::You,
            cost,
        } if cost.iter().all(|c| matches!(c, CostPart::Mana(_))) => format!("pay {}", costs(cost)),
        // "pay 2 life" (the cost renders its own "pay").
        Effect::Pay {
            who: PlayerRef::You,
            cost,
        } if matches!(cost.as_slice(), [CostPart::PayLife(_)]) => costs(cost),
        // "its controller may search their library for a basic land card, put
        // it onto the battlefield [tapped], then shuffle" (Path to Exile).
        Effect::IfDoes {
            who: who @ PlayerRef::ControllerOf(ObjectRef::Target(_)),
            action,
            then,
            otherwise: None,
        } if matches!(&**then, Effect::Shuffle(w) if w == who)
            && matches!(&**action, Effect::Search { who: w, count: Quantity::Fixed(1), to: Destination::Battlefield | Destination::BattlefieldTapped, reveal: false, .. }
                if w == who) =>
        {
            let Effect::Search { filter, to, .. } = &**action else {
                unreachable!()
            };
            let what = card_phrase(filter);
            let article = if what.starts_with(['a', 'e', 'i', 'o', 'u']) { "an" } else { "a" };
            format!(
                "its controller may search their library for {article} {what}, put it onto the battlefield{}, then shuffle",
                if *to == Destination::BattlefieldTapped { " tapped" } else { "" }
            )
        }
        Effect::ExtraTurn {
            who: PlayerRef::Target(i),
            at_end: None,
            skip_untap: false,
            unpreventable: false,
        } => format!("{} takes an extra turn after this one", target_phrase(t, *i)),
        Effect::ExtraTurn {
            who: PlayerRef::You,
            at_end: None,
            skip_untap: false,
            unpreventable,
        } => format!(
            "take an extra turn after this one{}",
            if *unpreventable { ". during that turn, damage can't be prevented" } else { "" }
        ),
        Effect::ExtraTurn {
            who: PlayerRef::You,
            at_end: None,
            skip_untap: true,
            unpreventable: false,
        } => "take an extra turn after this one. skip the untap step of that turn".into(),
        Effect::ExtraTurn {
            who: PlayerRef::You,
            at_end: Some(e),
            skip_untap: false,
            unpreventable,
        } if **e == Effect::LoseGame(PlayerRef::You) => format!(
            "take an extra turn after this one.{} at the beginning of that turn's end step, you lose the game",
            if *unpreventable { " during that turn, damage can't be prevented." } else { "" }
        ),
        Effect::GainEnergy {
            who: PlayerRef::You,
            amount: Quantity::Fixed(n),
        } => format!("you get {}", "{e}".repeat(usize::try_from(*n).unwrap_or(0))),
        Effect::ExchangeControl {
            a: ObjectRef::Target(i),
            b: ObjectRef::Target(j),
            otherwise: None,
        } if t.get(usize::from(*j)).is_some_and(|s| s.different_from == Some(*i))
            && matches!(t.get(usize::from(*j)).map(|s| &s.what), Some(crate::ir::TargetKind::Object(_))) =>
        {
            let Some(crate::ir::TargetKind::Object(f)) = t.get(usize::from(*j)).map(|s| &s.what) else {
                unreachable!()
            };
            format!("exchange control of two target {}", filter_phrase(f, true))
        }
        Effect::ExchangeControl {
            a,
            b,
            otherwise: None,
        } => format!(
            "exchange control of {} and {}",
            objects(&ObjectSet::One(a.clone()), t),
            objects(&ObjectSet::One(b.clone()), t)
        ),
        Effect::Attach {
            what: None,
            to: ObjectRef::Target(i),
            bound: false,
        } => format!("attach ~ to {}", target_phrase(t, *i)),
        Effect::ChangeATargetTo {
            what: ObjectRef::Target(i),
            to: ObjectRef::This,
        } => format!("change a target of {} to ~", target_phrase(t, *i)),
        Effect::Delayed {
            at:
                Trigger::BeginningOf {
                    step: StepName::Upkeep,
                    whose: PlayerRel::You,
                },
            effect: inner,
            about: None,
        } if matches!(&**inner, Effect::Unless { payer: PlayerRef::You, cost, effect: e }
            if cost.len() == 1 && matches!(&**e, Effect::LoseGame(PlayerRef::You))) =>
        {
            match &**inner {
                Effect::Unless { cost, .. } => format!(
                    "at the beginning of your next upkeep, pay {}. if you don't, you lose the game",
                    costs(cost)
                ),
                _ => String::new(),
            }
        }
        // Several sentences: the delay is written first (Phelia).
        Effect::Delayed {
            at:
                Trigger::BeginningOf {
                    step: StepName::End,
                    whose: PlayerRel::Any,
                },
            effect: inner,
            about: None,
        } if matches!(&**inner, Effect::Seq(v) if matches!(v.as_slice(), [_, Effect::If {
                condition: Condition::TargetMatches { .. },
                otherwise: None,
                ..
            }])) =>
        {
            match &**inner {
                Effect::Seq(v) => match v.as_slice() {
                    [back, Effect::If { then, .. }] => format!(
                        "at the beginning of the next end step, {}. if it entered under your control, {}",
                        effect(back, t),
                        effect(then, t)
                    ),
                    _ => String::new(),
                },
                _ => String::new(),
            }
        }
        Effect::Delayed {
            at:
                Trigger::BeginningOf {
                    step,
                    whose: PlayerRel::Any,
                },
            effect: inner,
            about: None,
        } if matches!(step, StepName::Upkeep | StepName::End) => format!(
            "{} at the beginning of the next {}",
            effect(inner, t),
            if *step == StepName::Upkeep {
                "turn's upkeep"
            } else {
                "end step"
            }
        ),
        Effect::Shuffle(_) => "shuffle".into(),
        Effect::CreateTokenSized {
            token,
            size: Quantity::Expr(QuantityExpr::X),
            controller,
        } => {
            let base = effect(
                &Effect::CreateToken {
                    token: token.clone(),
                    count: Quantity::Fixed(1),
                    controller: PlayerRef::You,
                    attacking: false,
                    tapped: false,
                    remember: None,
                },
                t,
            );
            match (base.strip_prefix("create 1 0/0 ").or_else(|| base.strip_prefix("create a 0/0 ")), controller) {
                (Some(rest), PlayerRef::You) => format!("create an x/x {rest}"),
                (Some(rest), PlayerRef::OwnerOf(ObjectRef::Remembered(k))) if k == "exiled" => {
                    format!("the exiled card's owner creates an x/x {rest}")
                }
                _ => format!("<sized token: {base}>"),
            }
        }
        Effect::RevealUntil {
            who: PlayerRef::You,
            filter,
            found_to: Destination::Hand,
            rest_to: Destination::BottomOfLibrary,
        } => {
            let p = card_phrase(filter);
            format!(
                "reveal cards from the top of your library until you reveal {} {p}. put that card into your hand and the rest on the bottom of your library in a random order",
                article(&p)
            )
        }
        Effect::SacrificeAnyNumber(f) => {
            let f = ObjectFilter { controller: PlayerRel::Any, ..f.clone() };
            format!("sacrifice any number of {}", filter_phrase(&f, true))
        }
        Effect::BecomeCopy {
            what: ObjectSet::One(ObjectRef::This),
            of,
            permanent,
            except,
        } => {
            let mut s = format!("have ~ become a copy of {}", objects(of, t));
            if !*permanent {
                s.push_str(" until end of turn");
            }
            if except.keep_name {
                s.push_str(", except its name is ~");
            }
            if *except != (crate::ir::CopyExcept { keep_name: except.keep_name, ..crate::ir::CopyExcept::default() }) {
                s.push_str(" <except>");
            }
            s
        }
        Effect::Search {
            filter,
            to,
            reveal,
            max_mana_value,
            min_mana_value,
            count,
            up_to,
            different_names,
            rest_to,
            ..
        } => {
            let mut what = match filter.any_of.as_slice() {
                // "a basic plains card or a creature card with mana value 1
                // or less" (Starfield Shepherd).
                // "an artifact card with a mana ability or a basic land
                // card" (Moonsilver Key).
                [a, b]
                    if (b.max_mana_value.is_some() || a.with_mana_ability)
                        && *filter
                            == ObjectFilter {
                                any_of: filter.any_of.clone(),
                                ..ObjectFilter::default()
                            } =>
                {
                    let mut b2 = b.clone();
                    let mv = b2.max_mana_value.take();
                    format!(
                        "{} or a {}{}",
                        card_phrase(a),
                        card_phrase(&b2),
                        mv.map_or(String::new(), |m| format!(" with mana value {m} or less"))
                    )
                }
                _ => card_phrase(filter),
            };
            if let Quantity::Fixed(n) = count
                && *n != 1
            {
                what = format!("{n} {}", card_phrase_n(filter, true));
            }
            if matches!(count, Quantity::Expr(QuantityExpr::NumberRemembered(k)) if k == "sacrificed") {
                what = format!("that many {}", card_phrase_n(filter, true));
            }
            if *up_to {
                what = format!("up to {what}");
            }
            if *different_names {
                what.push_str(" with different names");
            }
            match max_mana_value {
                None => {}
                Some(Quantity::Fixed(n)) => what.push_str(&format!(" with mana value {n} or less")),
                Some(Quantity::Expr(QuantityExpr::X)) => what.push_str(" with mana value x or less"),
                Some(Quantity::Expr(QuantityExpr::Plus(q, -1)))
                    if matches!(**q, Quantity::Expr(QuantityExpr::PowerOf(ObjectRef::This))) =>
                {
                    what.push_str(" with mana value less than ~'s power");
                }
                Some(q) if Some(q) == min_mana_value.as_ref() => {
                    let qs = match q {
                        Quantity::Expr(QuantityExpr::Plus(inner, n)) => {
                            format!("{n} plus {}", equal_phrase(inner))
                        }
                        other => equal_phrase(other),
                    };
                    what.push_str(&format!(" with mana value equal to {qs}"));
                }
                Some(other) => what.push_str(&format!(" <{other:?}>")),
            }
            let dest = match (to, rest_to) {
                // Cultivate (CR 701.23a).
                (Destination::BattlefieldTapped, Some(Destination::Hand)) => {
                    "put one onto the battlefield tapped and the other into your hand"
                }
                (Destination::Battlefield, _) => "put it onto the battlefield",
                (Destination::BattlefieldTapped, _) => "put it onto the battlefield tapped",
                (Destination::ExileFaceDown, _) => "exile it face down",
                (Destination::Exile, _) => "exile it",
                _ => "put it into your hand",
            };
            let many = !matches!(count, Quantity::Fixed(1));
            let article = if many { "" } else { "a " };
            let dest = if *to == Destination::Graveyard {
                "put it into your graveyard"
            } else {
                dest
            };
            let dest = if many {
                dest.replace(" it ", " them ")
            } else {
                dest.to_owned()
            };
            let reveal = match (*reveal, many) {
                (false, _) => "",
                (true, false) => ", reveal it",
                (true, true) => ", reveal them",
            };
            if *to == Destination::TopOfLibrary && !many {
                return format!(
                    "search your library for {article}{what}{reveal}, then shuffle and put that card on top"
                );
            }
            format!("search your library for {article}{what}{reveal}, {dest}")
        }
        // Hoarding Broodlord: the card a search exiled.
        Effect::MayPlay {
            what: ObjectSet::One(ObjectRef::Remembered(name)),
            lands: true,
            while_exiled: true,
            any_mana: false,
            until_next_turn: false,
            until_end_step: false,
            free: false,
            only: None,
            owner_draws: false,
            until_another_exiled: false,
            if_control: None,
        } if name == "searched" => {
            "for as long as that card remains exiled, you may play it".into()
        }
        Effect::CreateToken {
            token:
                TokenSpec::Creature {
                    power,
                    toughness,
                    colors,
                    subtypes,
                    keywords,
                    name,
                    types,
                    abilities,
                },
            count,
            controller: PlayerRef::You,
            attacking,
            tapped,
            ..
        } if *tapped || !*attacking => {
            // "… for each +1/+1 counter on ~", "… for each creature you control".
            let (count, for_each) = match count {
                Quantity::Expr(QuantityExpr::CountersOn {
                    what: ObjectRef::This,
                    counter: crate::ir::CounterKind::PlusOne,
                }) => (&Quantity::Fixed(1), " for each +1/+1 counter on ~".to_owned()),
                Quantity::Expr(QuantityExpr::Count(f)) => {
                    (&Quantity::Fixed(1), format!(" for {}", each_phrase(f)))
                }
                // "create a number of 1/1 red Goblin creature tokens equal
                // to ~'s power" (Krenko, Tin Street Kingpin).
                other @ Quantity::Expr(e)
                    if !matches!(e, QuantityExpr::X) && equal_qty(other).is_some() =>
                {
                    (
                        &Quantity::Fixed(2),
                        format!(" equal to {}", equal_qty(other).unwrap_or_default()),
                    )
                }
                other => (other, String::new()),
            };
            let number_of = for_each.starts_with(" equal to ");
            let color = if colors.is_empty() {
                "colorless".to_owned()
            } else {
                colors
                    .chars()
                    .map(|c| color_word(&c.to_string()))
                    .collect::<Vec<_>>()
                    .join(" and ")
            };
            let mut words = vec![
                format!(
                    "create {}{}",
                    if number_of { "a number of".to_owned() } else { qty(count) },
                    if *tapped && !*attacking { " tapped" } else { "" }
                ),
                format!("{power}/{toughness}"),
                color,
                subtypes
                    .iter()
                    .map(|s| s.to_lowercase())
                    .collect::<Vec<_>>()
                    .join(" "),
            ];
            words.extend(types.iter().cloned());
            words.push(format!("creature {}", plural_word("token", count)));
            if let Some(n) = name {
                words.push(format!("named {}", n.to_lowercase()));
            }
            // "with toxic 1 and \"this token can't block.\"" (Mirrex).
            if !keywords.is_empty() {
                words.push(format!(
                    "with {}",
                    keywords.iter().map(keyword).collect::<Vec<_>>().join(" and ")
                ));
            }
            if !abilities.is_empty() {
                words.push(format!(
                    "{} \"{}.\"",
                    if keywords.is_empty() { "with" } else { "and" },
                    crate::render::render_line(&crate::parse::LineIr::Abilities(abilities.clone()))
                ));
            }
            let attacking = if !*attacking {
                ""
            } else if matches!(count, Quantity::Fixed(1)) {
                " that's tapped and attacking"
            } else {
                " that are tapped and attacking"
            };
            words.join(" ") + &for_each + attacking
        }
        Effect::CreateToken {
            token: TokenSpec::Predefined(name),
            count: Quantity::Expr(QuantityExpr::Count(f)),
            attacking: false,
            tapped: false,
            ..
        } => format!("create a {} token {}", name.to_lowercase(), for_phrase(f)),
        Effect::CreateToken {
            token: TokenSpec::Predefined(name),
            count: count @ Quantity::Expr(e),
            ..
        } if !matches!(e, QuantityExpr::X) && equal_qty(count).is_some() => format!(
            "create a number of {} tokens equal to {}",
            name.to_lowercase(),
            equal_qty(count).unwrap_or_default()
        ),
        Effect::CreateToken {
            token: TokenSpec::Predefined(name),
            count,
            tapped,
            ..
        } => {
            format!(
                "create {} {}{} {}",
                qty(count),
                if *tapped { "tapped " } else { "" },
                name.to_lowercase(),
                plural_word("token", count)
            )
        }
        Effect::Pump {
            what,
            power,
            toughness,
        } => match (power, toughness) {
            (Quantity::Fixed(p), Quantity::Fixed(tough)) => {
                format!("{} get {p:+}/{tough:+} until end of turn", subject(what, t))
            }
            // "+x/+0" (Blazing Shoal).
            (Quantity::Expr(QuantityExpr::X), Quantity::Fixed(0)) => {
                format!("{} get +x/+0 until end of turn", subject(what, t))
            }
            (Quantity::Expr(QuantityExpr::X), Quantity::Expr(QuantityExpr::X)) => {
                format!("{} get +x/+x until end of turn", subject(what, t))
            }
            // "+2/+2 until end of turn for each creature blocking it".
            (p, tough) if pump_per(p, tough).is_some() => {
                let (p, tough, each) = pump_per(p, tough).unwrap_or_default();
                format!(
                    "{} get {p:+}/{tough:+} until end of turn for each {each}",
                    subject(what, t)
                )
            }
            (p, tough) if pt_text(p, tough).is_some() => format!(
                "{} get {} until end of turn",
                subject(what, t),
                pt_text(p, tough).unwrap_or_default()
            ),
            _ => format!("<{e:?}>"),
        },
        other => format!("<{other:?}>"),
    }
}

/// The target slots an effect refers to.
pub(crate) fn target_refs(e: &Effect) -> Vec<u8> {
    let json = serde_json::to_string(e).unwrap_or_default();
    let mut out = Vec::new();
    let mut rest = json.as_str();
    while let Some(pos) = rest.find("\"target\":") {
        rest = &rest[pos + 9..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if let Ok(n) = rest[..digits].parse::<u8>()
            && !out.contains(&n)
        {
            out.push(n);
        }
    }
    out
}

/// Replaces whole-phrase occurrences of `p`: not inside a longer phrase
/// ("another target creature", "target creature card", "target creature you
/// control").
fn replace_phrase(s: &str, p: &str, with: &str) -> String {
    const LONGER: [&str; 7] = ["card", "cards", "spell", "you", "an", "your", "from"];
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find(p) {
        let before = &rest[..pos];
        let after = &rest[pos + p.len()..];
        let prev_word = before.split_whitespace().next_back().unwrap_or("");
        let next_word = after.split_whitespace().next().unwrap_or("");
        let whole = before.chars().next_back().is_none_or(|c| c == ' ')
            && !matches!(prev_word, "another" | "one" | "other")
            && after
                .chars()
                .next()
                .is_none_or(|c| c == ' ' || c == '.' || c == ',')
            && !LONGER.contains(&next_word);
        out.push_str(before);
        out.push_str(if whole { with } else { p });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The subject of "gets"/"gains": every object of a set is named without "all".
fn subject(o: &ObjectSet, targets: &[TargetSpec]) -> String {
    match o {
        ObjectSet::All(f) => filter_phrase(f, true),
        // "creatures target player controls get -2/-2" (Arms of Hadar).
        ObjectSet::ControlledBy { who, filter } => format!(
            "{} {} controls",
            filter_phrase(filter, true),
            player(who, targets)
        ),
        other => objects(other, targets),
    }
}

fn mana_phrase(m: &ManaSpec) -> String {
    match m {
        ManaSpec::ColorOf(ObjectRef::Remembered(n)) if n == "exiled" => {
            "one mana of any of the exiled cards' colors".into()
        }
        ManaSpec::TypeProducedByTrigger => "one mana of any type that land produced".into(),
        ManaSpec::ChosenColor(_) => "one mana of the chosen color".into(),
        ManaSpec::FixedOrChosenColor { fixed, .. } => {
            format!("{} or one mana of the chosen color", fixed.to_lowercase())
        }
        ManaSpec::NotedType(_) => "one mana of ~'s last noted type".into(),
        ManaSpec::DevotionOfChosen => {
            "an amount of mana of the chosen color equal to your devotion to it".into()
        }
        ManaSpec::PerRevealed { mana, filter } => format!(
            "{} for each {} revealed",
            mana.to_lowercase(),
            card_phrase(filter)
        ),
        ManaSpec::SameOfTimes {
            options,
            times: Quantity::Expr(QuantityExpr::X),
        } => options
            .iter()
            .map(|o| format!("x {}", o.to_lowercase()))
            .collect::<Vec<_>>()
            .join(" or "),
        ManaSpec::Times {
            mana,
            times: Quantity::Expr(QuantityExpr::X),
        } => format!("x {}", mana.to_lowercase()),
        ManaSpec::OneOfTimes {
            options,
            times: Quantity::Expr(QuantityExpr::X),
        } if options.len() == 2 => format!(
            "x mana in any combination of {} and/or {}",
            options[0].to_lowercase(),
            options[1].to_lowercase()
        ),
        ManaSpec::OneOfTimes {
            options,
            times: Quantity::Fixed(n),
        } if options.len() >= 2 => {
            let all: Vec<String> = options.iter().map(|o| o.to_lowercase()).collect();
            let (last, rest) = all.split_last().unwrap_or((&all[0], &[]));
            format!(
                "{n} mana in any combination of {} and/or {last}",
                rest.join(", ")
            )
        }
        ManaSpec::Times {
            mana,
            times: Quantity::Expr(e),
        } if for_each_text(e).is_some() => format!(
            "{} for each {}",
            mana.to_lowercase(),
            for_each_text(e).unwrap_or_default()
        ),
        ManaSpec::Times {
            mana,
            times: Quantity::Fixed(n),
        } if *n >= 2 => format!(
            "{} {}",
            number_word(u32::try_from(*n).unwrap_or(0)),
            mana.to_lowercase()
        ),
        ManaSpec::Fixed(s) => s.to_lowercase(),
        ManaSpec::OneOf(v) if v.len() == 2 => {
            format!("{} or {}", v[0].to_lowercase(), v[1].to_lowercase())
        }
        ManaSpec::OneOf(v) => {
            let (last, rest) = v.split_last().unwrap_or((&v[0], &[]));
            format!(
                "{}, or {}",
                rest.iter()
                    .map(|s| s.to_lowercase())
                    .collect::<Vec<_>>()
                    .join(", "),
                last.to_lowercase()
            )
        }
        ManaSpec::AnyColor(Quantity::Fixed(1)) => "one mana of any color".into(),
        ManaSpec::ColorsAmong(f) => {
            format!("one mana of any color among {}", filter_phrase(f, true))
        }
        ManaSpec::AnyColor(q) => format!("{} mana in any combination of colors", qty(q)),
        ManaSpec::AnyOneColor(q @ Quantity::Expr(e)) if !matches!(e, QuantityExpr::X) => format!(
            "x mana of any one color, where x is {}",
            equal_qty(q).unwrap_or_default()
        ),
        ManaSpec::AnyOneColor(q) => format!("{} mana of any one color", qty(q)),
        ManaSpec::Times { mana, times }
            if equal_qty(times).is_some() && for_each_text_q(times).is_none() =>
        {
            format!(
                "an amount of {} equal to {}",
                mana.to_lowercase(),
                equal_qty(times).unwrap_or_default()
            )
        }
        ManaSpec::CommanderIdentity => {
            "one mana of any color in your commander's color identity".into()
        }
        ManaSpec::OpponentLandColors => {
            "one mana of any color that a land an opponent controls could produce".into()
        }
        ManaSpec::YourLandTypes => {
            "one mana of any type that a land you control could produce".into()
        }
        other => format!("<{other:?}>"),
    }
}

fn rel_subject(r: PlayerRel) -> &'static str {
    match r {
        PlayerRel::You => "you",
        PlayerRel::Opponent => "an opponent",
        PlayerRel::Any => "a player",
    }
}

/// A trigger condition's text. "whenever equipped creature attacks": an
/// attached object takes no article.
/// A triggered ability's trigger, with "one or more [cards] are put into your
/// graveyard" plural where the ability triggers once per event.
fn trigger_of(t: &crate::ir::TriggeredAbility) -> String {
    if t.one_or_more
        && let Trigger::PutIntoGraveyardFromAnywhere(f) = &t.trigger
        && f.owner == PlayerRel::You
    {
        let mut g = f.clone();
        g.owner = PlayerRel::Any;
        g.token = None;
        return format!(
            "whenever one or more {} are put into your graveyard from anywhere",
            card_phrase_n(&g, true)
        );
    }
    trigger(&t.trigger)
}

fn trigger(tr: &Trigger) -> String {
    let t = trigger_raw(tr);
    if t.contains("whenever a enchanted ") {
        t.replace("whenever a enchanted ", "whenever enchanted ")
    } else {
        t
    }
}

fn trigger_raw(tr: &Trigger) -> String {
    match tr {
        Trigger::State(c) => format!("when {}", activation_phrase(c)),
        Trigger::Enters(f) if f.this && f.tapped == Some(false) => "when ~ enters untapped".into(),
        Trigger::Enters(f) if f.this => "when ~ enters".into(),
        Trigger::AttacksWithOthers(n) => format!(
            "whenever ~ and at least {} other creatures attack",
            number_word(*n)
        ),
        Trigger::PlayerAttacksWith { by, with, at_least } => {
            let s = rel_subject(*by);
            let n = if *at_least == 1 {
                "one".to_owned()
            } else {
                at_least.to_string()
            };
            format!(
                "whenever {s} {} with {n} or more {}",
                if s == "you" { "attack" } else { "attacks" },
                filter_phrase(with, true)
            )
        }
        Trigger::AttacksAPlayer(by) => {
            let s = rel_subject(*by);
            format!(
                "whenever {s} {} a player",
                if s == "you" { "attack" } else { "attacks" }
            )
        }
        Trigger::TapsForMana {
            by: PlayerRel::Any,
            what,
        } if *what
            == (ObjectFilter {
                attached: true,
                ..ObjectFilter::default()
            }) =>
        {
            "whenever enchanted land is tapped for mana".into()
        }
        Trigger::TapsForMana { by, what } if !what.this && !what.attached => {
            let s = rel_subject(*by);
            format!(
                "whenever {s} {} a {} for mana",
                if s == "you" { "tap" } else { "taps" },
                filter_phrase(what, false)
            )
        }
        Trigger::Activates { by, loyalty: true } => {
            let s = rel_subject(*by);
            format!(
                "whenever {s} {} a loyalty ability",
                if s == "you" { "activate" } else { "activates" }
            )
        }
        Trigger::Plays {
            by,
            lands,
            spells,
            from,
        } => {
            let s = rel_subject(*by);
            let you = s == "you";
            let what = match (lands, spells) {
                (true, true) if *from == crate::ir::PlayedFrom::Exile => {
                    if you {
                        "play a card"
                    } else {
                        "plays a card"
                    }
                }
                (true, true) => {
                    if you {
                        "play a land or cast a spell"
                    } else {
                        "plays a land or casts a spell"
                    }
                }
                (true, false) => {
                    if you {
                        "play a land"
                    } else {
                        "plays a land"
                    }
                }
                _ => {
                    if you {
                        "cast a spell"
                    } else {
                        "casts a spell"
                    }
                }
            };
            let whence = match from {
                crate::ir::PlayedFrom::Exile => "from exile",
                crate::ir::PlayedFrom::NotHand if you => "from anywhere other than your hand",
                crate::ir::PlayedFrom::NotHand => "from anywhere other than their hand",
            };
            format!("whenever {s} {what} {whence}")
        }
        Trigger::PlaysLand { by, other } => {
            let s = rel_subject(*by);
            format!(
                "whenever {s} {} {} land",
                if s == "you" { "play" } else { "plays" },
                if *other { "another" } else { "a" }
            )
        }
        Trigger::PlayerAttacks(by) => {
            let s = rel_subject(*by);
            format!(
                "whenever {s} {}",
                if s == "you" { "attack" } else { "attacks" }
            )
        }
        Trigger::BecomesClassLevel(n) => format!("when ~ becomes level {n}"),
        Trigger::BecomesMonstrous => "when ~ becomes monstrous".into(),
        Trigger::Exploits => "when ~ exploits a creature".into(),
        Trigger::DealsDamage(f) if f.this => "whenever ~ deals damage".into(),
        // Equipment reads "equipped creature"; the same IR (CR 301.5).
        Trigger::DealsDamage(f)
            if f.attached
                && *f
                    == (ObjectFilter {
                        types: vec!["creature".into()],
                        attached: true,
                        ..ObjectFilter::default()
                    }) =>
        {
            "whenever enchanted creature deals damage".into()
        }
        Trigger::AnyOf(v) if matches!(v.as_slice(), [Trigger::Enters(a), Trigger::LeavesBattlefield(b)] if a.this && b.this) => {
            "when ~ enters or leaves the battlefield".into()
        }
        Trigger::Dies(f) if f.this => "when ~ dies".into(),
        Trigger::Dies(f) if f.dealt_damage_by_this => {
            "whenever a creature dealt damage by ~ this turn dies".into()
        }
        Trigger::Attacks(f) if f.this => "whenever ~ attacks".into(),
        Trigger::Attacks(f) if f.attached => {
            format!("whenever {} attacks", filter_phrase(f, false))
        }
        Trigger::Attacks(f) => format!("whenever a {} attacks", filter_phrase(f, false)),
        Trigger::Blocks(f) if f.this => "whenever ~ blocks".into(),
        Trigger::Blocks(f) => format!("whenever a {} blocks", filter_phrase(f, false)),
        Trigger::AnyOf(v) if matches!(v.as_slice(), [Trigger::Enters(a), Trigger::TransformsIntoThis] if a.this) => {
            "whenever ~ enters or transforms into ~".into()
        }
        Trigger::AnyOf(v) if matches!(v.as_slice(), [Trigger::Enters(a), Trigger::Attacks(b)] if a.this && b.this) => {
            "whenever ~ enters or attacks".into()
        }
        Trigger::AnyOf(v) if matches!(v.as_slice(), [Trigger::Enters(a), Trigger::Attacks(b)] if a.commander && a.owner == PlayerRel::You && a == b) => {
            "whenever your commander enters or attacks".into()
        }
        Trigger::AnyOf(v) if matches!(v.as_slice(), [Trigger::Attacks(a), Trigger::Blocks(b)] if a.this && b.this) => {
            "whenever ~ attacks or blocks".into()
        }
        Trigger::AnyOf(v) if matches!(v.as_slice(), [Trigger::Attacks(a), Trigger::Blocks(b)] if a == b) =>
        {
            let [Trigger::Attacks(a), _] = v.as_slice() else {
                unreachable!()
            };
            format!("whenever a {} attacks or blocks", filter_phrase(a, false))
        }
        Trigger::AnyOf(v) if matches!(v.as_slice(), [Trigger::Dies(a), Trigger::Dies(b)] if a.this && b.other) => {
            match v.as_slice() {
                [_, Trigger::Dies(b)] => format!("whenever ~ or {} dies", filter_phrase(b, false)),
                _ => String::new(),
            }
        }
        Trigger::AnyOf(v) if matches!(v.as_slice(), [Trigger::Enters(a), Trigger::Dies(b)] if a.this && b.this) => {
            "when ~ enters or dies".into()
        }
        Trigger::AnyOf(v) if matches!(v.as_slice(), [Trigger::Enters(a), Trigger::Enters(b)] if a.this && b.other) => {
            match v.as_slice() {
                [_, Trigger::Enters(b)] => {
                    format!("whenever ~ or {} enters", filter_phrase(b, false))
                }
                _ => String::new(),
            }
        }
        Trigger::BecomesTarget {
            by: PlayerRel::Any,
            what,
            spell_only,
        } if what.this => format!(
            "whenever ~ becomes the target of a spell{}",
            if *spell_only { "" } else { " or ability" }
        ),
        Trigger::NoncombatDamageToOpponent { by: PlayerRel::You } => {
            "whenever a source you control deals noncombat damage to an opponent".into()
        }
        Trigger::Cycled => "when you cycle ~".into(),
        Trigger::Exerted => "when you exert ~".into(),
        Trigger::Enlisted => "when ~ enlists a creature".into(),
        Trigger::TurnedFaceUp(f) if f.this => "when ~ is turned face up".into(),
        Trigger::TurnedFaceUp(f) => {
            format!("whenever a {} is turned face up", filter_phrase(f, false))
        }
        Trigger::AnyOf(v) if matches!(v.as_slice(), [Trigger::Cycled, Trigger::Dies(b)] if b.this) => {
            "when you cycle ~ and when ~ dies".into()
        }
        Trigger::Explores(f) if !f.this => {
            format!("whenever a {} explores", filter_phrase(f, false))
        }
        Trigger::BecomesTapped(f) if f.this => "whenever ~ becomes tapped".into(),
        Trigger::BecomesTapped(f) if f.attached => {
            format!("whenever {} becomes tapped", filter_phrase(f, false))
        }
        Trigger::BecomesTapped(f) if !f.this => {
            format!("whenever a {} becomes tapped", filter_phrase(f, false))
        }
        Trigger::LeavesBattlefield(f) if !f.this => {
            format!(
                "whenever a {} leaves the battlefield",
                filter_phrase(f, false)
            )
        }
        Trigger::LosesLife {
            by: PlayerRel::Opponent,
            exactly: Some(n),
        } => format!("whenever one or more opponents each lose exactly {n} life"),
        Trigger::LosesLife { by, .. } => {
            let s = rel_subject(*by);
            format!("whenever {s} {} life", verb(s, "lose"))
        }
        Trigger::BecomesBlocked(f) if f.this => "whenever ~ becomes blocked".into(),
        Trigger::AttacksUnblocked(f) if f.this => "whenever ~ attacks and isn't blocked".into(),
        Trigger::BecomesBlockedBy(b) if b.types == ["creature"] && b.zone.is_none() => {
            "whenever ~ becomes blocked by a creature".into()
        }
        Trigger::RingTemptsYou => "whenever the ring tempts you".into(),
        Trigger::AttackerBlockedBy { attacker, blocker } if blocker.this => format!(
            "whenever ~ blocks {} {}",
            article(&filter_phrase(attacker, false)),
            filter_phrase(attacker, false)
        ),
        Trigger::AttackerBlockedBy { attacker, blocker } => format!(
            "whenever {} becomes blocked by {} {}",
            filter_phrase(attacker, false),
            article(&filter_phrase(blocker, false)),
            filter_phrase(blocker, false)
        ),
        Trigger::BecomesBlocked(f) => {
            format!("whenever a {} becomes blocked", filter_phrase(f, false))
        }
        Trigger::AttacksAlone(f) if f.this => "whenever ~ attacks alone".into(),
        Trigger::AttacksAlone(f) => format!("whenever a {} attacks alone", filter_phrase(f, false)),
        Trigger::PutIntoGraveyardFromAnywhere(f) if f.this => {
            "when ~ is put into a graveyard from anywhere".into()
        }
        Trigger::PutIntoGraveyardFromAnywhere(f) => {
            let mut g = f.clone();
            let whose = std::mem::take(&mut g.owner);
            g.token = None;
            format!(
                "whenever a {} is put into {} graveyard from anywhere",
                card_phrase(&g),
                if whose == PlayerRel::Opponent {
                    "an opponent's"
                } else {
                    "your"
                }
            )
        }
        Trigger::AnyOf(v) if matches!(v.as_slice(), [Trigger::Blocks(a), Trigger::BecomesBlockedBy(b)] if a.this && *b == ObjectFilter { types: vec!["creature".into()], ..ObjectFilter::default() }) => {
            "whenever ~ blocks or becomes blocked by a creature".into()
        }
        Trigger::AnyOf(v) if matches!(v.as_slice(), [Trigger::AttackerBlockedBy { attacker, blocker }, Trigger::BecomesBlockedBy(b)] if blocker.this && attacker == b) =>
        {
            let Trigger::BecomesBlockedBy(b) = &v[1] else {
                unreachable!()
            };
            format!(
                "whenever ~ blocks or becomes blocked by a {}",
                filter_phrase(b, false)
            )
        }
        Trigger::AnyOf(v) if matches!(v.as_slice(), [Trigger::Blocks(a), Trigger::BecomesBlocked(b)] if a.this && b.this) => {
            "whenever ~ blocks or becomes blocked".into()
        }
        Trigger::LeavesBattlefield(f) if f.this => "when ~ leaves the battlefield".into(),
        Trigger::Exiled(f) if f.this => "when ~ is put into exile from the battlefield".into(),
        Trigger::DealsCombatDamageToPlayer(f) if f.this => {
            "whenever ~ deals combat damage to a player".into()
        }
        Trigger::DealsCombatDamageToCreature(f) if f.this => {
            "whenever ~ deals combat damage to a creature".into()
        }
        Trigger::DealsCombatDamageToPlayerOrPlaneswalker(f) if f.this => {
            "whenever ~ deals combat damage to a player or planeswalker".into()
        }
        Trigger::DealsCombatDamageToPlayerOrPlaneswalker(f) => format!(
            "whenever a {} deals combat damage to a player or planeswalker",
            filter_phrase(f, false)
        ),
        Trigger::DealsCombatDamageToPlayer(f) if f.attached => {
            "whenever enchanted creature deals combat damage to a player".into()
        }
        Trigger::DealsCombatDamageToPlayer(f) => {
            format!(
                "whenever a {} deals combat damage to a player",
                filter_phrase(f, false)
            )
        }
        Trigger::CombatDamageToPlayer {
            one_or_more: true,
            any_damage: false,
            what,
            to: to @ (PlayerRel::Any | PlayerRel::Opponent),
        } if !what.this && !what.attached => format!(
            "whenever one or more {} {} combat damage to {}",
            filter_phrase(what, true),
            if what.power_above_base {
                "deals"
            } else {
                "deal"
            },
            if *to == PlayerRel::Any {
                "a player"
            } else {
                "an opponent"
            }
        ),
        Trigger::CombatDamageToPlayer {
            one_or_more: false,
            any_damage: true,
            what,
            to,
        } => format!(
            "whenever {} deals damage to {}",
            if what.this {
                "~".to_owned()
            } else if what.attached {
                filter_phrase(what, false)
            } else {
                format!("a {}", filter_phrase(what, false))
            },
            match to {
                PlayerRel::Any => "a player",
                PlayerRel::Opponent => "an opponent",
                PlayerRel::You => "you",
            }
        ),
        Trigger::CombatDamageToPlayer {
            one_or_more: false,
            any_damage: false,
            what,
            to: PlayerRel::Opponent,
        } if !what.this => format!(
            "whenever a {} deals combat damage to an opponent",
            filter_phrase(what, false)
        ),
        Trigger::CombatDamageToPlayer {
            one_or_more: false,
            any_damage: false,
            what,
            to: PlayerRel::Opponent,
        } if *what
            == (ObjectFilter {
                this: true,
                ..ObjectFilter::default()
            }) =>
        {
            "whenever ~ deals combat damage to an opponent".into()
        }
        Trigger::Enters(f) if f.tapped == Some(true) && !f.this => {
            let mut g = f.clone();
            g.tapped = None;
            format!("whenever a {} enters tapped", filter_phrase(&g, false))
        }
        Trigger::Enters(f) if f.other => format!("whenever {} enters", filter_phrase(f, false)),
        Trigger::Enters(f) => format!("whenever a {} enters", filter_phrase(f, false)),
        Trigger::GainsLife { by } => {
            let s = rel_subject(*by);
            format!("whenever {s} {} life", verb(s, "gain"))
        }
        Trigger::CountersPutOnThis(k) => format!(
            "whenever one or more {} counters are put on ~",
            counter_word(k)
        ),
        Trigger::WinsCoinFlip { by } => {
            let s = rel_subject(*by);
            format!("whenever {s} {} a coin flip", verb(s, "win"))
        }
        Trigger::CommitsCrime { by } => {
            let s = rel_subject(*by);
            format!("whenever {s} {} a crime", verb(s, "commit"))
        }
        Trigger::CreatesToken { by } => {
            let s = rel_subject(*by);
            format!("whenever {s} {} a token", verb(s, "create"))
        }
        Trigger::DealtDamage(f)
            if *f
                == ObjectFilter {
                    this: true,
                    ..ObjectFilter::default()
                } =>
        {
            "whenever ~ is dealt damage".into()
        }
        Trigger::DealtDamage(f)
            if *f
                == (ObjectFilter {
                    types: vec!["creature".into()],
                    attached: true,
                    ..ObjectFilter::default()
                }) =>
        {
            "whenever enchanted creature is dealt damage".into()
        }
        Trigger::Dies(f) if f.other => format!("whenever {} dies", filter_phrase(f, false)),
        Trigger::Dies(f) => format!("whenever a {} dies", filter_phrase(f, false)),
        Trigger::Cast {
            by,
            second_each_turn: true,
            first_each_turn: false,
            spell,
            ..
        } if *spell == ObjectFilter::default() => {
            if *by == PlayerRel::You {
                "whenever you cast your second spell each turn".into()
            } else {
                format!(
                    "whenever {} casts their second spell each turn",
                    rel_subject(*by)
                )
            }
        }
        Trigger::Cast {
            by: PlayerRel::You,
            spell,
            ..
        } if spell.this => "when you cast ~".into(),
        Trigger::Cast {
            by, spell, or_copy, ..
        } => {
            // Qualifiers after "spell".
            let mut g = spell.clone();
            let mut after = String::new();
            if g.chosen_subtype.take().is_some() {
                after.push_str(" of the chosen type");
            }
            if std::mem::take(&mut g.targets_this) {
                after.push_str(" that targets ~");
            }
            for (v, what, more) in [
                (g.min_power.take().map(i64::from), "power", true),
                (g.max_power.take().map(i64::from), "power", false),
                (g.min_mana_value.take().map(i64::from), "mana value", true),
                (g.max_mana_value.take().map(i64::from), "mana value", false),
            ] {
                if let Some(n) = v {
                    let side = if more { "greater" } else { "less" };
                    after.push_str(&format!(" with {what} {n} or {side}"));
                }
            }
            let adj = spell_adjectives(&g);
            let s = rel_subject(*by);
            let v = match (s == "you", *or_copy) {
                (true, false) => "cast",
                (false, false) => "casts",
                (true, true) => "cast or copy",
                (false, true) => "casts or copies",
            };
            if adj.is_empty() {
                format!("whenever {s} {v} a spell{after}")
            } else {
                format!("whenever {s} {v} a {adj} spell{after}")
            }
        }
        Trigger::Draws {
            by,
            second_each_turn: true,
            except_first_in_draw_step: false,
        } => {
            let s = rel_subject(*by);
            let whose = if s == "you" { "your" } else { "their" };
            format!(
                "whenever {s} {} {whose} second card each turn",
                verb(s, "draw")
            )
        }
        Trigger::Draws { by, .. } => {
            let s = rel_subject(*by);
            format!("whenever {s} {} a card", verb(s, "draw"))
        }
        Trigger::Discards { by } => {
            let s = rel_subject(*by);
            format!("whenever {s} {} a card", verb(s, "discard"))
        }
        Trigger::Sacrifices { by, what } => {
            let s = rel_subject(*by);
            format!(
                "whenever {s} {} a {}",
                verb(s, "sacrifice"),
                filter_phrase(what, false)
            )
        }
        Trigger::BeginningOf {
            step: StepName::BeginningOfCombat,
            whose,
        } => {
            if *whose == PlayerRel::You {
                "at the beginning of combat on your turn".into()
            } else {
                "at the beginning of combat on each player's turn".into()
            }
        }
        Trigger::BeginningOf { step, whose } => {
            let w = match whose {
                PlayerRel::You => "your",
                PlayerRel::Opponent => "each opponent's",
                PlayerRel::Any => "each",
            };
            let s = match step {
                StepName::Upkeep => "upkeep",
                StepName::Draw => "draw step",
                StepName::End => "end step",
                StepName::PrecombatMain => "precombat main phase",
                StepName::PostcombatMain => "postcombat main phase",
                StepName::Main => "main phase",
                StepName::BeginningOfCombat => "combat",
                StepName::Cleanup => "the next cleanup step",
                StepName::EndOfCombat => "the next end of combat step",
            };
            format!("at the beginning of {w} {s}")
        }
        other => format!("<{other:?}>"),
    }
}

/// The text of "activate only if [condition]".
fn for_each_text_q(q: &Quantity) -> Option<String> {
    match q {
        Quantity::Expr(e) => for_each_text(e),
        Quantity::Fixed(_) => None,
    }
}

/// What "for each" counts, as text (see the parser's `for_each_qty`).
fn for_each_text(e: &QuantityExpr) -> Option<String> {
    Some(match e {
        QuantityExpr::Count(f)
            if *f
                == (ObjectFilter {
                    zone: Some(ZoneName::Graveyard),
                    owner: PlayerRel::You,
                    ..ObjectFilter::default()
                }) =>
        {
            "card in your graveyard".into()
        }
        QuantityExpr::Count(f) if f.zone.is_none() => filter_phrase(f, false),
        // "creature card in your graveyard" (Golgari Grave-Troll).
        QuantityExpr::Count(f)
            if f.zone == Some(ZoneName::Graveyard) && f.owner == PlayerRel::You =>
        {
            let bare = ObjectFilter {
                zone: None,
                owner: PlayerRel::Any,
                ..f.clone()
            };
            format!("{} card in your graveyard", filter_phrase(&bare, false))
        }
        QuantityExpr::CardsInHand(PlayerRef::You) => "card in your hand".into(),
        QuantityExpr::Domain => "basic land type among lands you control".into(),
        QuantityExpr::CreaturesAttackedThisTurn => "creature that attacked this turn".into(),
        QuantityExpr::CreaturesDiedThisTurn(f)
            if *f
                == (ObjectFilter {
                    types: vec!["creature".into()],
                    ..ObjectFilter::default()
                }) =>
        {
            "creature that died this turn".into()
        }
        QuantityExpr::BlockingThis => "creature blocking it".into(),
        QuantityExpr::TimesKicked => "time it was kicked".into(),
        QuantityExpr::Plus(q, -1) if **q == Quantity::Expr(QuantityExpr::BlockingThis) => {
            "creature blocking it beyond the first".into()
        }
        QuantityExpr::ColorsAmong(f) => format!("color among {}", filter_phrase(f, true)),
        QuantityExpr::PartySize(PlayerRef::You) => "creature in your party".into(),
        QuantityExpr::NumberRemembered(k) if k == "sacrificed" => {
            "creature sacrificed this way".into()
        }
        QuantityExpr::GraveyardsWithAtLeast(n) => {
            format!("graveyard with {} or more cards in it", number_word(*n))
        }
        QuantityExpr::CountersOn {
            what: ObjectRef::This,
            counter,
        } => format!("{} counter on ~", counter_word(counter)),
        _ => return None,
    })
}

/// The condition of "if [condition], [effect] (instead)", when it reads back
/// as the same condition.
fn if_phrase(c: &Condition) -> Option<String> {
    if let Some(s) = died_phrase(c) {
        return Some(s);
    }
    Some(match c {
        Condition::Kicked => "~ was kicked".into(),
        Condition::Awakened => "~'s awaken cost was paid".into(),
        Condition::Bargained => "~ was bargained".into(),
        Condition::GiftPromised => "the gift was promised".into(),
        Condition::CastFromGraveyard => "~ was cast from a graveyard".into(),
        Condition::YouAreMonarch => "you're the monarch".into(),
        Condition::FirstCombatPhase => "it's the first combat phase of the turn".into(),
        Condition::CitysBlessing => "you have the city's blessing".into(),
        Condition::MaxSpeed => "you have max speed".into(),
        Condition::RingTemptedAtLeast(n) => {
            format!("the ring has tempted you {} or more times", number_word(*n))
        }
        Condition::GainedLifeThisTurn => "you gained life this turn".into(),
        Condition::AtLeast(
            Quantity::Expr(QuantityExpr::PartySize(PlayerRef::You)),
            Quantity::Fixed(4),
        ) => "you have a full party".into(),
        // "an artifact card was discarded this way".
        Condition::RememberedMatches { name, filter } if name == "discarded" => {
            format!("a {} was discarded this way", card_phrase(filter))
        }
        // "another Desert was returned this way".
        Condition::RememberedMatches { name, filter } if name == "returned" => {
            format!("{} was returned this way", filter_phrase(filter, false))
        }
        // "it has unearth": a keyword filter on the last target.
        Condition::TargetMatches { filter, .. }
            if filter.with_keyword.len() == 1
                && *filter
                    == ObjectFilter {
                        with_keyword: filter.with_keyword.clone(),
                        ..ObjectFilter::default()
                    } =>
        {
            let k = keyword(&filter.with_keyword[0]);
            format!("it has {}", k.split(" {").next().unwrap_or(&k))
        }
        Condition::AtLeast(
            Quantity::Expr(QuantityExpr::ManaSpentToCast(ObjectRef::Triggering)),
            Quantity::Fixed(n),
        ) => format!("{n} or more mana was spent to cast that spell"),
        _ => {
            let s = activation_phrase(c);
            return (crate::parse::activation_condition(&s).as_ref() == Some(c)).then_some(s);
        }
    })
}

/// Morbid's "a creature died this turn" (CR 700.4).
fn died_phrase(c: &Condition) -> Option<String> {
    if *c
        == Condition::AtLeast(
            Quantity::Expr(QuantityExpr::OpponentsLostLifeThisTurn),
            Quantity::Fixed(1),
        )
    {
        return Some("an opponent lost life this turn".into());
    }
    let Condition::AtLeast(
        Quantity::Expr(QuantityExpr::CreaturesDiedThisTurn(f)),
        Quantity::Fixed(n),
    ) = c
    else {
        return None;
    };
    let mut g = f.clone();
    let whose = match g.controller {
        PlayerRel::You => " you control",
        PlayerRel::Opponent => " an opponent controlled",
        _ => "",
    };
    g.controller = PlayerRel::Any;
    if g.types != ["creature"]
        || g != (ObjectFilter {
            types: vec!["creature".into()],
            ..ObjectFilter::default()
        })
    {
        return None;
    }
    Some(if *n == 1 {
        format!("a creature{whose} died this turn")
    } else {
        format!(
            "{} or more creatures{whose} died this turn",
            number_word(u32::try_from(*n).unwrap_or(0))
        )
    })
}

fn activation_phrase(c: &Condition) -> String {
    if let Some(s) = died_phrase(c) {
        return s;
    }
    match c {
        Condition::YouAttackedThisTurn => "you attacked this turn".into(),
        Condition::Not(inner) if **inner == Condition::YouAttackedThisTurn => {
            "you didn't attack with a creature this turn".into()
        }
        Condition::AttackedWithAtLeast(n) => format!(
            "you attacked with {} or more creatures this turn",
            number_word(*n)
        ),
        Condition::CreatedTokenThisTurn => "you created a token this turn".into(),
        Condition::ItHadCounters => "it had counters on it".into(),
        // "~ is equipped" / "~ is enchanted".
        Condition::AtLeast(Quantity::Expr(QuantityExpr::Count(f)), Quantity::Fixed(1))
            if f.attached_to_this
                && f.subtypes.len() == 1
                && f.types.is_empty()
                && ["equipment", "aura"].contains(&f.subtypes[0].to_lowercase().as_str()) =>
        {
            if f.subtypes[0].eq_ignore_ascii_case("equipment") {
                "~ is equipped".into()
            } else {
                "~ is enchanted".into()
            }
        }
        Condition::Not(inner)
            if matches!(
                &**inner,
                Condition::AtLeast(
                    Quantity::Expr(QuantityExpr::CardsInHand(PlayerRef::You)),
                    Quantity::Fixed(1)
                )
            ) =>
        {
            "you have no cards in hand".into()
        }
        Condition::Not(inner)
            if matches!(
                &**inner,
                Condition::AtLeast(
                    Quantity::Expr(QuantityExpr::CardsInHand(PlayerRef::Triggering)),
                    Quantity::Fixed(n)
                ) if *n >= 1
            ) =>
        {
            let Condition::AtLeast(_, Quantity::Fixed(n)) = &**inner else {
                unreachable!()
            };
            format!(
                "that player has {} or fewer cards in hand",
                number_word(u32::try_from(*n - 1).unwrap_or(0))
            )
        }
        // "you control an Urza's Mine and an Urza's Power-Plant".
        Condition::All(v)
            if v.len() == 2
                && v.iter()
                    .all(|x| activation_phrase(x).starts_with("you control a")) =>
        {
            format!(
                "{} and {}",
                activation_phrase(&v[0]),
                activation_phrase(&v[1]).trim_start_matches("you control ")
            )
        }
        Condition::AnyOf(v) if v.len() == 2 => format!(
            "{} or if {}",
            activation_phrase(&v[0]),
            activation_phrase(&v[1])
        ),
        // "enchanted creature is white and untapped" (Nature's Chosen).
        // "equipped creature is a human" (Silver-Inlaid Dagger).
        Condition::AttachedToMatches(f)
            if f.subtypes.len() == 1
                && *f
                    == (ObjectFilter {
                        subtypes: f.subtypes.clone(),
                        ..ObjectFilter::default()
                    }) =>
        {
            let t = f.subtypes[0].to_lowercase();
            format!("enchanted creature is {} {t}", article(&t))
        }
        Condition::AttachedToMatches(f)
            if *f
                == (ObjectFilter {
                    color: f.color.clone(),
                    tapped: f.tapped,
                    supertypes: f.supertypes.clone(),
                    ..ObjectFilter::default()
                })
                && (f.supertypes.is_empty() || f.supertypes == ["legendary"]) =>
        {
            let mut words: Vec<&str> = Vec::new();
            // "equipped creature is legendary" (Champion's Helm).
            if !f.supertypes.is_empty() {
                words.push("legendary");
            }
            match f.color.as_deref() {
                Some("W") => words.push("white"),
                Some("U") => words.push("blue"),
                Some("B") => words.push("black"),
                Some("R") => words.push("red"),
                Some("G") => words.push("green"),
                _ => {}
            }
            match f.tapped {
                Some(false) => words.push("untapped"),
                Some(true) => words.push("tapped"),
                None => {}
            }
            format!("enchanted creature is {}", words.join(" and "))
        }
        Condition::YouAreMonarch => "you're the monarch".into(),
        Condition::FirstCombatPhase => "it's the first combat phase of the turn".into(),
        Condition::CitysBlessing => "you have the city's blessing".into(),
        Condition::MaxSpeed => "you have max speed".into(),
        Condition::RingTemptedAtLeast(n) => {
            format!("the ring has tempted you {} or more times", number_word(*n))
        }
        Condition::GainedLifeThisTurn => "you gained life this turn".into(),
        Condition::AtLeast(
            Quantity::Expr(QuantityExpr::PartySize(PlayerRef::You)),
            Quantity::Fixed(4),
        ) => "you have a full party".into(),
        Condition::Kicked => "it was kicked".into(),
        Condition::SpellsCastLastTurn(2) => "a player cast two or more spells last turn".into(),
        Condition::Not(k) if **k == Condition::SpellsCastLastTurn(1) => {
            "no spells were cast last turn".into()
        }
        Condition::Not(k) if **k == Condition::Kicked => "it wasn't kicked".into(),
        Condition::OpponentControlsMore(f) => format!(
            "an opponent controls more {} than you",
            filter_phrase(f, true)
        ),
        Condition::AtLeast(
            Quantity::Expr(QuantityExpr::CountersOn {
                what: ObjectRef::This,
                counter,
            }),
            Quantity::Fixed(1),
        ) => format!("~ has a {} counter on it", counter_word(counter)),
        Condition::AtLeast(
            Quantity::Expr(QuantityExpr::CountersOn {
                what: ObjectRef::This,
                counter,
            }),
            Quantity::Fixed(n),
        ) => format!("~ has {n} or more {} counters on it", counter_word(counter)),
        Condition::AtLeast(
            Quantity::Expr(QuantityExpr::LifeOf(PlayerRef::You)),
            Quantity::Fixed(n),
        ) => {
            format!("you have {n} or more life")
        }
        // Field of the Dead.
        Condition::AtLeast(Quantity::Expr(QuantityExpr::DistinctNames(f)), Quantity::Fixed(n))
            if f.controller == PlayerRel::You =>
        {
            let mut g = f.clone();
            g.controller = PlayerRel::Any;
            format!(
                "you control {} or more {} with different names",
                number_word(u32::try_from(*n).unwrap_or(0)),
                filter_phrase(&g, true)
            )
        }
        Condition::Not(inner)
            if matches!(
                &**inner,
                Condition::AtLeast(
                    Quantity::Expr(QuantityExpr::CountersOn {
                        what: ObjectRef::This,
                        ..
                    }),
                    Quantity::Fixed(1)
                )
            ) =>
        {
            match &**inner {
                Condition::AtLeast(Quantity::Expr(QuantityExpr::CountersOn { counter, .. }), _) => {
                    format!("there are no {} counters on ~", counter_word(counter))
                }
                _ => String::new(),
            }
        }
        Condition::ControlCommander => "you control your commander".into(),
        Condition::ThisTapped => "~ is tapped".into(),
        Condition::ResolvedThisTurn(n) => {
            format!("this is time {n} this ability has resolved this turn")
        }
        Condition::ThisEnteredThisTurn => "~ entered this turn".into(),
        Condition::ThisInCommandZoneOrOnBattlefield => {
            "~ is in the command zone or on the battlefield".into()
        }
        Condition::Not(inner) if **inner == Condition::ThisTapped => "~ is untapped".into(),
        Condition::Not(inner)
            if matches!(
                &**inner,
                Condition::AtLeast(Quantity::Expr(QuantityExpr::Count(f)), Quantity::Fixed(1))
                    if f.controller == PlayerRel::You && !f.this
            ) =>
        {
            let Condition::AtLeast(Quantity::Expr(QuantityExpr::Count(f)), _) = &**inner else {
                unreachable!()
            };
            let mut g = f.clone();
            g.controller = PlayerRel::Any;
            format!("you control no {}", filter_phrase(&g, true))
        }
        Condition::AtLeast(Quantity::Expr(QuantityExpr::Count(f)), Quantity::Fixed(1))
            if f.this =>
        {
            format!("~ is a {}", f.types.join(" "))
        }
        Condition::AtLeast(Quantity::Expr(QuantityExpr::Count(f)), Quantity::Fixed(1))
            if !f.any_of.is_empty() && f.types.is_empty() && f.subtypes.is_empty() =>
        {
            let parts: Vec<String> = f
                .any_of
                .iter()
                .map(|g| format!("a {}", filter_phrase(g, false)))
                .collect();
            format!("you control {}", parts.join(" or "))
        }
        Condition::AtLeast(
            Quantity::Expr(QuantityExpr::CardTypesInGraveyard(PlayerRef::You)),
            Quantity::Fixed(n),
        ) => format!("there are {n} or more card types among cards in your graveyard"),
        Condition::AtLeast(Quantity::Expr(QuantityExpr::Count(f)), Quantity::Fixed(n))
            if f.zone == Some(crate::ir::ZoneName::Graveyard)
                && f.types.is_empty()
                && f.any_of.is_empty() =>
        {
            format!("there are {n} or more cards in your graveyard")
        }
        // "there are four or more permanent cards in your graveyard" (descend 4).
        Condition::AtLeast(Quantity::Expr(QuantityExpr::Count(f)), Quantity::Fixed(n))
            if f.zone == Some(crate::ir::ZoneName::Graveyard) && f.owner == PlayerRel::You =>
        {
            let mut g = f.clone();
            g.zone = None;
            g.owner = PlayerRel::Any;
            format!(
                "there are {n} or more {} in your graveyard",
                card_phrase_n(&g, true)
            )
        }
        Condition::AtLeast(Quantity::Expr(QuantityExpr::Count(f)), Quantity::Fixed(n)) => {
            let mut g = f.clone();
            g.controller = PlayerRel::Any;
            if *n == 1 {
                format!("you control a {}", filter_phrase(&g, false))
            } else {
                format!("you control {n} or more {}", filter_phrase(&g, true))
            }
        }
        other => format!("<{other:?}>"),
    }
}

/// The "unless" text of a conditional "enters tapped" (the condition under
/// which it applies, negated).
fn unless_phrase(c: &Condition) -> String {
    if let Condition::Not(inner) = c
        && let Condition::AnyPlayerLifeAtMost(n) = &**inner
    {
        return format!("a player has {n} or less life");
    }
    let count_phrase = |f: &ObjectFilter, n: i64, tail: &str| {
        let mut g = f.clone();
        let who = match g.controller {
            PlayerRel::Opponent => "your opponents control",
            _ => "you control",
        };
        g.controller = PlayerRel::Any;
        let plural = n != 1 || !tail.is_empty();
        let amount = if n == 1 && tail.is_empty() {
            "a".to_owned()
        } else {
            n.to_string()
        };
        format!("{who} {amount}{tail} {}", filter_phrase(&g, plural))
    };
    match c {
        Condition::Not(inner) => match &**inner {
            Condition::AtLeast(Quantity::Expr(QuantityExpr::Opponents), Quantity::Fixed(n)) => {
                format!("you have {n} or more opponents")
            }
            Condition::AtLeast(Quantity::Expr(QuantityExpr::Count(f)), Quantity::Fixed(n)) => {
                if *n == 1 {
                    count_phrase(f, 1, "")
                } else {
                    count_phrase(f, *n, " or more")
                }
            }
            other => format!("<{other:?}>"),
        },
        Condition::AtLeast(Quantity::Expr(QuantityExpr::Count(f)), Quantity::Fixed(n)) => {
            count_phrase(f, n - 1, " or fewer")
        }
        other => format!("<{other:?}>"),
    }
}

/// "artifacts and lands", "creatures and nonbasic lands your opponents control".
/// "the same is true for [spells] you control and [cards] you own that
/// aren't on the battlefield" for a type-changing static's `outside` part.
fn outside_suffix(f: &ObjectFilter, outside: bool) -> String {
    if !outside {
        return String::new();
    }
    let (spells, cards) = if f.types == ["creature"] {
        ("creature", "creature")
    } else if f.types.is_empty() && f.not_types == ["land"] {
        ("permanent", "nonland permanent")
    } else {
        return " <outside>".into();
    };
    format!(
        ". the same is true for {spells} spells you control and {cards} cards you own that aren't on the battlefield"
    )
}

fn group_phrase(f: &ObjectFilter) -> String {
    if f.any_of.is_empty() {
        return filter_phrase(f, true);
    }
    let parts = f
        .any_of
        .iter()
        .map(|g| filter_phrase(g, true))
        .collect::<Vec<_>>();
    // "artifacts, creatures, and lands" (Frozen Aether).
    let mut out = match parts.as_slice() {
        [init @ .., last] if init.len() >= 2 => format!("{}, and {last}", init.join(", ")),
        _ => parts.join(" and "),
    };
    match f.controller {
        PlayerRel::You => out.push_str(" you control"),
        PlayerRel::Opponent => out.push_str(" your opponents control"),
        PlayerRel::Any => {}
    }
    out
}

/// "flying and vigilance": the keywords of a run of grants.
fn grant_keywords(grants: &[StaticEffect]) -> String {
    grants
        .iter()
        .filter_map(|g| match g {
            StaticEffect::Grant { keyword: k, .. } => Some(keyword(k)),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" and ")
}

/// The change per counted object of [`StaticEffect::PumpPer`]: "+1/+1",
/// "+1/+0", or `each` ("-1/-1", "+2/+2").
fn per_pt(power_only: bool, each: Option<[i32; 2]>) -> String {
    let [p, t] = each.unwrap_or([1, i32::from(!power_only)]);
    format!("{p:+}/{t:+}")
}

fn static_effect(s: &StaticEffect) -> String {
    match s {
        StaticEffect::Pump {
            affected,
            power,
            toughness,
        } => format!(
            "{} get {power:+}/{toughness:+}",
            filter_phrase(affected, true)
        ),
        StaticEffect::Grant {
            affected,
            keyword:
                k @ (Keyword::CantBeBlocked
                | Keyword::CantBlock
                | Keyword::CantAttack
                | Keyword::CanBlockAdditional
                | Keyword::CanBlockAnyNumber
                | Keyword::CanBlockOnlyFlying
                | Keyword::AttacksEachCombat),
        } => format!(
            "{} {}",
            filter_phrase(affected, true),
            keyword(k).trim_start_matches("~ ")
        ),
        StaticEffect::Grant {
            affected,
            keyword: k,
        } => format!("{} have {}", filter_phrase(affected, true), keyword(k)),
        StaticEffect::LoseAllAbilities { affected } => {
            format!("{} lose all abilities", filter_phrase(affected, true))
        }
        // Encroaching Mycosynth.
        StaticEffect::AddTypes {
            affected,
            types,
            subtypes,
            outside,
        } if types == &["artifact"] && subtypes.is_empty() && affected.controller == PlayerRel::You => {
            format!(
                "{} are artifacts in addition to their other types{}",
                filter_phrase(affected, true),
                outside_suffix(affected, *outside)
            )
        }
        // Dryad of the Ilysian Grove.
        StaticEffect::AddTypes {
            affected,
            types,
            subtypes,
            ..
        } if types.is_empty() && subtypes.len() == 5 => {
            if affected.attached {
                format!(
                    "{} is every basic land type in addition to its other types",
                    filter_phrase(affected, false)
                )
            } else {
                format!(
                    "{} are every basic land type in addition to their other types",
                    filter_phrase(affected, true)
                )
            }
        }
        // Maskwood Nexus.
        StaticEffect::AddCreatureTypes {
            affected,
            chosen: None,
            outside,
        } if affected.controller == PlayerRel::You && !affected.this => format!(
            "{} are every creature type{}",
            filter_phrase(affected, true),
            outside_suffix(affected, *outside)
        ),
        // Ashaya, Soul of the Wild.
        StaticEffect::AddTypes {
            affected,
            types,
            subtypes,
            ..
        } if types == &["land"] && subtypes.len() == 1 => format!(
            "{} are {} lands in addition to their other types",
            filter_phrase(affected, true),
            subtypes[0].to_lowercase()
        ),
        // Adaptive Automaton.
        StaticEffect::AddCreatureTypes {
            affected,
            chosen: Some(_),
            ..
        } if affected.this => "~ is the chosen type in addition to its other types".into(),
        // Lifecraft Engine.
        StaticEffect::AddCreatureTypes {
            affected,
            chosen: Some(_),
            ..
        } => format!(
            "{} are the chosen creature type in addition to their other types",
            filter_phrase(affected, true)
        ),
        StaticEffect::AddCreatureTypes {
            affected,
            chosen: None,
            ..
        } => format!("{} is all creature types", filter_phrase(affected, false)),
        StaticEffect::Multi(v) => match v.as_slice() {
            // Stalactite Dagger.
            [
                pump @ StaticEffect::Pump { affected, .. },
                StaticEffect::AddCreatureTypes {
                    affected: b,
                    chosen: None,
                    ..
                },
            ] if affected == b => format!("{} and is all creature types", static_effect(pump)),
            // Black Mage's Rod.
            [
                StaticEffect::Pump {
                    affected,
                    power,
                    toughness,
                },
                StaticEffect::GrantAbility {
                    affected: b,
                    ability,
                },
                StaticEffect::AddTypes {
                    affected: c,
                    types,
                    subtypes,
                    ..
                },
            ] if affected == b && affected == c && types.is_empty() && subtypes.len() == 1 => {
                let sub = subtypes[0].to_lowercase();
                let article = if sub.starts_with(['a', 'e', 'i', 'o', 'u']) {
                    "an"
                } else {
                    "a"
                };
                format!(
                    "{} gets {power:+}/{toughness:+}, has \"{},\" and is {article} {sub} in addition to its other types",
                    filter_phrase(affected, false),
                    crate::render::render_line(&crate::parse::LineIr::Abilities(vec![(**ability).clone()]))
                )
            }
            [
                StaticEffect::Pump {
                    affected,
                    power,
                    toughness,
                },
                StaticEffect::LoseKeyword {
                    affected: b,
                    keyword: k,
                },
            ] if affected == b => format!(
                "{} get {power:+}/{toughness:+} and lose {}",
                filter_phrase(affected, true),
                keyword(k)
            ),
            // "enchanted creature gets +2/+1 and can't block" (Gnarled
            // Scarhide), "… and can't be blocked" (Aether Tunnel).
            [
                StaticEffect::Pump {
                    affected,
                    power,
                    toughness,
                },
                StaticEffect::Grant {
                    affected: b,
                    keyword:
                        k @ (Keyword::CantBlock
                        | Keyword::CantBeBlocked
                        | Keyword::AttacksEachCombat),
                },
            ] if affected == b => format!(
                "{} get {power:+}/{toughness:+} and {}",
                filter_phrase(affected, true),
                keyword(k).trim_start_matches("~ ")
            ),
            // "enchanted creature gets -2/-0 and loses all abilities".
            [
                StaticEffect::Pump {
                    affected,
                    power,
                    toughness,
                },
                StaticEffect::LoseAllAbilities { affected: b },
            ] if affected == b => format!(
                "{} get {power:+}/{toughness:+} and lose all abilities",
                filter_phrase(affected, true)
            ),
            [
                StaticEffect::Pump {
                    affected,
                    power,
                    toughness,
                },
                grants @ ..,
            ] if !grants.is_empty()
                && grants.iter().all(|g| matches!(g, StaticEffect::Grant { affected: b, .. } if b == affected)) =>
            {
                format!(
                    "{} get {power:+}/{toughness:+} and have {}",
                    filter_phrase(affected, true),
                    grant_keywords(grants)
                )
            }
            [
                StaticEffect::Grant {
                    affected,
                    keyword: Keyword::CantAttack,
                },
                StaticEffect::Grant {
                    affected: b,
                    keyword: Keyword::CantBlock,
                },
            ] if affected == b => {
                format!("{} can't attack or block", filter_phrase(affected, true))
            }
            [
                StaticEffect::Grant {
                    affected,
                    keyword: Keyword::CantBlock,
                },
                StaticEffect::Grant {
                    affected: b,
                    keyword: Keyword::CantBeBlocked,
                },
            ] if affected == b => format!(
                "{} can't block and can't be blocked",
                filter_phrase(affected, true)
            ),
            // "equipped creature can't be blocked and has shroud".
            [
                StaticEffect::Grant {
                    affected,
                    keyword: Keyword::CantBeBlocked,
                },
                rest @ ..,
            ] if !rest.is_empty()
                && rest.iter().all(|g| matches!(g, StaticEffect::Grant { affected: b, .. } if b == affected)) =>
            {
                format!(
                    "{} can't be blocked and have {}",
                    filter_phrase(affected, !affected.attached),
                    grant_keywords(rest)
                )
            }
            [StaticEffect::Grant { affected, .. }, ..]
                if v.iter().all(|g| matches!(g, StaticEffect::Grant { affected: b, .. } if b == affected)) =>
            {
                format!("{} have {}", filter_phrase(affected, true), grant_keywords(v))
            }
            _ => format!("<{s:?}>"),
        },
        StaticEffect::PumpPer {
            affected,
            life: true,
            each: Some([-1, -1]),
            ..
        } if affected.this => "~ gets -x/-x, where x is your life total".into(),
        StaticEffect::SetBasePt {
            affected,
            power: crate::ir::BasePt::YourLife,
            toughness: crate::ir::BasePt::YourLife,
        } if affected.this => "~'s power and toughness are each equal to your life total".into(),
        StaticEffect::PumpPer {
            affected,
            power_only,
            domain: true,
            each,
            ..
        } => format!(
            "{} get {} for each basic land type among lands you control",
            filter_phrase(affected, true),
            per_pt(*power_only, *each)
        ),
        StaticEffect::PumpPer {
            affected,
            per,
            power_only,
            colors: false,
            each,
            ..
        } if per.zone == Some(ZoneName::Hand) && per.owner == PlayerRel::You => format!(
            // "~ gets -1/-1 for each card in your hand" (Dread Slag).
            "{} get {} for each card in your hand",
            filter_phrase(affected, true),
            per_pt(*power_only, *each)
        ),
        StaticEffect::PumpPer {
            affected,
            per,
            power_only,
            colors: false,
            each,
            ..
        } if per.zone == Some(ZoneName::Graveyard) => {
            // "for each land card in your graveyard" (Knight of the Reliquary).
            let bare = ObjectFilter {
                zone: None,
                owner: PlayerRel::Any,
                ..per.clone()
            };
            format!(
                "{} get {} for each {} card in your graveyard",
                filter_phrase(affected, true),
                per_pt(*power_only, *each),
                filter_phrase(&bare, false)
            )
        }
        StaticEffect::PumpPer {
            affected,
            per,
            power_only,
            colors,
            each,
            ..
        } => format!(
            "{} get {} for each {}{}",
            filter_phrase(affected, true),
            per_pt(*power_only, *each),
            if *colors { "color among " } else { "" },
            filter_phrase(per, *colors).replacen("another ", "other ", 1)
        ),
        StaticEffect::DoesntUntap(f) if f.this => "~ doesn't untap during your untap step".into(),
        StaticEffect::DoesntUntap(f) if !f.attached && f.controller == PlayerRel::Any => format!(
            "{} don't untap during their controllers' untap steps",
            filter_phrase(f, true)
        ),
        StaticEffect::DoesntUntap(f) => format!(
            "{} doesn't untap during its controller's untap step",
            filter_phrase(f, false)
        ),
        StaticEffect::Rule(RuleMod::CantBeCountered) => "~ can't be countered".into(),
        StaticEffect::Rule(RuleMod::AssignAsThoughUnblocked) => {
            "you may have ~ assign its combat damage as though it weren't blocked".into()
        }
        StaticEffect::Rule(RuleMod::CantAttackUnlessDefenderControls(f)) => format!(
            "~ can't attack unless defending player controls a {}",
            filter_phrase(f, false)
        ),
        StaticEffect::Rule(RuleMod::CantAttackIfDefenderControls(f)) => format!(
            "~ can't attack if defending player controls a {}",
            filter_phrase(f, false)
        ),
        StaticEffect::Rule(RuleMod::CantBeBlockedIfDefenderControls(f)) => format!(
            "~ can't be blocked as long as defending player controls a {}",
            filter_phrase(f, false)
        ),
        StaticEffect::Rule(RuleMod::LandsEnterUntapped) => "lands you control enter untapped".into(),
        StaticEffect::Rule(RuleMod::SpellsCostAtLeast(n)) => {
            let w = number_word(*n);
            format!("each spell that would cost less than {w} mana to cast costs {w} mana to cast")
        }
        // Rootpath Purifier.
        StaticEffect::AddSupertype {
            affected,
            supertype,
            outside_zone: Some(ZoneName::Library),
        } if supertype == "Basic"
            && *affected
                == (ObjectFilter {
                    types: vec!["land".into()],
                    controller: PlayerRel::You,
                    ..ObjectFilter::default()
                }) =>
        {
            "lands you control and land cards in your library are basic".into()
        }
        StaticEffect::Rule(RuleMod::OneOfEach(kinds)) => {
            let k: Vec<String> = kinds.iter().map(|x| x.to_lowercase()).collect();
            let list = match k.as_slice() {
                [a, b] => format!("{a} or {b}"),
                [init @ .., last] => format!("{}, or {last}", init.join(", ")),
                [] => String::new(),
            };
            format!("if you would create a {list} token, instead create one of each")
        }
        StaticEffect::Rule(RuleMod::ExtraTokenCreated(name)) => format!(
            "if one or more tokens would be created under your control, those tokens plus an additional {} token are created instead",
            name.to_lowercase()
        ),
        StaticEffect::Rule(RuleMod::TokensAdded { subtype, extra: 1 }) => {
            let k = subtype.to_lowercase();
            format!("if you would create one or more {k} tokens, instead create those tokens plus an additional {k} token")
        }
        StaticEffect::Rule(RuleMod::TokensMultiplied(2)) => "if an effect would create one or more tokens under your control, it creates twice that many of those tokens instead".into(),
        StaticEffect::Rule(RuleMod::CountersMultiplied { counter: None, factor: 2, .. }) => "if an effect would put one or more counters on a permanent you control, it puts twice that many of those counters on that permanent instead".into(),
        StaticEffect::Rule(RuleMod::CountersMultiplied { counter: Some(CounterKind::PlusOne), factor: 2, .. }) => "if one or more +1/+1 counters would be put on a creature you control, twice that many +1/+1 counters are put on that creature instead".into(),
        StaticEffect::Rule(RuleMod::CountersAdded { counter, on, extra: 1 })
            if matches!(counter, None | Some(CounterKind::PlusOne)) =>
        {
            let on = if on.this {
                "~".to_owned()
            } else {
                let mut g = on.clone();
                let other = g.other;
                g.other = false;
                let p = filter_phrase(&g, false);
                if other {
                    format!("another {p}")
                } else {
                    format!("{} {p}", article(&p))
                }
            };
            if counter.is_some() {
                format!("if one or more +1/+1 counters would be put on {on}, that many plus one +1/+1 counters are put on it instead")
            } else {
                format!("if one or more counters would be put on {on}, that many plus one of each of those kinds of counters are put on it instead")
            }
        }
        StaticEffect::Rule(RuleMod::LifeGainMultiplied(2)) => "if you would gain life, you gain twice that much life instead".into(),
        StaticEffect::Rule(RuleMod::DamageMultiplied { any_source: false, to_opponents: true, factor: 2 }) => "if a source you control would deal damage to an opponent or a permanent an opponent controls, it deals double that damage instead".into(),
        StaticEffect::Rule(RuleMod::DamageMultiplied { any_source: false, to_opponents: false, factor: 3 }) => "if a source you control would deal damage to a permanent or player, it deals triple that damage to that permanent or player instead".into(),
        StaticEffect::Rule(RuleMod::DamageMultiplied { any_source: false, to_opponents: false, factor: 2 }) => "if a source you control would deal damage to a permanent or player, it deals double that damage to that permanent or player instead".into(),
        StaticEffect::Rule(RuleMod::AttachedDamageMultiplied(2)) => "double all damage equipped creature would deal".into(),
        StaticEffect::Rule(RuleMod::DamageMultiplied { any_source: true, to_opponents: false, factor: 2 }) => "if a source would deal damage to a permanent or player, it deals double that damage to that permanent or player instead".into(),
        StaticEffect::GrantAbility { affected, ability } => format!(
            "{}{} have \"{}.\"",
            if affected.controller == PlayerRel::Any && !affected.attached && !affected.other {
                "all "
            } else {
                ""
            },
            filter_phrase(affected, !affected.attached),
            crate::render::render_line(&crate::parse::LineIr::Abilities(vec![(**ability).clone()]))
        ),
        StaticEffect::Rule(RuleMod::SpendManaAsAnyColor) => {
            "you may spend mana as though it were mana of any color".into()
        }
        StaticEffect::Rule(RuleMod::BlueAsAnyColorForOwnAbilities) => "you may spend blue mana as though it were mana of any color to pay the activation costs of ~'s abilities".into(),
        StaticEffect::CantCast {
            who: PlayerRel::Opponent,
            spells,
        } if *spells == ObjectFilter::default() => "your opponents can't cast spells".into(),
        // Sanctum Prelate.
        StaticEffect::CantCast {
            who: PlayerRel::Any,
            spells,
        } if spells.mana_value_chosen.is_some()
            && *spells
                == ObjectFilter {
                    not_types: vec!["creature".into()],
                    mana_value_chosen: spells.mana_value_chosen.clone(),
                    ..ObjectFilter::default()
                } =>
        {
            "noncreature spells with mana value equal to the chosen number can't be cast".into()
        }
        StaticEffect::Rule(RuleMod::MayChooseNotToUntap) => {
            "you may choose not to untap ~ during your untap step".into()
        }
        StaticEffect::Rule(RuleMod::CastAsThoughFlash(f)) => {
            let (kinds, qualifier) = spell_kinds(f);
            format!("you may cast {kinds} spells{qualifier} as though they had flash")
        }
        StaticEffect::Rule(RuleMod::UntapDuringOthersUntap(f)) => format!(
            "untap {} during each other player's untap step",
            if f.this {
                "~".to_string()
            } else {
                format!("all {}", filter_phrase(f, true))
            }
        ),
        StaticEffect::Rule(RuleMod::TriggersAdditionalTime(f)) => {
            let p = filter_phrase(f, false);
            let article = if f.other {
                ""
            } else if p.starts_with(['a', 'e', 'i', 'o', 'u']) {
                "an "
            } else {
                "a "
            };
            format!(
                "if a triggered ability of {article}{p} triggers, that ability triggers an additional time"
            )
        }
        StaticEffect::Rule(RuleMod::CausedTriggersAdditionalTime { cause, source }) => {
            let a = |p: String| {
                if p.starts_with(['a', 'e', 'i', 'o', 'u']) {
                    format!("an {p}")
                } else {
                    format!("a {p}")
                }
            };
            let (f, verb) = match cause {
                crate::ir::TriggerCause::Entering(f) => (f, "entering"),
                crate::ir::TriggerCause::Dying(f) => (f, "dying"),
                crate::ir::TriggerCause::Attacking(f) => (f, "attacking"),
            };
            format!(
                "if {} {verb} causes a triggered ability of {} to trigger, that ability triggers an additional time",
                a(filter_phrase(f, false)),
                a(filter_phrase(source, false))
            )
        }
        StaticEffect::Rule(RuleMod::CantBeBlockedByMoreThanOne) => {
            "~ can't be blocked by more than one creature".into()
        }
        StaticEffect::Rule(RuleMod::CrewPowerBonus { n, saddles }) => format!(
            "~ {}crews vehicles as though its power were {n} greater",
            if *saddles { "saddles mounts and " } else { "" }
        ),
        StaticEffect::Rule(RuleMod::CantBeBlockedExceptBy(f)) => {
            // "creatures with flying or reach": each alternative one keyword.
            let alts: Option<Vec<String>> = (f.any_of.len() == 2)
                .then(|| {
                    f.any_of
                        .iter()
                        .map(|a| match a.with_keyword.as_slice() {
                            [k] if *a == ObjectFilter { with_keyword: vec![k.clone()], ..ObjectFilter::default() } => {
                                Some(keyword(k))
                            }
                            _ => None,
                        })
                        .collect()
                })
                .flatten();
            match alts {
                Some(ks) => format!("~ can't be blocked except by creatures with {}", ks.join(" or ")),
                None => format!("~ can't be blocked except by {}", filter_phrase(f, true)),
            }
        }
        StaticEffect::Rule(RuleMod::CantBeBlockedByPowerAtMost(n)) => {
            format!("~ can't be blocked by creatures with power {n} or less")
        }
        StaticEffect::Rule(RuleMod::CantBeBlockedBy(f)) => {
            format!("~ can't be blocked by {}", filter_phrase(f, true))
        }
        StaticEffect::Rule(RuleMod::CantBeBlockedByPowerAtLeast(n)) => {
            format!("~ can't be blocked by creatures with power {n} or greater")
        }
        StaticEffect::Rule(RuleMod::CantBlockPowerAtLeast(n)) => {
            format!("~ can't block creatures with power {n} or greater")
        }
        StaticEffect::Rule(RuleMod::CantBlockPowerAtMost(n)) => {
            format!("~ can't block creatures with power {n} or less")
        }
        // Merged onto the line before it by `render_abilities`.
        StaticEffect::Rule(RuleMod::GoadsEnchanted) => "\u{2}is goaded".into(),
        // Merged onto the line before it by `render_abilities` (Arrest).
        StaticEffect::CantActivate {
            who: PlayerRel::Any,
            sources,
            except_mana,
        } if sources.attached => format!(
            "\u{1}its activated abilities can't be activated{}",
            if *except_mana {
                " unless they're mana abilities"
            } else {
                ""
            }
        ),
        StaticEffect::CantActivate {
            who: PlayerRel::Any,
            sources,
            except_mana,
        } if !sources.this => format!(
            "activated abilities of {} can't be activated{}",
            filter_phrase(sources, true),
            if *except_mana {
                " unless they're mana abilities"
            } else {
                ""
            }
        ),
        StaticEffect::CantActivate {
            who: PlayerRel::Opponent,
            sources,
            except_mana: false,
        } => format!(
            "your opponents can't activate abilities of {}",
            filter_phrase(sources, true)
        ),
        StaticEffect::Rule(RuleMod::MayCastFromGraveyard) => {
            "you may cast ~ from your graveyard".into()
        }
        StaticEffect::Rule(RuleMod::MayCastFromExile) => "you may cast ~ from exile".into(),
        StaticEffect::Rule(RuleMod::ManaAbilitiesCostLife(n)) => {
            format!("mana abilities of ~ cost an additional {n} life to activate")
        }
        StaticEffect::Rule(RuleMod::MayCastLinkedExiles { filter, extra }) => {
            let mut f = filter.clone();
            f.remembered = None;
            let cost = costs(extra);
            format!(
                "you may cast {} spells from among cards you own exiled with ~ by {} in addition to paying their other costs",
                filter_phrase(&f, false),
                cost.strip_prefix("remove ").map_or(cost.clone(), |c| format!("removing {c}"))
            )
        }
        StaticEffect::Rule(RuleMod::MayCastFromGraveyardOrExile) => {
            "you may cast ~ from your graveyard or from exile".into()
        }
        StaticEffect::Rule(RuleMod::CantBeBlockedExceptByNOrMore(n)) => {
            format!("~ can't be blocked except by {n} or more creatures")
        }
        StaticEffect::Rule(RuleMod::CantBeBlockedByLesserPower) => {
            "creatures with power less than ~'s power can't block it".into()
        }
        StaticEffect::PlayerRule {
            who: PlayerRel::You,
            rule: PlayerRuleKind::Hexproof,
        } => "you have hexproof".into(),
        StaticEffect::PlayerRule {
            who: PlayerRel::You,
            rule: PlayerRuleKind::Shroud,
        } => "you have shroud".into(),
        StaticEffect::Rule(RuleMod::AttacksEachCombat) => "~ attacks each combat if able".into(),
        StaticEffect::Rule(RuleMod::BlocksEachCombat) => "~ blocks each combat if able".into(),
        StaticEffect::Rule(RuleMod::MustBeBlocked) => "~ must be blocked if able".into(),
        StaticEffect::Rule(RuleMod::AllAbleBlockIt) => "all creatures able to block ~ do so".into(),
        StaticEffect::Rule(RuleMod::PreventAllDamageToThis) => {
            "prevent all damage that would be dealt to ~".into()
        }
        StaticEffect::Rule(RuleMod::PreventDamageToThisRemovingCounter(k)) => format!(
            "if damage would be dealt to ~, prevent that damage. remove a {} counter from ~",
            counter_word(k)
        ),
        StaticEffect::Rule(RuleMod::PreventAllCombatDamageToThis) => {
            "prevent all combat damage that would be dealt to ~".into()
        }
        StaticEffect::Rule(RuleMod::PreventDamageTo {
            what,
            combat,
            noncombat,
        }) => format!(
            "prevent all {}damage that would be dealt to {}",
            match (combat, noncombat) {
                (true, _) => "combat ",
                (_, true) => "noncombat ",
                _ => "",
            },
            filter_phrase(what, true)
        ),
        StaticEffect::Rule(RuleMod::PreventDamageAttached { to, by, combat }) => format!(
            "prevent all {}damage that would be dealt {}enchanted creature",
            if *combat { "combat " } else { "" },
            match (to, by) {
                (true, true) => "to and dealt by ",
                (true, false) => "to ",
                _ => "by ",
            }
        ),
        StaticEffect::Rule(RuleMod::Alone { attack, block }) => format!(
            "~ can't {} alone",
            match (attack, block) {
                (true, true) => "attack or block",
                (true, false) => "attack",
                _ => "block",
            }
        ),
        StaticEffect::Rule(RuleMod::AttackTax {
            generic,
            attackers,
            planeswalkers,
        }) => format!(
            "{} can't attack you{} unless their controller pays {{{generic}}} for each {}",
            filter_phrase(attackers, true),
            if *planeswalkers { " or planeswalkers you control" } else { "" },
            if *planeswalkers {
                "of those creatures"
            } else {
                "creature they control that's attacking you"
            }
        ),
        StaticEffect::Rule(RuleMod::TopRevealed) => {
            "play with the top card of your library revealed".into()
        }
        StaticEffect::Rule(RuleMod::PlayFromTop {
            spells_min_mana_value: None,
            lands_only: true,
            spell_types,
            no_lands: false,
        }) if spell_types.is_empty() => "you may play lands from the top of your library".into(),
        StaticEffect::Rule(RuleMod::PlayFromTop {
            spells_min_mana_value: None,
            lands_only: false,
            spell_types,
            no_lands: false,
        }) if spell_types.is_empty() => {
            "you may play lands and cast spells from the top of your library".into()
        }
        StaticEffect::Rule(RuleMod::PlayFromTop {
            spells_min_mana_value: None,
            lands_only: false,
            spell_types,
            no_lands: true,
        }) if spell_types.len() == 1 => format!(
            "you may cast {} spells from the top of your library",
            spell_types[0]
        ),
        StaticEffect::Rule(RuleMod::LookAtTop) => {
            "you may look at the top card of your library any time".into()
        }
        StaticEffect::Rule(RuleMod::ControlEnchanted) => "you control enchanted creature".into(),
        StaticEffect::PlayerRule {
            who: PlayerRel::You,
            rule: PlayerRuleKind::DamageCantReduceBelowOne,
        } => "damage that would reduce your life total to less than 1 reduces it to 1 instead".into(),
        StaticEffect::PlayerRule {
            who: PlayerRel::You,
            rule: PlayerRuleKind::AdditionalLands(n),
        } => {
            if *n == 1 {
                "you may play an additional land on each of your turns".into()
            } else {
                format!("you may play {n} additional lands on each of your turns")
            }
        }
        StaticEffect::SetBasePt {
            affected,
            power: crate::ir::BasePt::Domain,
            toughness,
        } if affected.this
            && matches!(toughness, crate::ir::BasePt::Domain | crate::ir::BasePt::Printed) =>
        {
            if *toughness == crate::ir::BasePt::Domain {
                "~'s power and toughness are each equal to the number of basic land types among lands you control".into()
            } else {
                "~'s power is equal to the number of basic land types among lands you control".into()
            }
        }
        StaticEffect::SetBasePt {
            affected,
            power: crate::ir::BasePt::CardsInYour(z),
            toughness: crate::ir::BasePt::CardsInYour(w),
        } if affected.this && z == w => format!(
            "~'s power and toughness are each equal to the number of cards in your {}",
            if *z == ZoneName::Hand { "hand" } else { "graveyard" }
        ),
        StaticEffect::SetBasePt {
            affected,
            power: crate::ir::BasePt::Count(f),
            toughness: crate::ir::BasePt::Count(g),
        } if affected.this
            && f == g
            && f.zone == Some(ZoneName::Graveyard)
            && matches!(f.owner, PlayerRel::You | PlayerRel::Any) =>
        {
            let bare = ObjectFilter {
                zone: None,
                owner: PlayerRel::Any,
                ..f.clone()
            };
            format!(
                "~'s power and toughness are each equal to the number of {} cards in {}",
                filter_phrase(&bare, false),
                if f.owner == PlayerRel::You {
                    "your graveyard"
                } else {
                    "all graveyards"
                }
            )
        }
        StaticEffect::SetBasePt {
            affected,
            power: crate::ir::BasePt::Count(f),
            toughness: crate::ir::BasePt::Count(g),
        } if affected.this && f == g => format!(
            "~'s power and toughness are each equal to the number of {}",
            filter_phrase(f, true)
        ),
        StaticEffect::SetBasePt {
            affected,
            power: crate::ir::BasePt::Count(f),
            toughness: crate::ir::BasePt::Printed,
        } if affected.this
            && f.zone == Some(ZoneName::Graveyard)
            && f.owner == PlayerRel::You =>
        {
            let bare = ObjectFilter {
                zone: None,
                owner: PlayerRel::Any,
                ..f.clone()
            };
            format!(
                "~'s power is equal to the number of {} cards in your graveyard",
                filter_phrase(&bare, false).replace(" or ", " and ")
            )
        }
        StaticEffect::SetBasePt {
            affected,
            power: crate::ir::BasePt::Count(f),
            toughness: crate::ir::BasePt::Printed,
        } if affected.this => format!(
            "~'s power is equal to the number of {}",
            filter_phrase(f, true)
        ),
        StaticEffect::PlayerRule {
            who: PlayerRel::You,
            rule: PlayerRuleKind::BlackManaAsTwoLife,
        } => "for each {b} in a cost, you may pay 2 life rather than pay that mana".into(),
        StaticEffect::Rule(RuleMod::OneSpellEachTurn) => {
            "each player can't cast more than one spell each turn".into()
        }
        StaticEffect::Rule(RuleMod::OpponentsOneDrawEachTurn) => {
            "each opponent can't draw more than one card each turn".into()
        }
        StaticEffect::Rule(RuleMod::OneDrawEachTurn) => {
            "each player can't draw more than one card each turn".into()
        }
        StaticEffect::Rule(RuleMod::LandsTappedForTwoMakeOneColorless) => {
            "if a land is tapped for two or more mana, it produces {c} instead of any other type and amount".into()
        }
        StaticEffect::Rule(RuleMod::CostMorePerOtherSpellThisTurn) => {
            "each spell a player casts costs {1} more to cast for each other spell that player has cast this turn".into()
        }
        StaticEffect::SetBasePt {
            power: crate::ir::BasePt::CountLinked(name),
            toughness: crate::ir::BasePt::CountLinked(_),
            ..
        } if name == "exiled" => "~'s power and toughness are each equal to the number of cards exiled with it".into(),
        StaticEffect::SetBasePt {
            power: crate::ir::BasePt::TotalPowerOfLinked(_),
            toughness: crate::ir::BasePt::TotalPowerOfLinked(_),
            ..
        } => "~'s power and toughness are each equal to the total power of the exiled cards used to craft it".into(),
        StaticEffect::KeywordsFromLinked { keywords, .. } => match keywords.as_slice() {
            [first, rest @ .., last] => format!(
                "~ has {first} as long as an exiled card used to craft it has {first}. the same is true for {}{}and {last}",
                rest.join(", "),
                if rest.is_empty() { " " } else { ", " }
            ),
            _ => String::new(),
        },
        StaticEffect::Rule(RuleMod::SpellsCastFromExileHaveConvoke) => {
            "spells you cast from exile have convoke".into()
        }
        StaticEffect::Rule(RuleMod::NoncreatureSpellsCastFromExileHaveConvoke) => {
            "noncreature spells you cast from exile have convoke".into()
        }
        StaticEffect::Rule(RuleMod::GraveyardPermanentsCantEnter) => {
            "permanent cards in graveyards can't enter the battlefield".into()
        }
        StaticEffect::Rule(RuleMod::NoNoncreatureFromGraveyardOrExile) => {
            "players can't cast noncreature spells from graveyards or exile".into()
        }
        StaticEffect::Rule(RuleMod::OneNoncreatureSpellEachTurn) => {
            "each player can't cast more than one noncreature spell each turn".into()
        }
        StaticEffect::LandType {
            affected,
            land_type,
            replace,
        } if affected.this && land_type == "chosen" => if *replace {
            "~ is the chosen type".into()
        } else {
            "~ is the chosen type in addition to its other types".into()
        },
        StaticEffect::LandType {
            affected,
            land_type,
            replace: true,
        } if affected.types == ["land"] && affected.not_supertypes == ["basic"] => {
            format!("nonbasic lands are {}s", land_type.to_lowercase())
        }
        StaticEffect::LandType {
            affected,
            land_type,
            replace: true,
        } if affected.types == ["land"] && affected.attached && !affected.this => {
            let t = land_type.to_lowercase();
            format!(
                "enchanted land is {} {t}",
                if t == "island" { "an" } else { "a" }
            )
        }
        StaticEffect::LandType {
            affected,
            land_type,
            replace: false,
        } if *affected
            == ObjectFilter {
                types: vec!["land".into()],
                ..ObjectFilter::default()
            } =>
        {
            let t = land_type.to_lowercase();
            format!(
                "each land is {} {t} in addition to its other land types",
                if t == "island" { "an" } else { "a" }
            )
        }
        StaticEffect::Rule(RuleMod::OpponentsNoncreatureManaValueAtMostLands) => "each opponent can't cast noncreature spells with mana value greater than the number of lands that player controls".into(),
        StaticEffect::PlayerRule {
            who: PlayerRel::You,
            rule: PlayerRuleKind::NoMaximumHandSize,
        } => "you have no maximum hand size".into(),
        StaticEffect::PlayerRule {
            who: PlayerRel::Any,
            rule: PlayerRuleKind::NoMaximumHandSize,
        } => "players have no maximum hand size".into(),
        StaticEffect::PlayerRule {
            who,
            rule: PlayerRuleKind::MaxHandSizeChange(d),
        } if matches!(who, PlayerRel::You | PlayerRel::Opponent) => format!(
            "{} maximum hand size is {} by {}",
            if *who == PlayerRel::You { "your" } else { "each opponent's" },
            if *d < 0 { "reduced" } else { "increased" },
            number_word(d.unsigned_abs())
        ),
        StaticEffect::PlayerRule {
            who: PlayerRel::Any,
            rule: PlayerRuleKind::CantGainLife,
        } => "players can't gain life".into(),
        StaticEffect::PlayerRule {
            who: PlayerRel::Opponent,
            rule: PlayerRuleKind::CantGainLife,
        } => "your opponents can't gain life".into(),
        StaticEffect::PlayerRule {
            who: PlayerRel::Any,
            rule: PlayerRuleKind::CantActivateLoyalty,
        } => "players can't activate planeswalkers' loyalty abilities".into(),
        StaticEffect::CostReduction { spells, amount }
            if *spells
                == ObjectFilter {
                    controller: PlayerRel::You,
                    ..ObjectFilter::default()
                } =>
        {
            format!("spells you cast cost {{{amount}}} less to cast")
        }
        StaticEffect::CostReduction { spells, amount } if *spells == ObjectFilter::default() => {
            format!("spells cost {{{amount}}} less to cast")
        }
        StaticEffect::ActivationCostReduction {
            affected,
            amount,
            by_you: true,
            to_zero: false,
        } if *affected == ObjectFilter::default() => format!(
            "abilities you activate that aren't mana abilities cost {{{amount}}} less to activate. this effect can't reduce the mana in that cost to less than one mana"
        ),
        // Blossoming Tortoise.
        StaticEffect::ActivationCostReduction {
            affected,
            amount,
            by_you: false,
            to_zero: true,
        } if *affected != ObjectFilter::default() => format!(
            "activated abilities of {} cost {{{amount}}} less to activate",
            filter_phrase(affected, true)
        ),
        StaticEffect::PlayerRule {
            who: PlayerRel::You,
            rule: PlayerRuleKind::CastAsThoughFlash,
        } => "you may cast spells as though they had flash".into(),
        StaticEffect::PlayerRule {
            who: PlayerRel::You,
            rule: PlayerRuleKind::CastSorceriesAsThoughFlash,
        } => "you may cast sorcery spells as though they had flash".into(),
        StaticEffect::PlayerRule {
            who: PlayerRel::You,
            rule: PlayerRuleKind::CastNoncreatureAsThoughFlash,
        } => "you may cast noncreature spells as though they had flash".into(),
        StaticEffect::PlayerRule {
            who: PlayerRel::You,
            rule: PlayerRuleKind::PlayLandsFromGraveyard,
        } => "you may play lands from your graveyard".into(),
        StaticEffect::GrantRetrace { affected } => {
            let mut g = affected.clone();
            g.zone = None;
            g.owner = PlayerRel::Any;
            format!("{} in your graveyard have retrace", card_phrase_n(&g, true))
        }
        StaticEffect::GrantProwl { affected, cost } => match (affected.subtypes.as_slice(), cost.as_slice()) {
            ([sub], [CostPart::Mana(m)]) => format!(
                "{} spells you cast have prowl {}",
                sub.to_lowercase(),
                m.to_lowercase()
            ),
            _ => "<prowl>".into(),
        },
        StaticEffect::CostIncrease {
            spells,
            amount,
            from_graveyard_or_exile,
        } => {
            let mut g = spells.clone();
            let rel = g.controller;
            g.controller = PlayerRel::Any;
            let adj = spell_adjectives(&g);
            let sep = if adj.is_empty() { "" } else { " " };
            match rel {
                PlayerRel::Opponent if *from_graveyard_or_exile => format!(
                    "{adj}{sep}spells your opponents cast from graveyards or from exile cost {{{amount}}} more to cast"
                ),
                PlayerRel::Opponent => {
                    format!("{adj}{sep}spells your opponents cast cost {{{amount}}} more to cast")
                }
                PlayerRel::You => {
                    format!("{adj}{sep}spells you cast cost {{{amount}}} more to cast")
                }
                _ => format!("{adj}{sep}spells cost {{{amount}}} more to cast"),
            }
        }
        StaticEffect::CostReduction { spells, amount } if spells.chosen_subtype.is_some() => {
            let mut g = spells.clone();
            g.controller = PlayerRel::Any;
            g.chosen_subtype = None;
            format!(
                "{} spells {}of the chosen type cost {{{amount}}} less to cast",
                spell_adjectives(&g),
                if spells.controller == PlayerRel::You { "you cast " } else { "" }
            )
        }
        StaticEffect::SpellsCantBeCountered { spells } => {
            let mut g = spells.clone();
            g.controller = PlayerRel::Any;
            let adj = spell_adjectives(&g);
            if adj.is_empty() {
                "spells you control can't be countered".to_owned()
            } else {
                format!("{adj} spells you control can't be countered")
            }
        }
        StaticEffect::CostReduction { spells, amount } => {
            let (adj, qualifier) = spell_kinds(spells);
            format!("{adj} spells you cast{qualifier} cost {{{amount}}} less to cast")
        }
        StaticEffect::SkipStep {
            step: StepName::Draw,
            ..
        } => "skip your draw step".into(),
        other => format!("<{other:?}>"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::{normalize_line, parse_line};

    fn round_trip(text: &str, name: &str, spell: bool) {
        let line = normalize_line(text, name);
        let ir = parse_line(&line, spell).unwrap_or_else(|| panic!("parse {line:?}"));
        let r = render_line(&ir);
        assert!(matches(&r, &line), "{line:?}\n rendered {r:?}");
    }

    /// Runs `f` on a thread with a large stack (the parser recurses deeply
    /// in debug builds).
    fn big(f: fn()) {
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(f)
            .expect("spawn")
            .join()
            .expect("test thread");
    }

    #[test]
    fn parsed_lines_round_trip() {
        big(parsed_lines_round_trip_body);
    }

    fn parsed_lines_round_trip_body() {
        round_trip(
            "Lightning Bolt deals 3 damage to any target.",
            "Lightning Bolt",
            true,
        );
        round_trip(
            "Exile target creature. Its controller gains life equal to its power.",
            "Swords to Plowshares",
            true,
        );
        round_trip(
            "Counter target noncreature spell unless its controller pays {2}.",
            "Spell Pierce",
            true,
        );
        round_trip(
            "Destroy target artifact or enchantment. Its controller gains 4 life.",
            "Nature's Claim",
            true,
        );
        round_trip(
            "You draw two cards and lose 2 life.",
            "Night's Whisper",
            true,
        );
        round_trip(
            "Search your library for a card, put it into your hand, then shuffle.",
            "Generic Tutor",
            true,
        );
        round_trip(
            "{T}, Sacrifice this artifact: Add one mana of any color.",
            "Lotus Petal",
            false,
        );
        round_trip(
            "Whenever an opponent casts a noncreature spell, you may draw a card.",
            "X",
            false,
        );
        round_trip("Flying, vigilance", "X", false);
        round_trip("Creatures you control get +1/+1.", "X", false);
    }

    #[test]
    fn a_wrong_number_is_caught() {
        let line = normalize_line(
            "Lightning Bolt deals 3 damage to any target.",
            "Lightning Bolt",
        );
        let Some(LineIr::Spell(t, _)) = parse_line(&line, true) else {
            panic!()
        };
        let wrong = LineIr::Spell(
            t,
            Effect::DealDamage {
                to: Recipient::Target(0),
                amount: Quantity::Fixed(2),
            },
        );
        assert!(!matches(&render_line(&wrong), &line));
    }
}
