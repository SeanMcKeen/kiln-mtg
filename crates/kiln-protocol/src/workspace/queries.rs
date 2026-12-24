//! Exact owner analysis projections. No raw Replay/Event/GameRecord payloads
//! or seat-scoped views are included in this initial query capability.
use super::{Id, U64, artifacts::GameKey};
use crate::Outcome;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AnalysisViewer {
    WorkspaceOwner,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GameGetParams {
    pub game: GameKey,
    pub viewer: AnalysisViewer,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GamesListParams {
    pub run_id: Id,
    pub viewer: AnalysisViewer,
    pub config_id: Option<Id>,
    #[serde(default)]
    pub outcomes: Vec<Outcome>,
    pub winner_deck: Option<String>,
    pub participant_deck: Option<String>,
    /// One-based seat occupied by participant_deck, or any deck if omitted.
    pub participant_seat: Option<u32>,
    pub min_turn: Option<u32>,
    pub max_turn: Option<u32>,
    pub winner_own_turn: Option<u32>,
    pub cursor: Option<String>,
    pub page_size: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GameRowView {
    pub key: GameKey,
    pub config_name: String,
    pub seed: U64,
    pub seats: Vec<String>,
    pub outcome: Outcome,
    pub winner: Option<u32>,
    pub winner_deck: Option<String>,
    pub win_type: Option<String>,
    pub turns: u32,
    pub decisions: U64,
    pub mulligans: Vec<u32>,
    pub capped: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GamesPage {
    pub run_id: Id,
    pub indexed_games: Option<U64>,
    pub run_committed_games: Option<U64>,
    pub index_complete: Option<bool>,
    pub viewer: AnalysisViewer,
    pub revision: U64,
    pub total: U64,
    pub rows: Vec<GameRowView>,
    pub next_cursor: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LogCategory {
    Engine,
    Decision,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LogsPageParams {
    pub game: GameKey,
    pub viewer: AnalysisViewer,
    pub category: Option<LogCategory>,
    pub kind: Option<String>,
    /// Exact recorded step name. Absent on older clients and when unfiltered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    pub search: Option<String>,
    pub min_turn: Option<u32>,
    pub max_turn: Option<u32>,
    pub cursor: Option<String>,
    pub page_size: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LogRowView {
    pub row_id: String,
    pub seq: U64,
    pub turn: u32,
    pub step: String,
    pub category: LogCategory,
    pub kind: String,
    pub text: String,
    pub rule_refs: Vec<String>,
    pub decision_offset: U64,
    pub committed: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EventAvailability {
    Stored,
    NotStored,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LogsPage {
    pub game: GameKey,
    pub viewer: AnalysisViewer,
    pub commit_hash: String,
    pub events: EventAvailability,
    pub total: U64,
    pub rows: Vec<LogRowView>,
    pub next_cursor: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IndexEnsureParams {
    pub run_id: Id,
    #[serde(default)]
    pub retry: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IndexState {
    Building,
    Ready,
    Failed,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct IndexStatus {
    pub run_id: Id,
    pub index_state: IndexState,
    pub indexed_games: U64,
    pub committed_games: U64,
    pub message: Option<String>,
}
