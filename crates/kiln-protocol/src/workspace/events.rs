//! Owner-scoped job and provisional original-log notifications.
use super::{Id, Job, JobsPage, Protocol, Retention, U64, artifacts::GameKey};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EventTopic {
    Jobs,
    GameLogs,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EventsSubscribeParams {
    pub topic: EventTopic,
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<GameKey>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EventsUnsubscribeParams {
    pub subscription_id: Id,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SubscriptionSnapshot {
    pub subscription_id: Id,
    pub service_epoch: Id,
    pub topic_sequence: U64,
    pub cursor: String,
    pub snapshot: JobsPage,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Unsubscribed {
    pub subscription_id: Id,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobNotification {
    pub protocol: Protocol,
    pub subscription_id: Id,
    pub service_epoch: Id,
    pub topic_sequence: U64,
    pub resource_revision: U64,
    pub cursor: String,
    pub job: Job,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LiveLogAttempt {
    pub attempt_id: Id,
    pub retention: Retention,
    pub next_decision: U64,
    pub next_event: U64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum LiveLogSnapshotKind {
    #[serde(rename = "game_logs")]
    GameLogs,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LiveLogSnapshot {
    pub kind: LiveLogSnapshotKind,
    pub subscription_id: Id,
    pub service_epoch: Id,
    pub topic_sequence: U64,
    pub game: GameKey,
    pub attempt: Option<LiveLogAttempt>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveLogRowKind {
    Decision,
    Event,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveLogEndStatus {
    Committed,
    Failed,
    Superseded,
    Abandoned,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum LiveLogPayload {
    Began {
        attempt: LiveLogAttempt,
    },
    Row {
        attempt_id: Id,
        category: LiveLogRowKind,
        /// Canonical original JSONL, including LF. Owner-only hidden data.
        jsonl: String,
        committed: bool,
    },
    Ended {
        attempt_id: Id,
        status: LiveLogEndStatus,
        bundle_hash: Option<String>,
        saved_attempt: Option<Id>,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LiveLogNotification {
    pub protocol: Protocol,
    pub subscription_id: Id,
    pub service_epoch: Id,
    pub topic_sequence: U64,
    pub game: GameKey,
    pub payload: LiveLogPayload,
}
