//! Owner-only game-bundle metadata. Engine events/replay setup are private
//! artifacts, not authorized player/spectator presentation DTOs.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{EngineIdentity, Id, Retention, U64};
use crate::Outcome;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum BundleFormat {
    #[serde(rename = "kiln-game-bundle/1")]
    V1,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GameKey {
    pub run_id: Id,
    pub config_id: Id,
    pub game_index: U64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    Setup,
    EngineRejectedChoice,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExecutionFailure {
    pub kind: FailureKind,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileDigest {
    pub bytes: U64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BundleManifest {
    pub format: BundleFormat,
    pub workspace_id: Id,
    pub key: GameKey,
    pub attempt_id: Id,
    pub config_name: String,
    pub identity: EngineIdentity,
    pub input_hash: String,
    pub retention: Retention,
    pub outcome: Outcome,
    pub failure: Option<ExecutionFailure>,
    pub choices: U64,
    pub event_count: U64,
    pub files: BTreeMap<String, FileDigest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EventSegment {
    pub file: String,
    pub first_seq: U64,
    pub rows: u32,
    pub first_turn: u32,
    pub last_turn: u32,
    /// Byte offsets of individual rows in this independently decoded frame.
    pub decoded_offsets: Vec<u32>,
    pub decoded_bytes: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EventIndex {
    pub format: String,
    pub segments: Vec<EventSegment>,
}

/// Shared canonical identity; independent of engine, storage and UI.
pub fn configuration_id(run_id: Id, label: &str) -> Id {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    digest.update(b"kiln-config/1\0");
    digest.update(run_id.to_string().as_bytes());
    digest.update(b"\0");
    digest.update(label.as_bytes());
    let hash = digest.finalize();
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x80; // UUID v8, application-defined SHA-256 identity.
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Id::from_uuid(uuid::Uuid::from_bytes(bytes)).expect("versioned UUID is non-nil")
}
