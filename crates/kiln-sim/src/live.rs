//! Live play (`docs/14 Players & Policies/C - LLM Live Decisions.md`, M10
//! plan L4): a game in which one seat's key decisions come from outside (an
//! MCP client, the LLM adapter's tests), one at a time. The other seats play
//! their spec policies; the caller's trivial decisions (payments, a lone
//! pass) go to greedy unless they ask for all.
//!
//! Speed for agents (every question is a model round trip): `Ask::Lean`
//! skips empty-stack priority stops that rarely matter, standing `rules`
//! answer matching decisions for the rest of a step or turn, and compact
//! payloads send each card's text once.

use std::collections::BTreeMap;
use std::sync::Arc;

use kiln_engine::rng::splitmix64;
use kiln_engine::{DecisionKind, Game, GameResult, GameSetup, PlayerView, Recorder, Replay, Step};
use kiln_policy::{GreedyPolicy, Policy, is_pilot_decision};
use kiln_types::PlayerId;
use serde_json::{Value, json};

use crate::experiment::Experiment;

/// A card's printed text, for payloads (agents hallucinate card text
/// without it, [[C - LLM Live Decisions]]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardText {
    pub mana_cost: Option<String>,
    pub type_line: String,
    pub oracle_text: String,
}

/// Looks a card's text up by name.
pub type Oracle<'a> = &'a dyn Fn(&str) -> Option<CardText>;

/// Which of the caller's decisions they're asked; the rest go to greedy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Ask {
    /// Every decision a pilot should make ([`is_pilot_decision`]).
    #[default]
    Key,
    /// As `Key`, minus priority with an empty stack and no activated ability
    /// to use, outside your main phases, your declare-attackers step and
    /// opponents' end steps: those pass.
    Lean,
    /// Every decision with more than one option.
    All,
}

impl Ask {
    pub fn parse(s: Option<&str>) -> Result<Self, String> {
        match s {
            None | Some("key") => Ok(Self::Key),
            Some("lean") => Ok(Self::Lean),
            Some("all") => Ok(Self::All),
            Some(other) => Err(format!("ask must be key, lean or all, not {other:?}")),
        }
    }
}

/// How long standing rules last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Until {
    /// The current step.
    Step,
    /// The current turn.
    #[default]
    Turn,
    /// Until your next turn begins.
    MyTurn,
}

impl Until {
    pub fn parse(s: Option<&str>) -> Result<Self, String> {
        match s {
            None | Some("turn") => Ok(Self::Turn),
            Some("step") => Ok(Self::Step),
            Some("my_turn") => Ok(Self::MyTurn),
            Some(other) => Err(format!(
                "until must be step, turn or my_turn, not {other:?}"
            )),
        }
    }
}

/// Whether option label `label` matches rule `rule`: exact, or `*` wildcards
/// (`* attacks P3`, `Yes`, `Cast *`).
pub fn rule_matches(rule: &str, label: &str) -> bool {
    let parts: Vec<&str> = rule.split('*').collect();
    if parts.len() == 1 {
        return rule == label;
    }
    let mut rest = label;
    for (i, part) in parts.iter().enumerate() {
        if i == 0 {
            match rest.strip_prefix(part) {
                Some(r) => rest = r,
                None => return false,
            }
        } else if i == parts.len() - 1 {
            return rest.ends_with(part);
        } else {
            match rest.find(part) {
                Some(at) => rest = &rest[at + part.len()..],
                None => return false,
            }
        }
    }
    true
}

/// A game with one seat played from outside.
pub struct LiveGame {
    game: Game,
    setup: GameSetup,
    decks: Vec<String>,
    me: PlayerId,
    policies: Vec<Box<dyn Policy>>,
    fallback: GreedyPolicy,
    ask: Ask,
    recorder: Recorder,
    /// Events already shown to the caller.
    shown: usize,
    /// Decisions the caller answered.
    pub answered: u32,
    /// Standing rules (option-label patterns) and when they were set.
    rules: Vec<String>,
    until: Until,
    rules_from: (u32, Step),
    /// Decisions answered by standing rules, and passes `Ask::Lean` made.
    pub by_rule: u32,
    pub lean_passes: u32,
    /// Compact payloads: each card's text once, the board as one line per player.
    pub compact: bool,
    /// Cards whose text a compact payload already sent.
    texts_sent: std::collections::BTreeSet<String>,
}

