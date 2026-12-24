//! Operational checkpoints, separate from deterministic simulation statistics.
use super::{AnalysisViewer, Id, Job, JobState, U64};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProgressListParams {
    pub run_id: Id,
    pub viewer: AnalysisViewer,
    pub cursor: Option<String>,
    pub page_size: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum ProgressPageKind {
    #[serde(rename = "run_progress")]
    RunProgress,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProgressSample {
    pub sequence: U64,
    pub revision: U64,
    pub checkpointed_active_ms: U64,
    pub committed_games: U64,
    pub state: JobState,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProgressPage {
    pub kind: ProgressPageKind,
    pub job: Job,
    pub viewer: AnalysisViewer,
    pub through_sequence: U64,
    pub samples: Vec<ProgressSample>,
    pub next_cursor: Option<String>,
    pub warnings: Vec<String>,
}
