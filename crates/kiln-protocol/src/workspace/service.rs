//! Local service discovery and asynchronous spec preparation. No OS handles
//! or engine types cross this boundary.
use super::{EngineIdentity, ExecutionProfile, Id, Protocol, U64, WorkspaceError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ServiceDescriptor {
    pub format: String,
    pub protocol: Protocol,
    pub workspace_id: Id,
    pub service_epoch: Id,
    pub service_build: String,
    pub endpoint: String,
    pub pid: u32,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SpecValidateParams {
    pub spec_text: String,
    pub source_directory: String,
    pub profile: ExecutionProfile,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SpecValidationResult {
    pub validation_token: String,
    pub input_hash: String,
    pub submitted_spec_hash: String,
    pub execution_spec_hash: String,
    pub identity: EngineIdentity,
    pub profile: ExecutionProfile,
    pub warnings: Vec<String>,
    pub expires_at_unix: U64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OperationStatus {
    Running,
    Complete,
    Failed,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ValidationOperation {
    pub operation_id: Id,
    pub status: OperationStatus,
    pub validation: Option<SpecValidationResult>,
    pub error: Option<WorkspaceError>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OperationGetParams {
    pub operation_id: Id,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum OperationCancelKind {
    #[serde(rename = "cancel_request")]
    CancelRequest,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OperationCancelResult {
    pub kind: OperationCancelKind,
    pub operation_id: Id,
    pub status: OperationStatus,
    /// The worker remains running until it observes the request and exits.
    pub cancel_requested: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ServiceStopParams {
    pub service_epoch: Id,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ServiceStopResult {
    pub service_epoch: Id,
    pub stopping: bool,
}