impl std::fmt::Debug for LiveGame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveGame")
            .field("decks", &self.decks)
            .field("me", &self.me)
            .finish_non_exhaustive()
    }
}

fn seat(p: usize) -> PlayerId {
    PlayerId(u8::try_from(p).unwrap_or(u8::MAX))
}

impl LiveGame {
    /// Deals game `index` of `exp` (its seating and seed), with deck `deck`'s
    /// seat played from outside, and plays up to that seat's first question.
    pub fn start(exp: &Experiment, deck: &str, index: u64, ask: Ask) -> Result<Self, String> {
        let config = exp
            .configs()
            .first()
            .ok_or_else(|| "the spec has no configuration".to_owned())?;
        let (mut setup, seats) = exp.setup(config, index);
        setup.rules.log_events = true;
        let decks: Vec<String> = seats.iter().map(|d| exp.deck_id(*d).to_owned()).collect();
        let me = decks
            .iter()
            .position(|d| d == deck)
            .ok_or_else(|| format!("no deck {deck:?} in this pod; decks: {}", decks.join(", ")))?;
        let game = Game::new(Arc::clone(exp.pool()), &setup).map_err(|e| e.to_string())?;
        let mut policies = exp.policies(&seats);
        for (i, p) in policies.iter_mut().enumerate() {
            p.begin_game(seat(i), splitmix64(setup.seed ^ (i as u64 + 1)));
        }
        let mut live = Self {
            game,
            setup,
            decks,
            me: seat(me),
            policies,
            fallback: GreedyPolicy::piloting(),
            ask,
            recorder: Recorder::new(),
            shown: 0,
            answered: 0,
            rules: Vec::new(),
            until: Until::Turn,
            rules_from: (0, Step::Untap),
            by_rule: 0,
            lean_passes: 0,
            compact: false,
            texts_sent: std::collections::BTreeSet::new(),
        };
        live.fallback.begin_game(live.me, 0);
        live.advance()?;
        Ok(live)
    }

    pub fn game(&self) -> &Game {
        &self.game
    }

    pub fn me(&self) -> PlayerId {
        self.me
    }

    /// Whether the caller has a decision to make.
    pub fn waiting(&self) -> bool {
        self.game
            .pending()
            .is_some_and(|d| self.game.decider_for(d.player) == self.me)
    }

    /// Plays every decision that isn't the caller's to make.
    fn advance(&mut self) -> Result<(), String> {
        let mut steps = 0u32;
        while let Some(d) = self.game.pending().cloned() {
            steps += 1;
            if steps > 500_000 {
                return Err("the game ran 500,000 decisions without asking".into());
            }
            let decider = self.game.decider_for(d.player);
            let count = d.option_count();
            if decider == self.me && count > 1 {
                if self.ask == Ask::Lean
                    && let Some(pass) = self.lean_pass(&d)
                {
                    self.recorder
                        .apply(&mut self.game, pass)
                        .map_err(|e| e.to_string())?;
                    self.lean_passes += 1;
                    continue;
                }
                if self.ask == Ask::All || is_pilot_decision(&d) {
                    match self.rule_answer(&d) {
                        Some((i, rule)) => {
                            self.recorder
                                .apply(&mut self.game, i)
                                .map_err(|e| e.to_string())?;
                            self.recorder
                                .annotate(format!("{} (rule {rule:?})", self.me));
                            self.by_rule += 1;
                            continue;
                        }
                        None => return Ok(()),
                    }
                }
            }
            let (choice, why) = if count == 1 {
                (0, None)
            } else if decider == self.me {
                (self.fallback.decide(&self.game.view(decider), &d), None)
            } else {
                let p = &mut self.policies[decider.0 as usize];
                let c = p.decide(&self.game.view(decider), &d);
                (c, p.rationale())
            };
            self.recorder
                .apply(
                    &mut self.game,
                    choice.min(u32::try_from(count - 1).unwrap_or(0)),
                )
                .map_err(|e| e.to_string())?;
            if let Some(w) = why {
                self.recorder.annotate(format!("{decider}: {w}"));
            }
        }
        Ok(())
    }

