//! Durable owner-local exports. No arbitrary source paths or remote viewers.
use super::{AnalysisViewer, Id, Job, OperationStatus, U64, WorkspaceError, artifacts::GameKey};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ArtifactSelection {
    Run { run_id: Id },
    Game { game: GameKey },
}
impl ArtifactSelection {
    pub fn run_id(&self) -> Id {
        match self {
            Self::Run { run_id } => *run_id,
            Self::Game { game } => game.run_id,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArtifactExportParams {
    pub selection: ArtifactSelection,
    pub viewer: AnalysisViewer,
    pub expected_revision: U64,
    pub include_inputs: bool,
    pub include_reports: bool,
    pub destination: String,
    pub idempotency_key: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum ArtifactExportKind {
    #[serde(rename = "artifact_export")]
    ArtifactExport,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactExportResult {
    pub manifest: String,
    pub inventory_sha256: String,
    pub inventory_bytes: U64,
    pub files: U64,
    pub bytes: U64,
    pub games: U64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactExportOperation {
    pub kind: ArtifactExportKind,
    pub operation_id: Id,
    pub status: OperationStatus,
    pub selection: ArtifactSelection,
    pub viewer: AnalysisViewer,
    pub destination: String,
    pub include_inputs: bool,
    pub include_reports: bool,
    pub source_job: Job,
    pub files: U64,
    pub bytes: U64,
    pub games: U64,
    pub cancel_requested: bool,
    pub result: Option<ArtifactExportResult>,
    pub error: Option<WorkspaceError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum ArtifactExportFormat {
    #[serde(rename = "kiln-artifact-export/1")]
    V1,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArtifactExportManifest {
    pub format: ArtifactExportFormat,
    pub operation_id: Id,
    pub workspace_id: Id,
    pub viewer: AnalysisViewer,
    pub selection: ArtifactSelection,
    pub source_job: Job,
    pub include_inputs: bool,
    pub include_reports: bool,
    pub result: ArtifactExportResult,
    pub warnings: Vec<String>,
}
