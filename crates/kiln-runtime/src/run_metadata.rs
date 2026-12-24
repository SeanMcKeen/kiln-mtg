//! Small derived identity projection. It is not job/control state and never
//! authorizes execution, resume, artifact adoption or restore.
use crate::{InputSnapshot, Result, invalid};
use kiln_protocol::workspace::{EngineIdentity, ExecutionProfileView, Id, Job};
use serde::{Deserialize, Serialize};

pub const FORMAT: &str = "kiln-managed-run/1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunMetadata {
    pub format: String,
    pub workspace_id: Id,
    pub run_id: Id,
    pub input_hash: String,
    pub identity: EngineIdentity,
    pub profile: ExecutionProfileView,
    pub submitted_spec_hash: String,
    pub execution_spec_hash: String,
    pub input_authority: String,
}
impl RunMetadata {
    pub(crate) fn from_frozen(
        job: &Job,
        input: &InputSnapshot,
        execution_spec_hash: &str,
    ) -> Result<Self> {
        if job.identity != input.identity || execution_spec_hash.is_empty() {
            return Err(invalid(
                "managed metadata differs from frozen execution identity",
            ));
        }
        Ok(Self {
            format: FORMAT.into(),
            workspace_id: job.workspace_id,
            run_id: job.run_id,
            input_hash: job.input_hash.clone(),
            identity: job.identity.clone(),
            profile: job.profile.clone(),
            submitted_spec_hash: kiln_protocol::validate(input.spec.clone())
                .map_err(|e| invalid(e.to_string()))?
                .hash,
            execution_spec_hash: execution_spec_hash.into(),
            input_authority: "registry_snapshot".into(),
        })
    }
}