    /// `Ask::Lean`: the Pass option of a priority decision not worth a
    /// question (empty stack, no activated ability to use, outside your main
    /// phases, your declare-attackers step and opponents' end steps).
    fn lean_pass(&self, d: &kiln_engine::PendingDecision) -> Option<u32> {
        let DecisionKind::Priority { actions } = &d.kind else {
            return None;
        };
        // Activated abilities (Bolas's Citadel, Najeela) keep their stops.
        if !self.game.view(self.me).stack().is_empty()
            || actions
                .iter()
                .any(|a| matches!(a, kiln_engine::Action::Activate { .. }))
        {
            return None;
        }
        let t = self.game.turn();
        let mine = t.active == self.me;
        let keep = (mine
            && matches!(
                t.step,
                Step::PrecombatMain | Step::PostcombatMain | Step::DeclareAttackers
            ))
            || (!mine && t.step == Step::End);
        if keep {
            return None;
        }
        (0..d.option_count())
            .find(|i| self.game.option_label(*i).as_deref() == Some("Pass"))
            .and_then(|i| u32::try_from(i).ok())
    }

    /// Whether the standing rules have expired.
    fn rules_expired(&self) -> bool {
        let t = self.game.turn();
        match self.until {
            Until::Step => (t.number, t.step) != self.rules_from,
            Until::Turn => t.number != self.rules_from.0,
            Until::MyTurn => t.number != self.rules_from.0 && t.active == self.me,
        }
    }

    /// The option a standing rule picks for `d`, if any. Rules answer
    /// routine choices only, so the caller is still asked: while an
    /// opponent's spell or ability is on the stack (a response window), in
    /// their own main phase with an empty stack (sorcery-speed plays), with
    /// mana floating, and for choices an opponent's object triggered.
    fn rule_answer(&mut self, d: &kiln_engine::PendingDecision) -> Option<(u32, String)> {
        if self.rules.is_empty() {
            return None;
        }
        if self.rules_expired() {
            self.rules.clear();
            return None;
        }
        let view = self.game.view(self.me);
        let stack = view.stack();
        let top = stack.last();
        if matches!(d.kind, DecisionKind::Priority { .. }) {
            let t = view.turn();
            let opponent_on_stack = top.is_some_and(|s| s.controller != self.me);
            let my_main = stack.is_empty()
                && t.active == self.me
                && matches!(t.step, Step::PrecombatMain | Step::PostcombatMain);
            let floating = self.game.player_state(self.me).pool.total() > 0;
            if opponent_on_stack || my_main || floating {
                return None;
            }
        } else if top
            .and_then(|s| s.cause)
            .and_then(|c| view.object(c))
            .is_some_and(|o| o.controller != self.me)
        {
            return None;
        }
        let labels: Vec<String> = (0..d.option_count())
            .map(|i| self.game.option_label(i).unwrap_or_default())
            .collect();
        self.rules.iter().find_map(|r| {
            labels
                .iter()
                .position(|l| rule_matches(r, l))
                .and_then(|i| u32::try_from(i).ok())
                .map(|i| (i, r.clone()))
        })
    }

    /// Sets standing rules (replacing any): option-label patterns tried in
    /// order on each of the caller's later decisions until `until`; the first
    /// that matches an option answers it. Empty clears them.
    pub fn set_rules(&mut self, rules: Vec<String>, until: Until) {
        let t = self.game.turn();
        self.rules = rules.into_iter().filter(|r| !r.trim().is_empty()).collect();
        self.until = until;
        self.rules_from = (t.number, t.step);
    }

    /// Answers the caller's decision with an option number or its exact
    /// label, notes the reason if given, and plays on to the next question.
    pub fn decide(&mut self, option: &str, rationale: Option<&str>) -> Result<(), String> {
        if !self.waiting() {
            return Err("no decision is waiting for you (the game is over)".into());
        }
        let n = self
            .game
            .pending()
            .map_or(0, kiln_engine::PendingDecision::option_count);
        let labels: Vec<String> = (0..n)
            .map(|i| self.game.option_label(i).unwrap_or_default())
            .collect();
        let i = match option.trim().parse::<usize>() {
            Ok(i) if i < n => i,
            Ok(i) => {
                return Err(format!(
                    "option {i} doesn't exist (0–{})",
                    n.saturating_sub(1)
                ));
            }
            Err(_) => labels
                .iter()
                .position(|l| l == option.trim())
                .ok_or_else(|| format!("no option {option:?}; options: {}", labels.join(" | ")))?,
        };
        self.recorder
            .apply(&mut self.game, u32::try_from(i).unwrap_or(0))
            .map_err(|e| e.to_string())?;
        self.answered += 1;
        if let Some(r) = rationale.filter(|r| !r.trim().is_empty()) {
            self.recorder
                .annotate(format!("{} (live): {}", self.me, r.trim()));
        }
        self.advance()
    }

