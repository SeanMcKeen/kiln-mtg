//! Building a game in an arbitrary state, for scenario files and tests only
//! (`docs/08 Testing/Scenario File Format.md`).
//!
//! The Decision Model allows direct state setup for tests and scenarios and
//! nowhere else. A built game skips setup and mulligans and begins at the
//! chosen step, performing that step's turn-based actions first.

use std::sync::Arc;

use kiln_types::PlayerId;

use crate::card::{CardPool, DefId};
use crate::engine::{Game, GameRules, Task};
use crate::rng::GameRng;
use crate::state::{Arena, GameObject, ManaPool, Player, PlayerStatus, Step, TurnState, ZoneId};

/// Options for a permanent placed by the builder.
#[derive(Debug, Clone, Default)]
pub struct PermanentOpts {
    pub tapped: bool,
    pub damage: u32,
    /// Came under its controller's control this turn (CR 302.6).
    pub summoning_sick: bool,
    /// Counters already on it (CR 122.1).
    pub counters: Vec<(kiln_cards::ir::CounterKind, u32)>,
}

/// Where a commander starts in a built game.
#[derive(Debug, Clone)]
pub enum CommanderAt {
    /// The command zone (CR 903.6), already cast this many times from it (CR 903.8).
    Command {
        casts: u32,
    },
    Battlefield(PermanentOpts),
    Hand,
    Graveyard,
    Exile,
}

#[derive(Debug, Clone)]
struct SeatSpec {
    life: i64,
    /// Top first.
    library: Vec<DefId>,
    hand: Vec<DefId>,
    graveyard: Vec<DefId>,
    battlefield: Vec<(DefId, PermanentOpts)>,
    commanders: Vec<(DefId, CommanderAt)>,
    in_game: bool,
    /// A speed to start with (CR 702.179b).
    speed: Option<u8>,
}

/// Builds a game state directly. Scenario and test use only.
#[derive(Debug, Clone)]
pub struct GameBuilder {
    pool: Arc<CardPool>,
    rules: GameRules,
    seats: Vec<SeatSpec>,
    turn: u32,
    active: PlayerId,
    step: Step,
    seed: u64,
    pregame: bool,
}

impl GameBuilder {
    pub fn new(pool: Arc<CardPool>, players: usize) -> Self {
        let rules = GameRules::default();
        let seat = SeatSpec {
            life: rules.starting_life,
            library: Vec::new(),
            hand: Vec::new(),
            graveyard: Vec::new(),
            battlefield: Vec::new(),
            commanders: Vec::new(),
            in_game: true,
            speed: None,
        };
        Self {
            pool,
            rules,
            seats: vec![seat; players],
            turn: 3,
            active: PlayerId(0),
            step: Step::PrecombatMain,
            seed: 0,
            pregame: false,
        }
    }

    pub fn rules(mut self, rules: GameRules) -> Self {
        let life = rules.starting_life;
        for s in &mut self.seats {
            s.life = life;
        }
        self.rules = rules;
        self
    }

    pub fn life(mut self, p: PlayerId, life: i64) -> Self {
        self.seats[p.0 as usize].life = life;
        self
    }

    /// Starts `p` with a speed (CR 702.179b; for tests and puzzles).
    pub fn speed(mut self, p: PlayerId, speed: u8) -> Self {
        self.seats[p.0 as usize].speed = Some(speed);
        self
    }

    /// Library contents, top card first.
    pub fn library(mut self, p: PlayerId, cards: Vec<DefId>) -> Self {
        self.seats[p.0 as usize].library = cards;
        self
    }

    pub fn hand(mut self, p: PlayerId, cards: Vec<DefId>) -> Self {
        self.seats[p.0 as usize].hand = cards;
        self
    }

    pub fn graveyard(mut self, p: PlayerId, cards: Vec<DefId>) -> Self {
        self.seats[p.0 as usize].graveyard = cards;
        self
    }

    pub fn permanent(mut self, p: PlayerId, card: DefId, opts: PermanentOpts) -> Self {
        self.seats[p.0 as usize].battlefield.push((card, opts));
        self
    }

    /// A commander of `p` (CR 903.3), starting `at`.
    pub fn commander(mut self, p: PlayerId, card: DefId, at: CommanderAt) -> Self {
        self.seats[p.0 as usize].commanders.push((card, at));
        self
    }

    /// The game starts just after mulligans, with opening-hand actions
    /// (CR 103.6); `starting` plays first.
    pub fn pregame(mut self, starting: PlayerId) -> Self {
        self.pregame = true;
        self.active = starting;
        self.turn = 0;
        self
    }

    /// The game starts at `step` of turn `number`, `active`'s turn.
    pub fn turn(mut self, number: u32, active: PlayerId, step: Step) -> Self {
        self.turn = number.max(1);
        self.active = active;
        self.step = step;
        self
    }

    pub fn seed(mut self, seed: u64) -> Self {
        self.seed = seed;
        self
    }

