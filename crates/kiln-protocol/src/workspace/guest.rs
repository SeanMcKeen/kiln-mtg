//! Native desktop guest bridge. Never accepted by the workspace owner or LAN
//! decoder. Profile ids are local references; credentials never appear in replies.
use super::*;
#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum GuestStart {
    Join {
        info: FriendHostingInfo,
        approved_root_sha256: String,
        invitation: FriendSecret,
    },
    Resume {
        profile_id: String,
    },
    RetryPreparation {
        profile_id: String,
        info: FriendHostingInfo,
        approved_root_sha256: String,
        invitation: FriendSecret,
    },
    ReplacePin {
        profile_id: String,
        info: FriendHostingInfo,
        approved_root_sha256: String,
    },
    DiscardUnpublished {
        profile_id: String,
    },
    Forget {
        profile_id: String,
    },
}
impl std::fmt::Debug for GuestStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GuestStart([REDACTED])")
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum GuestCommand {
    Lobby {},
    View {},
    Ready {
        expected_lobby_revision: U64,
        ready: bool,
    },
    Options {
        expected_revision: U64,
        decision_id: U64,
        offset: U64,
        page_size: Option<u32>,
        search: Option<String>,
        number: Option<I64>,
        group: Option<PlayOptionGroup>,
        reference: Option<PlayReferenceId>,
    },
    Logs {
        cursor: Option<String>,
        page_size: Option<u32>,
        search: Option<String>,
    },
    Choose {
        expected_revision: U64,
        decision_id: U64,
        option: U64,
    },
    Concede {
        expected_revision: U64,
    },
    RecoverMove {},
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GuestProfile {
    pub profile_id: String,
    pub session_id: Id,
    pub address: String,
    pub root_sha256: String,
    pub preparing: bool,
    pub staged: bool,
    pub retired: bool,
    pub forgetting: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GuestPhase {
    Disconnected,
    Preparing,
    Connecting,
    Connected,
    Forgetting,
    Failed,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct GuestStatus {
    pub generation: U64,
    pub phase: GuestPhase,
    pub profile: Option<GuestProfile>,
    pub connected: bool,
    pub viewer: Option<FriendViewer>,
    pub lobby: Option<FriendLobbyView>,
    pub last_heartbeat_unix: Option<U64>,
    pub pending_move: bool,
    pub error: Option<WorkspaceError>,
}