    /// Lets the seat's own spec policy (search, a playbook…) answer the
    /// caller's next `count` decisions (0: the rest of the game), keeping its
    /// reasons in the replay. For handing the routine part of a game back.
    pub fn auto(&mut self, count: u32) -> Result<u32, String> {
        let me = self.me.0 as usize;
        let mut done = 0;
        while self.waiting() && (count == 0 || done < count) {
            let Some(d) = self.game.pending().cloned() else {
                break;
            };
            let p = &mut self.policies[me];
            let c = p.decide(&self.game.view(self.me), &d);
            let why = p.rationale();
            self.recorder
                .apply(
                    &mut self.game,
                    c.min(u32::try_from(d.option_count().saturating_sub(1)).unwrap_or(0)),
                )
                .map_err(|e| e.to_string())?;
            if let Some(w) = why {
                self.recorder.annotate(format!("{} (auto): {w}", self.me));
            }
            done += 1;
            self.advance()?;
        }
        Ok(done)
    }

    /// Why the caller can't take an action now (`Cast <card>`, `Play <land>`,
    /// `Activate <card> ability <n>`, or a card name): the engine's reasons
    /// with CR rules, or that it's available.
    pub fn why_not(&self, what: &str) -> String {
        let Some(action) = self.game.action_for(self.me, what) else {
            return format!(
                "{what}: you have no card or ability by that name in your hand, on the battlefield, in your graveyard, exile or the command zone"
            );
        };
        let reasons = self.game.why_not(self.me, &action);
        if reasons.is_empty() {
            return format!("{what}: available now");
        }
        let r: Vec<String> = reasons
            .iter()
            .map(|e| format!("CR {}: {}", e.cr, e.reason))
            .collect();
        format!("{what}: {}", r.join("; "))
    }

    /// The game so far as an annotated replay.
    pub fn replay(&self) -> Replay {
        self.recorder.clone().finish(&self.game, self.setup.clone())
    }

    /// What the caller sees ([`view_payload`]), and the events since the
    /// last payload.
    pub fn payload(&mut self, oracle: Oracle<'_>, detailed: bool) -> Value {
        let view = self.game.view(self.me);
        let mut v = view_payload(&view, &self.decks, oracle, detailed, self.shown);
        self.shown = view.event_count();
        if self.compact && !detailed {
            compact_payload(&mut v, &mut self.texts_sent);
        }
        if !self.rules.is_empty() && !self.rules_expired() {
            v["rules"] = json!(self.rules);
        }
        v
    }
}

