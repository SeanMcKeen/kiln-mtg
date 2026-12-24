//! Managed jobs have their own state machine; RunStatus in legacy artifacts
//! is intentionally unchanged.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Id, U64, WorkspaceError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running,
    PauseRequested,
    Paused,
    Cancelling,
    Cancelled,
    Complete,
    Failed,
    Interrupted,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReportStatus {
    #[default]
    Pending,
    Building,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Retention {
    Detailed,
    Compact,
}

/// API execution is intentionally absent until its budget/recovery adapter
/// exists. The capability surface must not advertise future functionality.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BillingRoute {
    LocalOrExternal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExecutionProfile {
    pub worker_slots: u32,
    pub retention: Retention,
    pub billing_route: BillingRoute,
}

/// Presentation projection accepts additive fields from a newer service;
/// mutation parameters above remain strict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ExecutionProfileView {
    pub worker_slots: u32,
    pub retention: Retention,
    pub billing_route: BillingRoute,
}

impl From<&ExecutionProfile> for ExecutionProfileView {
    fn from(profile: &ExecutionProfile) -> Self {
        Self {
            worker_slots: profile.worker_slots,
            retention: profile.retention,
            billing_route: profile.billing_route,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EngineIdentity {
    pub engine_version: String,
    pub build_hash: String,
    pub card_db_hash: String,
    pub pool_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Job {
    pub run_id: Id,
    pub workspace_id: Id,
    pub name: String,
    pub revision: U64,
    pub state: JobState,
    pub committed_games: U64,
    pub planned_games: U64,
    #[serde(default)]
    pub checkpointed_active_ms: Option<U64>,
    pub report_status: ReportStatus,
    #[serde(default)]
    pub report_error: Option<WorkspaceError>,
    #[serde(default)]
    pub report_cancel_requested: bool,
    pub input_hash: String,
    pub identity: EngineIdentity,
    pub profile: ExecutionProfileView,
    pub reason: Option<String>,
    pub recoverable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobSubmitParams {
    pub idempotency_key: String,
    pub validation_token: String,
    pub input_hash: String,
    pub profile: ExecutionProfile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobGetParams {
    pub run_id: Id,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobMutationParams {
    pub run_id: Id,
    pub expected_revision: U64,
    pub idempotency_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobsListParams {
    #[serde(default)]
    pub states: Vec<JobState>,
    pub cursor: Option<String>,
    pub page_size: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobsPage {
    pub jobs: Vec<Job>,
    pub revision: U64,
    pub next_cursor: Option<String>,
}
