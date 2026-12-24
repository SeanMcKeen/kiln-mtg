//! Separate friend wire envelope. Never decode workspace-owner Requests on LAN.
use super::*;
use zeroize::Zeroize;
pub const FRIEND_WIRE_VERSION: &str = "kiln-friends/1";
pub const FRIEND_WS_PATH: &str = "/kiln-friends";
pub const FRIEND_WS_PROTOCOL: &str = "kiln-friends.v1";
pub const FRIEND_REQUEST_BYTES: usize = 64 * 1024;
pub const FRIEND_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum FriendWireProtocol {
    #[serde(rename = "kiln-friends/1")]
    V1,
}
/// Serialized only for an explicit credential exchange. Never Debug/log a frame.
#[derive(Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(transparent)]
pub struct FriendSecret(#[schemars(length(min = 1, max = 128))] String);
impl FriendSecret {
    pub fn new(secret: String) -> Result<Self, WorkspaceError> {
        if secret.is_empty() || secret.len() > 128 || !secret.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(WorkspaceError::new(
                ErrorCode::ValidationFailed,
                "invalid friend credential encoding",
            ));
        }
        Ok(Self(secret))
    }
    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}
impl std::fmt::Debug for FriendSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FriendSecret([REDACTED])")
    }
}
impl Drop for FriendSecret {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}
impl<'de> Deserialize<'de> for FriendSecret {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::new(String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FriendJoinParams {
    pub invitation: FriendSecret,
    pub reconnect: FriendSecret,
    pub identity: EngineIdentity,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FriendReconnectParams {
    pub reconnect: FriendSecret,
    pub identity: EngineIdentity,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FriendEmptyParams {}
macro_rules! wire_requests {($( $variant:ident => ($method:literal,$params:ty)),+$(,)?)=>{
    #[derive(Clone,PartialEq,Eq,Serialize,Deserialize,JsonSchema)]
    #[serde(tag="method",deny_unknown_fields)]
    pub enum FriendWireRequest {$(#[serde(rename=$method)]$variant{protocol:FriendWireProtocol,request_id:String,seq:U64,params:$params}),+}
    impl FriendWireRequest {
        pub fn request_id(&self)->&str{match self{$(Self::$variant{request_id,..}=>request_id),+}}
        pub fn seq(&self)->U64{match self{$(Self::$variant{seq,..}=>*seq),+}}
    }
}}
wire_requests! {
    Hello=>("hello",FriendEmptyParams),
    Join=>("join",FriendJoinParams), Reconnect=>("reconnect",FriendReconnectParams),
    Lobby=>("sessions.lobby",FriendViewParams), View=>("sessions.view",FriendViewParams),
    Options=>("sessions.options",FriendOptionsParams), Logs=>("sessions.logs",FriendLogsParams),
    Ready=>("sessions.ready",FriendReadyParams), Mutate=>("sessions.mutate",FriendMutationParams),
    Heartbeat=>("heartbeat",FriendEmptyParams)
}
impl std::fmt::Debug for FriendWireRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FriendWireRequest([REDACTED])")
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FriendWireHello {
    pub session_id: Id,
    pub identity: EngineIdentity,
    pub root_sha256: String,
    pub request_bytes: U64,
    pub response_bytes: U64,
    pub heartbeat_seconds: u32,
    pub lease_seconds: u32,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FriendWireResult {
    Hello {
        hello: FriendWireHello,
    },
    Joined {
        viewer: FriendViewer,
        lobby: FriendLobbyView,
    },
    Lobby {
        lobby: FriendLobbyView,
    },
    View {
        view: Box<FriendView>,
    },
    Options {
        options: FriendOptions,
    },
    Logs {
        logs: FriendLogsPage,
    },
    Mutation {
        receipt: FriendMutationReceipt,
    },
    Heartbeat {},
}
impl std::fmt::Debug for FriendWireResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FriendWireResult([REDACTED])")
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum FriendWireResponse {
    Success {
        protocol: FriendWireProtocol,
        request_id: String,
        seq: U64,
        result: FriendWireResult,
    },
    Error {
        protocol: FriendWireProtocol,
        request_id: String,
        seq: U64,
        error: WorkspaceError,
    },
}
impl std::fmt::Debug for FriendWireResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FriendWireResponse([REDACTED])")
    }
}
impl FriendWireResponse {
    pub fn request_id(&self) -> &str {
        match self {
            Self::Success { request_id, .. } | Self::Error { request_id, .. } => request_id,
        }
    }
    pub fn seq(&self) -> U64 {
        match self {
            Self::Success { seq, .. } | Self::Error { seq, .. } => *seq,
        }
    }
}
pub fn decode_friend_request(bytes: &[u8]) -> Result<FriendWireRequest, WorkspaceError> {
    if bytes.len() > FRIEND_REQUEST_BYTES {
        return Err(WorkspaceError::new(
            ErrorCode::ResourceLimit,
            "friend request exceeds message limit",
        ));
    }
    let request: FriendWireRequest = serde_json::from_slice(bytes)
        .map_err(|_| WorkspaceError::new(ErrorCode::ValidationFailed, "invalid friend request"))?;
    if request.request_id().is_empty()
        || request.request_id().len() > 128
        || !request.request_id().bytes().all(|b| b.is_ascii_graphic())
        || request.seq().0 == 0
    {
        return Err(WorkspaceError::new(
            ErrorCode::ValidationFailed,
            "invalid friend frame identity",
        ));
    }
    Ok(request)
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FriendListenParams {
    pub session_id: Id,
    pub bind_address: String,
    pub expected_session_revision: U64,
    pub idempotency_key: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FriendListenStopParams {
    pub session_id: Id,
    pub hosting_id: Id,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FriendHostingInfo {
    pub hosting_id: Id,
    pub session_id: Id,
    pub address: String,
    pub root_certificate: Vec<u8>,
    pub root_sha256: String,
    /// Initial transport slice: no private keys are saved to workspace files.
    pub ephemeral_identity: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum FriendHostStatusKind {
    #[serde(rename = "friend_host_status")]
    FriendHostStatus,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FriendHostStatus {
    pub kind: FriendHostStatusKind,
    pub session_id: Id,
    pub hosting: Option<FriendHostingInfo>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "role", rename_all = "snake_case", deny_unknown_fields)]
pub enum FriendInviteRole {
    Seat { seat: u32, assignment_revision: U64 },
    Spectator {},
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FriendInviteParams {
    pub session_id: Id,
    pub viewer: FriendInviteRole,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FriendInvitationInfo {
    pub invitation_id: Id,
    pub session_id: Id,
    pub viewer: FriendViewer,
    pub expires_at_unix: U64,
    pub secret: FriendSecret,
}