/// A decision payload for the viewer of `view` (M10 plan L4; [[C - LLM Live
/// Decisions]]): the pending decision if it's theirs (kind, rule, options),
/// the board as they see it, what happened since event `since` (at most the
/// last 40), and the text of the cards it names. `detailed` adds graveyards,
/// exile and the text of every visible card. Shared by live play and the LLM
/// adapter.
pub fn view_payload(
    view: &PlayerView<'_>,
    decks: &[String],
    oracle: Oracle<'_>,
    detailed: bool,
    since: usize,
) -> Value {
    let me = view.me();
    let mut named: Vec<String> = Vec::new();
    let name_of = |id: &kiln_types::ObjectId, named: &mut Vec<String>| -> Option<String> {
        let n = view.object(*id)?.name;
        if !named.contains(&n) {
            named.push(n.clone());
        }
        Some(n)
    };
    let decision = view.pending().map(|d| {
        let options: Vec<Value> = (0..d.option_count())
            .map(|i| json!({ "index": i, "label": view.option_label(i).unwrap_or_default() }))
            .collect();
        let mut v = json!({
            "kind": decision_kind_name(&d.kind),
            "cr": d.cr.to_string(),
            "options": options,
        });
        // What a choice made while something resolves is about: "Yes" to
        // Najeela's trigger means something else when an opponent's Warrior
        // attacked.
        if !matches!(d.kind, kiln_engine::DecisionKind::Priority { .. })
            && let Some(top) = view.stack().last()
        {
            v["resolving"] = json!(format!("{} ({})", top.name, top.controller));
            if let Some(o) = top.cause.and_then(|c| view.object(c)) {
                v["because_of"] = json!(format!("{} ({})", o.name, o.controller));
            }
        }
        v
    });
    let mut players = Vec::new();
    for p in 0..view.player_count() {
        let pid = seat(p);
        let pub_ = view.player(pid);
        let battlefield: Vec<Value> = view
            .battlefield()
            .iter()
            .filter_map(|id| view.object(*id).filter(|o| o.controller == pid))
            .map(|o| {
                let _ = name_of(&o.id, &mut named);
                json!({
                    "name": o.name,
                    "tapped": o.tapped,
                    "power": o.power,
                    "toughness": o.toughness,
                    "counters": o.counters.iter().map(|(k, n)| format!("{n} {k:?}")).collect::<Vec<_>>(),
                })
            })
            .collect();
        let mut entry = json!({
            "player": pid.to_string(),
            "deck": decks.get(p).cloned().unwrap_or_default(),
            "you": pid == me,
            "in_game": pub_.in_game,
            "won": matches!(view.result(), Some(GameResult::Win { player, .. }) if *player == pid),
            "life": pub_.life,
            "hand": pub_.hand_count,
            "library": pub_.library_count,
            "battlefield": battlefield,
        });
        if detailed {
            let gy: Vec<String> = view
                .graveyard(pid)
                .iter()
                .filter_map(|id| name_of(id, &mut named))
                .collect();
            entry["graveyard"] = json!(gy);
        }
        players.push(entry);
    }
    let hand: Vec<String> = view
        .hand()
        .iter()
        .filter_map(|id| name_of(id, &mut named))
        .collect();
    // The top card of your library, when you may look at it (Bolas's Citadel).
    let top = view.snapshot().library_top.map(|o| {
        if !named.contains(&o.name) {
            named.push(o.name.clone());
        }
        o.name
    });
    let stack: Vec<Value> = view
        .stack()
        .iter()
        .rev()
        .map(|s| {
            if !named.contains(&s.name) {
                named.push(s.name.clone());
            }
            json!({
                "name": s.name,
                "controller": s.controller.to_string(),
                "ability": s.ability.map(|a| a + 1),
            })
        })
        .collect();
    let total = view.event_count();
    let recent: Vec<String> = view
        .events_since(since.max(total.saturating_sub(100)))
        .iter()
        .filter(|e| {
            !e.text.contains(" adds ")
                && !e.text.ends_with(" taps")
                && !e.text.starts_with("a card moves")
        })
        .map(|e| format!("{} (CR {})", e.text, e.cr))
        .collect();
    // Text for what the decision is about first, then everything named.
    let mut cards = BTreeMap::new();
    if !detailed {
        named.retain(|n| {
            hand.contains(n)
                || top.as_ref() == Some(n)
                || stack.iter().any(|s| s["name"] == n.as_str())
                || decision
                    .as_ref()
                    .is_some_and(|d| d["options"].to_string().contains(n.as_str()))
        });
    }
    for n in &named {
        if let Some(c) = oracle(n) {
            cards.insert(
                n.clone(),
                json!({ "cost": c.mana_cost, "type": c.type_line, "text": c.oracle_text }),
            );
        }
    }
    let t = view.turn();
    json!({
        "turn": t.number,
        "active": t.active.to_string(),
        "step": format!("{:?}", t.step),
        "you": me.to_string(),
        "decision": decision,
        "result": view.result().map(|r| match r {
            GameResult::Win { player, turn } => format!("{player} wins on turn {turn}"),
            GameResult::Draw { turn } => format!("a draw on turn {turn}"),
            GameResult::Aborted { reason, turn } => format!("aborted on turn {turn}: {reason:?}"),
        }),
        "your_hand": hand,
        "your_library_top": top,
        "stack_top_first": stack,
        "players": players,
        "since_last": recent,
        "cards": cards,
        "exile": if detailed {
            json!(view.exile().iter().filter_map(|id| view.object(*id).map(|o| o.name)).collect::<Vec<_>>())
        } else {
            Value::Null
        },
    })
}

