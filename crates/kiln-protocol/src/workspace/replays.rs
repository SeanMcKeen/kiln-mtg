//! Owner analysis board snapshots. These are not seat/spectator views.
use super::{AnalysisViewer, I64, Id, OperationStatus, U64, WorkspaceError, artifacts::GameKey};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReplaySeekParams {
    pub game: GameKey,
    pub viewer: AnalysisViewer,
    pub choice_offset: U64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BoardCounter {
    pub kind: String,
    pub count: u32,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BoardObject {
    pub object_ref: String,
    pub name: String,
    pub owner: u32,
    pub controller: u32,
    pub zone: String,
    pub tapped: bool,
    pub damage: u32,
    pub power: Option<i32>,
    pub toughness: Option<i32>,
    pub attacking: Option<u32>,
    pub blocking: Option<String>,
    pub counters: Vec<BoardCounter>,
    pub token: bool,
    pub commander: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BoardPlayer {
    pub seat: u32,
    pub deck: String,
    pub in_game: bool,
    pub life: I64,
    pub poison: u32,
    pub hand_count: U64,
    pub library_count: U64,
    pub mana_pool: [u32; 6],
    pub hand: Vec<BoardObject>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BoardStackEntry {
    pub object_ref: String,
    pub name: String,
    pub controller: u32,
    pub ability: Option<u32>,
    pub targets: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReplaySeekView {
    pub game: GameKey,
    pub viewer: AnalysisViewer,
    pub commit_hash: String,
    pub choice_offset: U64,
    pub total_choices: U64,
    pub boundary_label: String,
    pub state_hash: String,
    pub turn: u32,
    pub step: String,
    pub active_seat: u32,
    pub players: Vec<BoardPlayer>,
    pub battlefield: Vec<BoardObject>,
    pub stack: Vec<BoardStackEntry>,
    pub graveyards: Vec<Vec<BoardObject>>,
    pub exile: Vec<BoardObject>,
    pub command: Vec<BoardObject>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReplayOperationKind {
    ReplaySeek,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReplayOperation {
    pub kind: ReplayOperationKind,
    pub operation_id: Id,
    pub status: OperationStatus,
    pub game: GameKey,
    pub view: Option<ReplaySeekView>,
    pub error: Option<WorkspaceError>,
}