    /// Builds the game and runs it to the first decision.
    pub fn build(self) -> Game {
        let n = self.seats.len();
        let speeds: Vec<(PlayerId, u8)> = self
            .seats
            .iter()
            .enumerate()
            .filter_map(|(i, s)| Some((PlayerId(u8::try_from(i).ok()?), s.speed?)))
            .collect();
        let mut objects = Arena::default();
        let mut players = Vec::with_capacity(n);
        let mut battlefield = Vec::new();
        let mut counters = Vec::new();
        let mut exile = Vec::new();
        let mut cmd = crate::commander::CommanderState::default();
        let mut next_ts = 0u64;
        for (i, seat) in self.seats.iter().enumerate() {
            let id = PlayerId(u8::try_from(i).unwrap_or(0));
            let mut make = |def: DefId, zone: ZoneId, opts: &PermanentOpts| {
                next_ts += 1;
                objects.alloc(GameObject {
                    def,
                    owner: id,
                    controller: id,
                    zone,
                    tapped: opts.tapped,
                    damage: opts.damage,
                    deathtouch_damage: false,
                    control_since: if opts.summoning_sick { self.turn } else { 0 },
                    timestamp: next_ts,
                })
            };
            // Library vectors keep the top card last.
            let library = self.seats[i]
                .library
                .iter()
                .rev()
                .map(|d| make(*d, ZoneId::Library(id), &PermanentOpts::default()))
                .collect();
            let hand = seat
                .hand
                .iter()
                .map(|d| make(*d, ZoneId::Hand(id), &PermanentOpts::default()))
                .collect();
            let mut graveyard: Vec<_> = seat
                .graveyard
                .iter()
                .map(|d| make(*d, ZoneId::Graveyard(id), &PermanentOpts::default()))
                .collect();
            let mut hand: Vec<_> = hand;
            for (def, at) in &seat.commanders {
                let none = PermanentOpts::default();
                let (zone, opts, casts) = match at {
                    CommanderAt::Command { casts } => (ZoneId::Command, &none, *casts),
                    CommanderAt::Battlefield(o) => (ZoneId::Battlefield, o, 0),
                    CommanderAt::Hand => (ZoneId::Hand(id), &none, 0),
                    CommanderAt::Graveyard => (ZoneId::Graveyard(id), &none, 0),
                    CommanderAt::Exile => (ZoneId::Exile, &none, 0),
                };
                let obj = make(*def, zone, opts);
                match zone {
                    ZoneId::Command => cmd.zone.push(obj),
                    ZoneId::Battlefield => {
                        counters.extend(
                            opts.counters
                                .iter()
                                .filter(|(_, n)| *n > 0)
                                .map(|(k, n)| (obj, *k, *n)),
                        );
                        battlefield.push(obj);
                    }
                    ZoneId::Hand(_) => hand.push(obj),
                    ZoneId::Graveyard(_) => graveyard.push(obj),
                    _ => exile.push(obj),
                }
                cmd.commanders.push(crate::commander::Commander {
                    owner: id,
                    def: *def,
                    object: Some(obj),
                    casts,
                    damage: vec![0; n],
                });
            }
            for (d, opts) in &seat.battlefield {
                let obj = make(*d, ZoneId::Battlefield, opts);
                counters.extend(
                    opts.counters
                        .iter()
                        .filter(|(_, n)| *n > 0)
                        .map(|(k, n)| (obj, *k, *n)),
                );
                battlefield.push(obj);
            }
            // Every player has had a turn already (or is having it), so permanents
            // placed without `summoning_sick` aren't sick (CR 302.6).
            let last_turn = if id == self.active {
                self.turn
            } else {
                self.turn.saturating_sub(1).max(1)
            };
            players.push(Player {
                id,
                life: seat.life,
                poison: 0,
                pool: ManaPool::default(),
                library,
                hand,
                graveyard,
                lands_played: 0,
                status: if seat.in_game {
                    PlayerStatus::Playing
                } else {
                    PlayerStatus::Lost(crate::state::LossReason::Conceded)
                },
                drew_from_empty: false,
                mulligans: 0,
                kept: true,
                last_turn,
                // Turns so far ran in seat order, ending with the active
                // player's current turn.
                turns_taken: {
                    let a = usize::from(self.active.0);
                    let t = usize::try_from(self.turn).unwrap_or(0);
                    let taken = (1..=t)
                        .filter(|k| (a + n * t - (t - k)) % n.max(1) == i)
                        .count();
                    u32::try_from(taken).unwrap_or(u32::MAX)
                },
            });
        }
        let mut game = Game {
            pool: self.pool,
            rules: self.rules,
            players,
            objects,
            battlefield,
            stack: Vec::new(),
            exile,
            turn: TurnState {
                number: self.turn,
                active: self.active,
                step: self.step,
                priority: None,
                passes: 0,
                extra_cleanup: false,
            },
            starting_player: PlayerId(0),
            combat: None,
            rng: GameRng::new(self.seed),
            tasks: vec![Task::BeginStep],
            pending: None,
            next_decision: 0,
            result: None,
            events: Arc::new(Vec::new()),
            event_base: 0,
            event_archive: None,
            event_count: 0,
            temporal: crate::temporal::TemporalCapture::default(),
            effects: Vec::new(),
            timestamp: next_ts,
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
            counters,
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
            cmd,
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
        if self.pregame {
            game.turn.number = 0;
            game.turn.step = Step::Untap;
            game.starting_player = self.active;
            for p in &mut game.players {
                p.last_turn = 0;
                p.turns_taken = 0;
            }
            let order = game.turn_order_from(self.active).into_iter().collect();
            game.tasks = vec![Task::BeginTurn, Task::Pregame { order, next: 0 }];
        }
        if matches!(
            self.step,
            Step::DeclareAttackers
                | Step::DeclareBlockers
                | Step::FirstStrikeDamage
                | Step::CombatDamage
                | Step::EndCombat
        ) {
            // Combat steps need a combat in progress (CR 506).
            game.combat = Some(crate::state::Combat::default());
        }
        for (p, s) in speeds {
            game.set_speed(p, s);
        }
        game.run();
        game
    }
}
