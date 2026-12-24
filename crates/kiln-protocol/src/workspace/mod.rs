//! `kiln-workspace/1`: managed workbench requests and presentation DTOs.
//!
//! This boundary is independent of strict kiln-spec/report/replay v1 files.
//! Wide integers use decimal strings. Requests reject unknown fields;
//! response DTOs accept additive optional fields.

pub mod artifacts;
mod exports;
pub use exports::*;
mod tools;
pub use tools::*;
mod sessions;
pub use sessions::*;
mod friends;
pub use friends::*;
mod friend_transport;
pub use friend_transport::*;
mod events;
mod progress;
mod queries;
mod replays;
mod reports;
pub use events::*;
pub use progress::*;
pub use queries::*;
pub use replays::*;
pub use reports::*;
mod export;
pub mod jobs;
mod scalars;
mod service;
pub use service::*;

pub use export::{schemas, typescript};
pub use jobs::*;
pub use scalars::{I64, Id, U64};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const VERSION: &str = "kiln-workspace/1";
pub const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Protocol {
    #[default]
    #[serde(rename = "kiln-workspace/1")]
    V1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EmptyParams {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HelloParams {
    pub workspace_id: Id,
    pub client_name: String,
    pub client_build: String,
    pub supported_protocols: Vec<String>,
    #[serde(default)]
    pub requested_capabilities: Vec<String>,
}

// Repetition here preserves the flat method/params envelope while allowing
// serde to reject unknown top-level fields without flatten's ambiguity.
macro_rules! requests {
    ($( $variant:ident => ($method:literal, $params:ty) ),+ $(,)?) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
        #[serde(tag = "method", deny_unknown_fields)]
        pub enum Request {
            $(#[serde(rename = $method)]
            $variant { protocol: Protocol, request_id: String, params: $params }),+
        }
        impl Request {
            pub fn request_id(&self) -> &str {
                match self { $(Self::$variant {request_id,..} => request_id),+ }
            }
        }
    };
}

requests! {
    ArtifactsExport => ("artifacts.export", ArtifactExportParams),
    ToolsInspect => ("tools.inspect", ToolParams),
    SessionsTrace => ("sessions.trace", SessionTraceParams),
    SessionsLobbyHost => ("sessions.lobby.host", FriendHostParams),
    SessionsLobbyView => ("sessions.lobby.view", FriendViewParams),
    SessionsHostStart => ("sessions.host.start", FriendListenParams),
    SessionsHostStop => ("sessions.host.stop", FriendListenStopParams),
    SessionsHostStatus => ("sessions.host.status", FriendViewParams),
    SessionsInvite => ("sessions.invite", FriendInviteParams),
    SessionsCreate => ("sessions.create", SessionCreateParams),
    SessionsList => ("sessions.list", SessionsListParams),
    SessionsView => ("sessions.view", SessionViewParams),
    SessionsOptions => ("sessions.options", SessionOptionsParams),
    SessionsMutate => ("sessions.mutate", SessionMutateParams),
    Hello => ("hello", HelloParams),
    ReplaysSeek => ("replays.seek", ReplaySeekParams),
    ChartsQuery => ("charts.query", ChartQueryParams),
    ReportsGet => ("reports.get", ReportGetParams),
    ReportsCards => ("reports.cards", ReportCardsParams),
    ReportsDecks => ("reports.decks", ReportDecksParams),
    ReportsRetry => ("reports.retry", JobMutationParams),
    ReportsCancel => ("reports.cancel", JobMutationParams),
    GamesGet => ("games.get", GameGetParams),
    GamesList => ("games.list", GamesListParams),
    LogsPage => ("logs.page", LogsPageParams),
    IndexesEnsure => ("indexes.ensure", IndexEnsureParams),
    EventsSubscribe => ("events.subscribe", EventsSubscribeParams),
    EventsUnsubscribe => ("events.unsubscribe", EventsUnsubscribeParams),
    SpecsValidate => ("specs.validate", SpecValidateParams),
    OperationsGet => ("operations.get", OperationGetParams),
    OperationsCancel => ("operations.cancel", OperationGetParams),
    ServiceStop => ("service.stop", ServiceStopParams),
    WorkspaceGet => ("workspace.get", EmptyParams),
    JobsSubmit => ("jobs.submit", JobSubmitParams),
    JobsGet => ("jobs.get", JobGetParams),
    JobsProgress => ("jobs.progress", ProgressListParams),
    JobsList => ("jobs.list", JobsListParams),
    JobsPause => ("jobs.pause", JobMutationParams),
    JobsCancel => ("jobs.cancel", JobMutationParams),
    JobsResume => ("jobs.resume", JobMutationParams),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceSummary {
    pub workspace_id: Id,
    pub canonical_path: String,
    pub worker_budget: u32,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HelloResult {
    pub selected_protocol: Protocol,
    pub workspace_id: Id,
    pub service_epoch: Id,
    pub service_build: String,
    pub identity: Option<EngineIdentity>,
    pub capabilities: Vec<String>,
    pub modes: Vec<String>,
    pub formats: Vec<String>,
    pub max_frame_bytes: u32,
    pub max_page_size: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    ValidationFailed,
    NotFound,
    PermissionDenied,
    RevisionConflict,
    StaleDecision,
    IdempotencyConflict,
    WorkspaceBusy,
    ResourceLimit,
    DiskFull,
    ArtifactCorrupt,
    VersionMismatch,
    IncompatibleProtocol,
    CursorExpired,
    ControllerRequired,
    AuthRequired,
    UsageLimit,
    ServiceStartFailed,
    InvalidTransition,
    OperationCancelled,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceError {
    pub code: ErrorCode,
    pub message: String,
    pub retryable: bool,
    pub field_path: Option<String>,
    pub current_revision: Option<U64>,
}

impl std::fmt::Display for WorkspaceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.message.fmt(f)
    }
}

impl std::error::Error for WorkspaceError {}

impl WorkspaceError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            retryable: false,
            field_path: None,
            current_revision: None,
        }
    }
}