/// Shrinks a payload for a caller that keeps the conversation: each card's
/// text only the first time (`cards_sent` remembers), and each player as one
/// line ("P2 kinnan: 31 life, hand 4, library 80 | Kinnan 2/2 (T), Island (T)").
fn compact_payload(v: &mut Value, texts_sent: &mut std::collections::BTreeSet<String>) {
    if let Some(cards) = v.get_mut("cards").and_then(Value::as_object_mut) {
        cards.retain(|name, _| texts_sent.insert(name.clone()));
    }
    if let Some(players) = v.get("players").and_then(Value::as_array) {
        let lines: Vec<String> = players
            .iter()
            .map(|p| {
                let s = |k: &str| p[k].as_str().unwrap_or_default().to_owned();
                let n = |k: &str| p[k].as_i64().unwrap_or_default();
                let mut status = String::new();
                if p["won"].as_bool() == Some(true) {
                    status.push_str(" (won)");
                } else if p["in_game"].as_bool() == Some(false) {
                    status.push_str(" (out)");
                }
                let perms: Vec<String> = p["battlefield"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|o| {
                        let mut t = o["name"].as_str().unwrap_or_default().to_owned();
                        if let (Some(pw), Some(th)) = (o["power"].as_i64(), o["toughness"].as_i64())
                        {
                            t.push_str(&format!(" {pw}/{th}"));
                        }
                        if let Some(c) = o["counters"].as_array().filter(|c| !c.is_empty()) {
                            let c: Vec<&str> = c.iter().filter_map(Value::as_str).collect();
                            t.push_str(&format!(" [{}]", c.join(", ")));
                        }
                        if o["tapped"].as_bool() == Some(true) {
                            t.push_str(" (T)");
                        }
                        t
                    })
                    .collect();
                format!(
                    "{}{} {}{status}: {} life, hand {}, library {} | {}",
                    s("player"),
                    if p["you"].as_bool() == Some(true) {
                        " (you)"
                    } else {
                        ""
                    },
                    s("deck"),
                    n("life"),
                    n("hand"),
                    n("library"),
                    perms.join(", ")
                )
            })
            .collect();
        v["players"] = json!(lines);
    }
    if let Some(d) = v.get_mut("decision").filter(|d| !d.is_null()) {
        // Options as "index: label" strings.
        if let Some(opts) = d["options"].as_array() {
            let o: Vec<String> = opts
                .iter()
                .map(|o| {
                    format!(
                        "{}: {}",
                        o["index"],
                        o["label"].as_str().unwrap_or_default()
                    )
                })
                .collect();
            d["options"] = json!(o);
        }
    }
    if let Some(o) = v.as_object_mut() {
        o.retain(|_, x| !x.is_null() && x != &json!([]) && x != &json!({}));
    }
}

/// The scenario format's name for a decision kind (`priority`, `choose_target`, …).
fn decision_kind_name(k: &kiln_engine::DecisionKind) -> String {
    let s = format!("{k:?}");
    let head = s.split([' ', '{', '(']).next().unwrap_or("");
    let mut out = String::new();
    for (i, c) in head.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Ask, Until, rule_matches};

    #[test]
    fn rules_match_exact_labels_and_wildcards() {
        assert!(rule_matches("Yes", "Yes"));
        assert!(!rule_matches("Yes", "Yes, twice"));
        assert!(rule_matches("* attacks P3", "Warrior Token attacks P3"));
        assert!(!rule_matches("* attacks P3", "Warrior Token attacks P2"));
        assert!(rule_matches("Cast *", "Cast Lightning Bolt"));
        assert!(rule_matches(
            "Najeela* attacks *",
            "Najeela, the Blade-Blossom attacks P4"
        ));
        assert!(!rule_matches("Cast *", "Pass"));
    }

    #[test]
    fn ask_and_until_parse() {
        assert_eq!(Ask::parse(None), Ok(Ask::Key));
        assert_eq!(Ask::parse(Some("lean")), Ok(Ask::Lean));
        assert!(Ask::parse(Some("some")).is_err());
        assert_eq!(Until::parse(Some("my_turn")), Ok(Until::MyTurn));
        assert_eq!(Until::parse(None), Ok(Until::Turn));
    }
}
