//! Seat-bound friend input foundation. Not workspace-owner methods and not yet
//! a network transport. Role/seat/assignment derive from authenticated membership.
use super::{Id, SessionState, U64};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum FriendInput {
    Choose { decision_id: U64, option: U64 },
    // An empty struct variant rejects extra fields. Serde's internally tagged
    // unit variants can ignore them even with enum-level deny_unknown_fields.
    Concede {},
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FriendMutationParams {
    pub session_id: Id,
    pub expected_revision: U64,
    pub idempotency_key: String,
    pub input: FriendInput,
}
/// No source run, setup hash/seed, policy, deck list or owner journal fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FriendMutationReceipt {
    pub session_id: Id,
    pub revision: U64,
    pub state: SessionState,
    pub choice_offset: U64,
}

/// Read scope is taken from the authenticated connection, never a seat parameter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FriendViewParams {
    pub session_id: Id,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum FriendViewer {
    Seat { seat: u32, assignment_revision: U64 },
    Spectator {},
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FriendTarget {
    Player { seat: u32 },
    Object { object_ref: String },
    Stack { stack_ref: String },
    Unavailable {},
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "zone", rename_all = "snake_case")]
pub enum FriendZone {
    Battlefield {},
    Hand { seat: u32 },
    Graveyard { seat: u32 },
    Exile {},
    Command {},
    Stack {},
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FriendObject {
    pub object_ref: String,
    pub name: String,
    pub owner: u32,
    pub controller: u32,
    pub zone: FriendZone,
    pub tapped: bool,
    pub damage: u32,
    pub power: Option<i32>,
    pub toughness: Option<i32>,
    pub attacking: Option<u32>,
    pub blocking: Option<String>,
    pub attached_to: Option<FriendTarget>,
    pub counters: Vec<super::BoardCounter>,
    pub token: bool,
    pub commander: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FriendPlayer {
    pub seat: u32,
    pub in_game: bool,
    pub life: super::I64,
    pub poison: u32,
    pub hand_count: U64,
    pub library_count: U64,
    pub mana_pool: [u32; 6],
    pub hand: Vec<FriendObject>,
    /// Name only: no hidden library object reference, position or definition ID.
    pub known_library_top: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FriendStackEntry {
    pub stack_ref: String,
    pub name: String,
    pub controller: u32,
    pub ability: Option<u32>,
    pub source: Option<String>,
    pub targets: Vec<FriendTarget>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum FriendOutcome {
    Win { seat: u32, turn: u32 },
    Draw { turn: u32 },
    Aborted { turn: u32, reason: String },
    Abandoned {},
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FriendView {
    pub session_id: Id,
    pub revision: U64,
    pub state: SessionState,
    pub viewer: FriendViewer,
    pub turn: u32,
    pub step: String,
    pub active_seat: u32,
    pub priority_seat: Option<u32>,
    pub waiting_for_seat: Option<u32>,
    pub decision: Option<super::PlayDecision>,
    pub players: Vec<FriendPlayer>,
    pub battlefield: Vec<FriendObject>,
    /// Top first. Occurrence handles are scoped to this exact revision.
    pub stack: Vec<FriendStackEntry>,
    pub graveyards: Vec<Vec<FriendObject>>,
    pub exile: Vec<FriendObject>,
    pub hidden_exile_count: U64,
    pub command: Vec<FriendObject>,
    pub outcome: Option<FriendOutcome>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FriendOptionsParams {
    pub session_id: Id,
    pub expected_revision: U64,
    pub decision_id: U64,
    pub offset: U64,
    pub page_size: Option<u32>,
    pub search: Option<String>,
    pub number: Option<super::I64>,
    pub group: Option<super::PlayOptionGroup>,
    pub reference: Option<super::PlayReferenceId>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FriendOptions {
    pub session_id: Id,
    pub revision: U64,
    pub decision_id: U64,
    pub options: Vec<super::LegalOption>,
    pub next_offset: Option<U64>,
    pub total: U64,
}

/// Viewer and private-history floor come from current membership, never input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FriendLogsParams {
    pub session_id: Id,
    pub cursor: Option<String>,
    pub page_size: Option<u32>,
    pub search: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FriendLogEntry {
    pub event_index: U64,
    pub revision: U64,
    pub choice_offset: U64,
    pub turn: u32,
    pub step: String,
    pub rule: String,
    pub text: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum FriendLogIndexDomain {
    #[serde(rename = "native_emission/1")]
    NativeEmissionV1,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FriendLogsPage {
    pub session_id: Id,
    pub viewer: FriendViewer,
    pub index_domain: FriendLogIndexDomain,
    pub through_revision: U64,
    pub snapshot_end: U64,
    pub entries: Vec<FriendLogEntry>,
    pub next_cursor: Option<String>,
}

/// Host-only command on the local owner service. Never a friend endpoint method.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum FriendHostAction {
    Open {
        remote_seats: Vec<u32>,
    },
    Ready {
        seat: u32,
        assignment_revision: U64,
        ready: bool,
    },
    Start {},
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FriendHostParams {
    pub session_id: Id,
    pub expected_session_revision: U64,
    /// None only for Open; all later commands use the observed lobby revision.
    pub expected_lobby_revision: Option<U64>,
    pub idempotency_key: String,
    pub input: FriendHostAction,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FriendReadyParams {
    pub session_id: Id,
    pub expected_lobby_revision: U64,
    pub ready: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FriendLobbyPhase {
    Lobby,
    Started,
    Ended,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FriendLobbySeat {
    pub seat: u32,
    pub assignment_revision: U64,
    pub controller: super::SeatController,
    pub remote: bool,
    pub connected: bool,
    pub ready: bool,
}
/// Safe for participants: no membership identifiers, credentials or game setup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FriendLobbyView {
    pub session_id: Id,
    pub session_revision: U64,
    pub session_state: SessionState,
    pub lobby_revision: U64,
    pub phase: FriendLobbyPhase,
    pub seats: Vec<FriendLobbySeat>,
    pub waiting_for_seat: Option<u32>,
}
