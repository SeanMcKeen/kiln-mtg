//! Shared native IPC boundary; the stdio verification adapter uses these exact operations.
use kiln_client::{Client, ServiceLauncher};
use kiln_protocol::workspace::*;
use serde::Serialize;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
#[derive(Clone)]
struct Selection {
    root: PathBuf,
    generation: u64,
}
#[derive(Clone)]
pub(crate) struct Desktop {
    engine: PathBuf,
    pub(crate) follow: Arc<Mutex<Option<crate::follow::Following>>>,
    pub(crate) selection_epoch: Arc<std::sync::atomic::AtomicU64>,
    pub(crate) follow_generation: Arc<std::sync::atomic::AtomicU64>,
    selection: Arc<Mutex<Option<Selection>>>,
    generation: Arc<std::sync::atomic::AtomicU64>,
}
#[derive(Serialize)]
pub(crate) struct Connected {
    generation: U64,
    workspace: WorkspaceSummary,
    service: ServiceDescriptor,
    hello: HelloResult,
    agent_configuration: serde_json::Value,
}
pub(crate) fn error(code: ErrorCode, message: impl Into<String>) -> WorkspaceError {
    WorkspaceError::new(code, message)
}
fn client_error(cause: kiln_client::Error) -> WorkspaceError {
    match cause {
        kiln_client::Error::Remote(error) => error,
        other => error(ErrorCode::Internal, other.to_string()),
    }
}

impl Desktop {
    pub fn new(engine: PathBuf) -> Self {
        Self {
            engine,
            follow: Arc::new(Mutex::new(None)),
            selection_epoch: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            follow_generation: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            selection: Arc::new(Mutex::new(None)),
            generation: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        }
    }
    pub fn next_generation(&self) -> u64 {
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            + 1
    }
    pub fn open(
        &self,
        generation: u64,
        path: String,
        db_path: Option<String>,
    ) -> Result<Connected, WorkspaceError> {
        if path.trim().is_empty() {
            return Err(error(
                ErrorCode::ValidationFailed,
                "Choose a workspace directory",
            ));
        }
        let mut arguments = Vec::new();
        if let Some(db) = db_path.filter(|value| !value.trim().is_empty()) {
            let db =
                std::fs::canonicalize(db).map_err(|e| error(ErrorCode::NotFound, e.to_string()))?;
            arguments.extend(["--db".into(), db.into_os_string()]);
        }
        let root = PathBuf::from(path);
        let launcher =
            ServiceLauncher::kiln(&self.engine, &root, arguments.clone()).map_err(client_error)?;
        let mut client =
            Client::connect_or_launch(&root, "kiln-desktop", &launcher).map_err(client_error)?;
        let workspace = client.workspace().map_err(client_error)?;
        let selection = Selection {
            root: PathBuf::from(&workspace.canonical_path),
            generation,
        };
        let mut slot = self
            .selection
            .lock()
            .map_err(|_| error(ErrorCode::Internal, "workspace selection lock failed"))?;
        if self.generation.load(std::sync::atomic::Ordering::Acquire) != generation {
            return Err(error(
                ErrorCode::OperationCancelled,
                "Workspace selection superseded",
            ));
        }
        let mut agent_arguments = vec![
            "mcp".to_owned(),
            "serve".to_owned(),
            "--managed".to_owned(),
            "--workdir".to_owned(),
            workspace.canonical_path.clone(),
        ];
        agent_arguments.extend(
            arguments
                .iter()
                .map(|value| value.to_string_lossy().into_owned()),
        );
        let agent_configuration = serde_json::json!({"mcpServers":{"kiln":{"command":std::fs::canonicalize(&self.engine).map_err(|e|error(ErrorCode::NotFound,e.to_string()))?,"args":agent_arguments}}});
        *slot = Some(selection);
        self.selection_epoch
            .store(generation, std::sync::atomic::Ordering::Release);
        self.follow
            .lock()
            .map_err(|_| error(ErrorCode::Internal, "live log lock failed"))?
            .take();
        Ok(Connected {
            generation: U64(generation),
            workspace,
            service: client.descriptor,
            hello: client.hello,
            agent_configuration,
        })
    }
    pub(crate) fn selected(&self, generation: U64) -> Result<PathBuf, WorkspaceError> {
        let selection = self
            .selection
            .lock()
            .map_err(|_| error(ErrorCode::Internal, "workspace selection lock failed"))?
            .clone()
            .ok_or_else(|| error(ErrorCode::NotFound, "Open a workspace first"))?;
        if selection.generation != generation.0 {
            return Err(error(
                ErrorCode::OperationCancelled,
                "Workspace changed; refresh this view",
            ));
        }
        Ok(selection.root)
    }
    pub fn request(
        &self,
        generation: U64,
        request: Request,
    ) -> Result<ResultPayload, WorkspaceError> {
        if matches!(
            request,
            Request::Hello { .. }
                | Request::EventsSubscribe { .. }
                | Request::EventsUnsubscribe { .. }
        ) {
            return Err(error(
                ErrorCode::ValidationFailed,
                "Handshake and notification streams use the native adapter",
            ));
        }
        let selection = self.selected(generation)?;
        let mut client = Client::connect(&selection, "kiln-desktop").map_err(client_error)?;
        client.request(&request).map_err(client_error)
    }
}
