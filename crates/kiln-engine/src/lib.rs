//! `kiln-engine`: game state, rules procedures, decisions, events, views, replay.
//!
//! The engine is a decision state machine (ADR-0004): [`Game::pending`]
//! exposes the one decision a player must make, with every legal option
//! enumerated, and [`Game::apply`] answers it. Nothing else mutates a game.
//! See `docs/09 Roadmap/Milestones/M2 Core Game Loop.md` for the M2 scope.

mod attach;
pub mod builder;
pub mod card;
mod cast;
mod combat;
mod commander;
mod counters;
pub mod decision;
pub mod decks;
mod describe;
mod determinize;
mod effects;
mod engine;
pub mod escapes;
pub mod events;
mod invariants;
mod layers;
mod loops;
pub mod mana;
mod replacement;
pub mod replay;
pub mod rng;
mod sba;
pub mod state;
mod support;
mod targets;
pub mod triggers;
pub mod view;

pub use builder::{CommanderAt, GameBuilder, PermanentOpts};
pub use card::{
    CardDef, CardPool, Characteristics, DefId, Keywords, ManaAbility, ManaType, Unsupported,
};
pub use cast::Explanation;
pub use commander::{COMMANDER_DAMAGE_LIMIT, Commander};
pub use decision::{
    Action, Choice, ChoiceError, DamageRecipient, DecisionId, DecisionKind, ManaStep, PaymentPlan,
    PendingDecision,
};
pub use describe::DescribedEvent;
pub use engine::{AbortReason, Game, GameResult, GameRules, GameSetup, SetupError};
pub use events::Event;
pub use kiln_cards::ir;
pub use replay::{Divergence, Recorder, Replay};
pub use state::{GameObject, LossReason, Player, PlayerStatus, StackItem, Step, Target, ZoneId};
pub mod history;
pub mod temporal;

pub use view::{PlayerView, PublicPlayer, StackEntry, ViewSnapshot, VisibleObject};
