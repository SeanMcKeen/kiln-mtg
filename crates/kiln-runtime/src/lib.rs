//! Shared managed execution, original evidence and durable workspace state.

pub mod artifact_export;
pub mod artifacts;
mod cancel;
pub mod executor;
pub mod input_export;
mod json_hash;
pub mod live_logs;
mod preparation;
pub mod queries;
pub mod registry;
pub mod replays;
mod report_projection;
pub mod reports;
pub mod run_metadata;
pub mod scheduler;
pub mod sessions;
mod sqlite_page;
pub mod storage;
pub mod tools;
pub mod workspace;

pub use registry::{InputSnapshot, JobAction, JobMutation, Registry, SubmitJob};
pub use workspace::Workspace;

use kiln_protocol::workspace::{ErrorCode, Id, WorkspaceError};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Command(#[from] WorkspaceError),
    #[error("workspace I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("workspace registry: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("workspace metadata: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn invalid(message: impl Into<String>) -> Error {
    WorkspaceError::new(ErrorCode::ValidationFailed, message).into()
}

pub(crate) fn new_id() -> Id {
    // UUID v4 cannot be nil (the version/variant bits are set).
    Id::from_uuid(uuid::Uuid::new_v4()).expect("v4 UUID is non-nil")
}