/// Wire responses have exactly one result/error. Extra optional response
/// fields are ignored, but the two mutually exclusive outcomes are checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Response<T> {
    Success {
        protocol: Protocol,
        request_id: String,
        result: T,
    },
    Failure {
        protocol: Protocol,
        request_id: String,
        error: WorkspaceError,
    },
}

impl<T: JsonSchema> JsonSchema for Response<T> {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        format!("WorkspaceResponse_{}", T::schema_name()).into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let protocol = generator.subschema_for::<Protocol>();
        let result = generator.subschema_for::<T>();
        let error = generator.subschema_for::<WorkspaceError>();
        schemars::json_schema!({"oneOf": [
            {"type":"object", "properties":{
                "protocol":protocol, "request_id":{"type":"string"}, "result":result
            }, "required":["protocol","request_id","result"], "not":{"required":["error"]}},
            {"type":"object", "properties":{
                "protocol":protocol, "request_id":{"type":"string"}, "error":error
            }, "required":["protocol","request_id","error"], "not":{"required":["result"]}}
        ]})
    }
}

impl<'de, T: serde::de::DeserializeOwned> Deserialize<'de> for Response<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let mut value = serde_json::Value::deserialize(deserializer)?;
        let fields = value
            .as_object_mut()
            .ok_or_else(|| D::Error::custom("expected response object"))?;
        let result = fields.remove("result");
        let error = fields.remove("error");
        let protocol = serde_json::from_value(fields.remove("protocol").unwrap_or_default())
            .map_err(D::Error::custom)?;
        let request_id = serde_json::from_value(fields.remove("request_id").unwrap_or_default())
            .map_err(D::Error::custom)?;
        match (result, error) {
            (Some(result), None) if !result.is_null() => Ok(Self::Success {
                protocol,
                request_id,
                result: serde_json::from_value(result).map_err(D::Error::custom)?,
            }),
            (None, Some(error)) if !error.is_null() => Ok(Self::Failure {
                protocol,
                request_id,
                error: serde_json::from_value(error).map_err(D::Error::custom)?,
            }),
            _ => Err(D::Error::custom(
                "expected exactly one non-null result or error",
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ResultPayload {
    Export(ArtifactExportOperation),
    Tool(ToolResult),
    SessionTrace(SessionTracePage),
    FriendLobby(FriendLobbyView),
    FriendHosting(FriendHostingInfo),
    FriendHostStatus(FriendHostStatus),
    FriendInvitation(FriendInvitationInfo),
    Session(PlaySession),
    Sessions(SessionsPage),
    SessionView(SessionView),
    SessionOptions(SessionOptions),
    Hello(HelloResult),
    Progress(ProgressPage),
    Report(ReportPage),
    ReportCards(CardReportPage),
    ReportDecks(DeckReportPage),
    Chart(ChartView),
    Games(GamesPage),
    Game(GameRowView),
    Logs(LogsPage),
    Index(IndexStatus),
    Subscription(SubscriptionSnapshot),
    LiveLogs(LiveLogSnapshot),
    Unsubscribed(Unsubscribed),
    OperationCancel(OperationCancelResult),
    Replay(ReplayOperation),
    Validation(ValidationOperation),
    Stop(ServiceStopResult),
    Workspace(WorkspaceSummary),
    Job(Job),
    Jobs(JobsPage),
}

/// Decode one bounded frame (without its LF terminator), checking the
/// protocol before interpreting any command. No command is executed here.
pub fn decode_request(bytes: &[u8]) -> Result<Request, WorkspaceError> {
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(WorkspaceError::new(
            ErrorCode::ResourceLimit,
            "workspace frame exceeds 8 MiB",
        ));
    }
    let value: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|e| WorkspaceError::new(ErrorCode::ValidationFailed, e.to_string()))?;
    if value.get("protocol").and_then(|v| v.as_str()) != Some(VERSION) {
        return Err(WorkspaceError::new(
            ErrorCode::IncompatibleProtocol,
            "expected kiln-workspace/1",
        ));
    }
    let request: Request = serde_json::from_value(value)
        .map_err(|e| WorkspaceError::new(ErrorCode::ValidationFailed, e.to_string()))?;
    if request.request_id().is_empty() || request.request_id().len() > 256 {
        return Err(WorkspaceError::new(
            ErrorCode::ValidationFailed,
            "request_id must be 1–256 bytes",
        ));
    }
    if let Request::Hello { params, .. } = &request
        && !params.supported_protocols.iter().any(|p| p == VERSION)
    {
        return Err(WorkspaceError::new(
            ErrorCode::IncompatibleProtocol,
            "no supported workspace protocol",
        ));
    }
    Ok(request)
}

mod guest;
pub use guest::*;
