//! Local owner play. These commands are never exposed as a remote-seat API.
use super::{BoardObject, BoardPlayer, BoardStackEntry, EngineIdentity, I64, Id, U64};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SeatController {
    Human,
    RustPolicy,
    ExternalAgent,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SeatAssignment {
    pub seat: u32,
    pub controller: SeatController,
    pub revision: U64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Running,
    Paused,
    Complete,
    Abandoned,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlaySession {
    pub session_id: Id,
    pub name: String,
    pub revision: U64,
    pub state: SessionState,
    pub identity: EngineIdentity,
    pub source_run: Id,
    pub setup_hash: String,
    pub choice_offset: U64,
    pub assignments: Vec<SeatAssignment>,
    pub result: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionCreateParams {
    pub run_id: Id,
    pub game_index: U64,
    pub controllers: Vec<SeatController>,
    pub idempotency_key: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionsListParams {
    pub before: Option<U64>,
    pub page_size: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionsPage {
    pub kind: String,
    pub sessions: Vec<PlaySession>,
    pub next_before: Option<U64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionViewParams {
    pub session_id: Id,
    pub seat: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NumberRange {
    pub min: I64,
    pub max: I64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlayDecision {
    pub decision_id: U64,
    pub kind: String,
    pub rule: String,
    pub deciding_seat: u32,
    pub controlling_seat: u32,
    pub option_count: U64,
    pub number_range: Option<NumberRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Box<PlayDecisionContext>>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionView {
    pub kind: String,
    pub session: PlaySession,
    pub viewer_seat: Option<u32>,
    pub turn: u32,
    pub step: String,
    pub active_seat: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority_seat: Option<u32>,
    pub controlling_seat: Option<u32>,
    pub pending_decision_id: Option<U64>,
    pub decision: Option<PlayDecision>,
    pub players: Vec<BoardPlayer>,
    pub battlefield: Vec<BoardObject>,
    pub stack: Vec<BoardStackEntry>,
    pub graveyards: Vec<Vec<BoardObject>>,
    pub exile: Vec<BoardObject>,
    pub command: Vec<BoardObject>,
    pub recent_events: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_log_error: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionOptionsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<PlayOptionGroup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<PlayReferenceId>,
    pub search: Option<String>,
    pub number: Option<I64>,
    pub session_id: Id,
    pub seat: u32,
    pub assignment_revision: U64,
    pub expected_revision: U64,
    pub decision_id: U64,
    pub offset: U64,
    pub page_size: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LegalOption {
    pub index: U64,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<PlayOptionPresentation>,
}

/// Stable presentation categories, never instructions to synthesize an action.
/// New engine decision kinds can use Other and their original indexed label.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PlayOptionGroup {
    Keep,
    Mulligan,
    Pass,
    PlayLand,
    Cast,
    Activate,
    PayMana,
    ManualMana,
    Target,
    NoTarget,
    SelectCard,
    Stop,
    Attack,
    NoAttack,
    Block,
    NoBlock,
    AssignDamage,
    ChooseValue,
    ChooseMode,
    OrderTrigger,
    Replacement,
    Shortcut,
    Accept,
    Decline,
    Cost,
    Other,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PlayReferenceId {
    Object { object_ref: String },
    Player { seat: u32 },
    Stack { stack_ref: String },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlayReference {
    pub id: PlayReferenceId,
    pub label: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlayManaCost {
    pub colored: [u32; 5],
    pub colorless: u32,
    pub generic: u32,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlayManaActivation {
    pub source: Option<PlayReference>,
    /// One-based printed ability number; indices submitted to the engine remain unchanged.
    pub ability: Option<u32>,
    pub kind: String,
    pub contribution: [u32; 6],
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlayPaymentPlan {
    pub activations: Vec<PlayManaActivation>,
    pub spend: [u32; 6],
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlayOptionPresentation {
    pub group: PlayOptionGroup,
    pub source: Option<PlayReference>,
    pub references: Vec<PlayReference>,
    pub payment: Option<PlayPaymentPlan>,
    pub mana: Option<[u32; 6]>,
    pub value: Option<String>,
    pub card_name: Option<String>,
    /// A large payment plan falls back to its full engine label, never a partial summary.
    pub details_omitted: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlayDecisionContext {
    pub prompt: String,
    pub source: Option<PlayReference>,
    pub remaining: Option<u32>,
    pub mulligans_taken: Option<u32>,
    pub hand_count: Option<U64>,
    pub target_slot: Option<u32>,
    pub purpose: Option<String>,
    pub current_target: Option<PlayReference>,
    pub remaining_mana: Option<PlayManaCost>,
    pub groups: Vec<PlayOptionGroup>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionOptions {
    pub kind: String,
    pub session_id: Id,
    pub revision: U64,
    pub decision_id: U64,
    pub options: Vec<LegalOption>,
    pub next_offset: Option<U64>,
    pub total: U64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum SessionAction {
    Choose {
        seat: u32,
        assignment_revision: U64,
        decision_id: U64,
        option: U64,
    },
    Automate {
        seat: u32,
        assignment_revision: U64,
        decision_id: U64,
    },
    Handoff {
        seat: u32,
        assignment_revision: U64,
        controller: SeatController,
    },
    Concede {
        seat: u32,
        assignment_revision: U64,
    },
    Pause,
    Resume,
    End,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionMutateParams {
    pub session_id: Id,
    pub expected_revision: U64,
    pub idempotency_key: String,
    pub input: SessionAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionTraceParams {
    pub session_id: Id,
    pub after_revision: U64,
    pub page_size: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionTraceEntry {
    pub revision: U64,
    pub input: SessionAction,
    pub controller: Option<SeatController>,
    pub label: Option<String>,
    pub rationale: Option<String>,
    pub pre_hash: String,
    pub post_hash: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionTracePage {
    pub kind: String,
    pub session_id: Id,
    pub entries: Vec<SessionTraceEntry>,
    pub next_after: Option<U64>,
}
