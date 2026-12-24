use crate::observers::{Observers, Sink};
use kiln_client::{Error, Result, local};
use kiln_data::CardDb;
use kiln_protocol::workspace::*;
use kiln_runtime::{
    JobAction, JobMutation, Workspace,
    executor::{BUILD_ID, ManagedExecutor, PreparedSubmission, RunControl, installed_identity},
};
use kiln_sim::library::Library;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{BufReader, Write},
    os::unix::{
        fs::{OpenOptionsExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{self, SyncSender},
    },
    time::{Duration, Instant},
};

const CLIENTS: u32 = 32;
const OPERATIONS: usize = 64;
fn id() -> Id {
    Id::from_uuid(uuid::Uuid::new_v4()).expect("v4 UUID")
}
const MAX_ERROR_MESSAGE: usize = 8 * 1024;
fn error_message(message: &str) -> String {
    if message.len() <= MAX_ERROR_MESSAGE {
        return message.to_owned();
    }
    let suffix = "… [message truncated]";
    let mut end = MAX_ERROR_MESSAGE - suffix.len();
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    let mut text = String::with_capacity(MAX_ERROR_MESSAGE);
    text.push_str(&message[..end]);
    text.push_str(suffix);
    text
}
fn bounded_error(mut error: WorkspaceError) -> WorkspaceError {
    if error.message.len() > MAX_ERROR_MESSAGE {
        error.message = error_message(&error.message);
    }
    error
}
fn command(code: ErrorCode, message: &str) -> WorkspaceError {
    WorkspaceError::new(code, error_message(message))
}
pub(crate) fn runtime_error(error: kiln_runtime::Error) -> WorkspaceError {
    match error {
        kiln_runtime::Error::Command(e) => bounded_error(e),
        kiln_runtime::Error::Database(rusqlite::Error::SqliteFailure(error, _))
            if matches!(
                error.code,
                rusqlite::ErrorCode::DatabaseBusy
                    | rusqlite::ErrorCode::DatabaseLocked
                    | rusqlite::ErrorCode::OperationInterrupted
            ) =>
        {
            let mut error = command(
                ErrorCode::ResourceLimit,
                "query/storage deadline or lock limit reached; retry or narrow filters",
            );
            error.retryable = true;
            error
        }
        kiln_runtime::Error::Database(rusqlite::Error::SqliteFailure(error, _))
            if matches!(
                error.code,
                rusqlite::ErrorCode::DiskFull | rusqlite::ErrorCode::OutOfMemory
            ) =>
        {
            command(
                ErrorCode::ResourceLimit,
                "workspace query/storage exhausted disk or memory; free resources or narrow the query",
            )
        }
        other => {
            eprintln!("kiln service: {other}");
            command(
                ErrorCode::Internal,
                "workspace operation failed; see service diagnostics",
            )
        }
    }
}
/// No native/journal work may precede this guard. An interactive call cannot
/// hold the play actor indefinitely behind a bulk run's FIFO CPU reservation.
pub(crate) fn admit_play(
    budget: &kiln_runtime::scheduler::WorkerBudget,
    stopping: bool,
) -> std::result::Result<kiln_runtime::scheduler::WorkerLease<'_>, WorkspaceError> {
    if stopping {
        return Err(command(
            ErrorCode::OperationCancelled,
            "service is draining",
        ));
    }
    budget
        .try_acquire(1)
        .map_err(runtime_error)?
        .ok_or_else(|| {
            let mut error = command(
                ErrorCode::ResourceLimit,
                "play worker capacity is busy; retry the same request key",
            );
            error.retryable = true;
            error
        })
}
pub(crate) struct Call {
    request: Request,
    sink: Arc<Sink>,
    reply: SyncSender<std::result::Result<ResultPayload, WorkspaceError>>,
}
pub(crate) enum PlayRequest {
    Owner(Call),
    Friend(crate::friend_data::Call),
}
pub(crate) struct PlayCall {
    pub(crate) request: PlayRequest,
    _pending: ConnectionCount,
}
impl PlayCall {
    fn owner(call: Call, pending: Arc<AtomicU32>) -> Self {
        Self::new(PlayRequest::Owner(call), pending)
    }
    pub(crate) fn friend(call: crate::friend_data::Call, pending: Arc<AtomicU32>) -> Self {
        Self::new(PlayRequest::Friend(call), pending)
    }
    fn new(request: PlayRequest, pending: Arc<AtomicU32>) -> Self {
        pending.fetch_add(1, Ordering::AcqRel);
        Self {
            request,
            _pending: ConnectionCount(pending),
        }
    }
    fn reject(self, error: WorkspaceError) {
        match self.request {
            PlayRequest::Owner(call) => {
                let _ = call.reply.send(Err(error));
            }
            PlayRequest::Friend(call) => call.reject(error),
        }
    }
}
enum Completion {
    Export(Id, std::result::Result<(), WorkspaceError>),
    JobReporting(Id),
    Report(Id, std::result::Result<(), WorkspaceError>),
    Job(Id, std::result::Result<(), WorkspaceError>),
    IndexNeeded(Id),
    Replay(Id, std::result::Result<Box<ReplaySeekView>, WorkspaceError>),
    Index(Id, std::result::Result<(), WorkspaceError>),
    Validation(
        Id,
        std::result::Result<Box<PreparedSubmission>, WorkspaceError>,
    ),
}
struct Operation {
    view: ValidationOperation,
    created: Instant,
    cancel: Arc<AtomicBool>,
}
struct ReplayRecord {
    view: ReplayOperation,
    created: Instant,
    cancel: Arc<AtomicBool>,
}
struct ConnectionCount(Arc<AtomicU32>);
impl Drop for ConnectionCount {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}
struct EndpointGuard {
    socket: PathBuf,
    descriptor: PathBuf,
    epoch: Id,
}
impl Drop for EndpointGuard {
    fn drop(&mut self) {
        if fs::read(&self.descriptor)
            .ok()
            .and_then(|v| serde_json::from_slice::<ServiceDescriptor>(&v).ok())
            .is_some_and(|d| d.service_epoch == self.epoch)
        {
            let _ = fs::remove_file(&self.descriptor);
        }
        let _ = fs::remove_file(&self.socket);
    }
}
/// Hold one workspace owner and immutable card library until shutdown. The
/// caller runs this independently of all terminal/MCP/desktop connections.
pub fn serve(workspace: Workspace, db: CardDb, library: Library) -> Result<()> {
    let workspace = Arc::new(workspace);
    let db = Arc::new(db);
    let library = Arc::new(library);
    let identity = installed_identity(&db, &library);
    let mut registry = workspace.registry().map_err(runtime_error)?;
    registry
        .recover_interrupted_discard()
        .map_err(runtime_error)?;
    let epoch = id();
    let directory = PathBuf::from(format!("/tmp/kiln-{}", local::owner_uid()));
    match fs::create_dir(&directory) {
        Ok(()) => fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    local::private_metadata(&directory, true)?;
    let digest = format!(
        "{:x}",
        Sha256::digest(workspace.root().as_os_str().as_encoded_bytes())
    );
    let socket = directory.join(format!(
        "{}-{}.sock",
        &digest[..16],
        &epoch.to_string()[..8]
    ));
    let listener = UnixListener::bind(&socket)?;
    let guard = EndpointGuard {
        socket: socket.clone(),
        descriptor: workspace.root().join(".kiln/service.json"),
        epoch,
    };
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let descriptor = ServiceDescriptor {
        format: "kiln-service-discovery/1".into(),
        protocol: Protocol::V1,
        workspace_id: workspace.id(),
        service_epoch: epoch,
        service_build: BUILD_ID.into(),
        endpoint: socket.display().to_string(),
        pid: std::process::id(),
    };
    publish(&guard.descriptor, &descriptor)?;
    eprintln!(
        "kiln service: ready for workspace {} (epoch {epoch})",
        workspace.id()
    );
    let (calls_tx, calls_rx) = mpsc::sync_channel::<Call>(64);
    let (done_tx, done_rx) = mpsc::sync_channel::<Completion>(64);
    let connected = Arc::new(AtomicU32::new(0));
    let mut active: BTreeMap<Id, Arc<RunControl>> = BTreeMap::new();
    let mut finishing: BTreeMap<Id, Arc<RunControl>> = BTreeMap::new();
    let mut reporting: BTreeMap<Id, Arc<AtomicBool>> = BTreeMap::new();
    let mut operations: BTreeMap<Id, Operation> = BTreeMap::new();
    registry.expire_validation_inputs().map_err(runtime_error)?;
    let mut expiry_check = Instant::now();
    let mut preparing = false;
    let mut stopping = false;
    let mut idle = Instant::now();
    let caller = format!("local-owner:{}", local::owner_uid());
    // One actor thread owns all local live Games. The bounded queue cannot
    // stall the dispatcher, simulation completion or independent observers.
    let (play_tx, play_rx) = mpsc::sync_channel::<PlayCall>(32);
    // Reserved typed control path: no CPU lease and no native game operations.
    let (friend_control_client, friend_control_worker) = crate::friend_controls::channel();
    let playing = Arc::new(AtomicU32::new(0));
    let play_stopping = Arc::new(AtomicBool::new(false));
    let (friend_data_client, friend_state) = crate::friend_data::client(
        play_tx.clone(),
        Arc::clone(&playing),
        Arc::clone(&play_stopping),
        friend_control_client,
    );
    let friend_hosts = Arc::new(std::sync::Mutex::new(
        crate::friend_transport::Manager::new(
            friend_data_client.clone(),
            installed_identity(&db, &library),
        ),
    ));
    {
        let hosts = Arc::clone(&friend_hosts);
        let w = Arc::clone(&workspace);
        let d = Arc::clone(&db);
        let l = Arc::clone(&library);
        let stop = Arc::clone(&play_stopping);
        let owner = caller.clone();
        spawn_worker("kiln-play", move || {
            let mut sessions = match kiln_runtime::sessions::Sessions::open(&w, &d, &l) {
                Ok(value) => value,
                Err(e) => {
                    eprintln!("kiln service: play journal: {e}");
                    drop(friend_control_worker);
                    loop {
                        match play_rx.recv_timeout(Duration::from_millis(50)) {
                            Ok(call) => call.reject(command(
                                ErrorCode::Internal,
                                "play journal unavailable; inspect service diagnostics",
                            )),
                            Err(mpsc::RecvTimeoutError::Timeout)
                                if !stop.load(Ordering::Acquire) => {}
                            Err(_) => break,
                        }
                    }
                    return;
                }
            };
            let _friend_actor = friend_state.attach(sessions.friend_activity());
            match sessions.friend_controls() {
                Ok(controls) => {
                    let control_stop = Arc::clone(&stop);
                    if let Err(error) = spawn_worker("kiln-friend-controls", move || {
                        friend_control_worker.run(controls, &control_stop);
                    }) {
                        eprintln!("kiln service: friend control worker unavailable: {error}");
                    }
                }
                Err(error) => {
                    drop(friend_control_worker);
                    eprintln!("kiln service: friend controls unavailable: {error}");
                }
            }
            loop {
                let queued = match play_rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(call) => call,
                    Err(mpsc::RecvTimeoutError::Timeout) if !stop.load(Ordering::Acquire) => {
                        continue;
                    }
                    Err(_) => break,
                };
                let call = match queued.request {
                    PlayRequest::Owner(call) => call,
                    PlayRequest::Friend(call) => {
                        call.process(&mut sessions, &w);
                        continue;
                    }
                };
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let _lease = admit_play(w.workers(), stop.load(Ordering::Acquire))?;
                    match call.request {
                        Request::ToolsInspect { params, .. } => {
                            kiln_runtime::tools::inspect(&w, &d, &l, params)
                                .map(ResultPayload::Tool)
                        }
                        Request::SessionsHostStart { params, .. } => {
                            let prior = hosts
                                .lock()
                                .map_err(|_| {
                                    command(ErrorCode::Internal, "hosting lock unavailable")
                                })?
                                .prior(&params)?;
                            if let Some(prior) = prior {
                                return Ok(ResultPayload::FriendHosting(prior));
                            }
                            let lobby = sessions
                                .friend_lobby(params.session_id)
                                .map_err(runtime_error)?;
                            if lobby.session_revision != params.expected_session_revision {
                                let mut error = command(
                                    ErrorCode::RevisionConflict,
                                    "session changed; refresh before hosting",
                                );
                                error.current_revision = Some(lobby.session_revision);
                                return Err(error);
                            }
                            return hosts
                                .lock()
                                .map_err(|_| {
                                    command(ErrorCode::Internal, "hosting lock unavailable")
                                })?
                                .start(&params)
                                .map(ResultPayload::FriendHosting);
                        }
                        Request::SessionsHostStop { params, .. } => {
                            return hosts
                                .lock()
                                .map_err(|_| {
                                    command(ErrorCode::Internal, "hosting lock unavailable")
                                })?
                                .stop(&params)
                                .map(ResultPayload::FriendHostStatus);
                        }
                        Request::SessionsHostStatus { params, .. } => {
                            return Ok(ResultPayload::FriendHostStatus(
                                hosts
                                    .lock()
                                    .map_err(|_| {
                                        command(ErrorCode::Internal, "hosting lock unavailable")
                                    })?
                                    .status(params.session_id),
                            ));
                        }
                        Request::SessionsInvite { params, .. } => {
                            use kiln_runtime::sessions::friends::FriendRole;
                            sessions
                                .friend_lobby(params.session_id)
                                .map_err(runtime_error)?;
                            let (role, viewer) = match params.viewer {
                                FriendInviteRole::Seat {
                                    seat,
                                    assignment_revision,
                                } => (
                                    FriendRole::Seat {
                                        seat,
                                        assignment_revision,
                                    },
                                    FriendViewer::Seat {
                                        seat,
                                        assignment_revision,
                                    },
                                ),
                                FriendInviteRole::Spectator {} => {
                                    (FriendRole::Spectator, FriendViewer::Spectator {})
                                }
                            };
                            let invite = sessions
                                .invite_friend(params.session_id, role)
                                .map_err(runtime_error)?;
                            return Ok(ResultPayload::FriendInvitation(FriendInvitationInfo {
                                invitation_id: invite.invitation_id,
                                session_id: invite.session_id,
                                viewer,
                                expires_at_unix: invite.expires_at_unix.into(),
                                secret: FriendSecret::new(invite.token.expose_secret())?,
                            }));
                        }
                        Request::SessionsLobbyHost { params, .. } => sessions
                            .host_friend_lobby(&owner, &params)
                            .map(ResultPayload::FriendLobby),
                        Request::SessionsLobbyView { params, .. } => sessions
                            .friend_lobby(params.session_id)
                            .map(ResultPayload::FriendLobby),
                        Request::SessionsTrace { params, .. } => {
                            sessions.trace(&params).map(ResultPayload::SessionTrace)
                        }
                        Request::SessionsCreate { params, .. } => {
                            sessions.create(&owner, &params).map(ResultPayload::Session)
                        }
                        Request::SessionsList { params, .. } => {
                            sessions.list(&params).map(ResultPayload::Sessions)
                        }
                        Request::SessionsView { params, .. } => {
                            sessions.view(&params).map(ResultPayload::SessionView)
                        }
                        Request::SessionsOptions { params, .. } => {
                            sessions.options(&params).map(ResultPayload::SessionOptions)
                        }
                        Request::SessionsMutate { params, .. } => {
                            sessions.mutate(&owner, &params).map(ResultPayload::Session)
                        }
                        _ => return Err(command(ErrorCode::Internal, "invalid play dispatch")),
                    }
                    .map_err(runtime_error)
                }))
                .unwrap_or_else(|_| {
                    sessions.discard_cached();
                    Err(command(
                        ErrorCode::Internal,
                        "play actor failed; retry the same key to recover its journal",
                    ))
                });
                let _ = call.reply.send(result);
            }
        })?;
    }
    let mut observers = Observers::new(workspace.id(), epoch, caller.clone());
    let analysis = kiln_runtime::queries::QueryIndex::open(&workspace).map_err(runtime_error)?;
    let mut indexing: BTreeMap<Id, Arc<AtomicBool>> = BTreeMap::new();
    let mut index_pending: BTreeSet<Id> = BTreeSet::new();
    let mut index_errors: BTreeMap<Id, String> = BTreeMap::new();
    let querying = Arc::new(AtomicU32::new(0));
    // One weak cancellation handle per connection, never one retained handle
    // per query. Closed connections are pruned before further admission.
    let mut query_connections: BTreeMap<Id, Weak<AtomicBool>> = BTreeMap::new();
    let (pool, _) = library.pool();
    let replay_pool = Arc::new(pool);
    let replaying = Arc::new(AtomicU32::new(0));
    let mut replay_operations: BTreeMap<Id, ReplayRecord> = BTreeMap::new();
    let mut exports =
        kiln_runtime::artifact_export::Exports::open(&workspace).map_err(runtime_error)?;
    exports.recover().map_err(runtime_error)?;
    let exporting = Arc::new(AtomicU32::new(0));
    let mut export_cancels: BTreeMap<Id, Arc<AtomicBool>> = BTreeMap::new();
    loop {
        if expiry_check.elapsed() >= Duration::from_secs(60) {
            registry.expire_validation_inputs().map_err(runtime_error)?;
            expiry_check = Instant::now();
        }
        while let Ok(completion) = done_rx.try_recv() {
            match completion {
                Completion::Export(operation_id, result) => {
                    export_cancels.remove(&operation_id);
                    if let Err(error) = result {
                        eprintln!("kiln service: export {operation_id}: {error}");
                        exports.fail(operation_id, error).map_err(runtime_error)?;
                    }
                }
                Completion::JobReporting(run_id) => {
                    if let Some(control) = active.remove(&run_id) {
                        finishing.insert(run_id, control);
                    }
                }
                Completion::Report(run_id, result) => {
                    reporting.remove(&run_id);
                    if let Err(error) = result {
                        eprintln!("kiln service: report {run_id}: {error}");
                        let job = registry.get(run_id).map_err(runtime_error)?;
                        if job.state == JobState::Complete
                            && job.report_status == ReportStatus::Building
                        {
                            registry
                                .act(
                                    "service",
                                    &id().to_string(),
                                    &JobMutation {
                                        run_id,
                                        expected_revision: job.revision,
                                        action: JobAction::ReportFailure {
                                            error: error.clone(),
                                        },
                                    },
                                )
                                .map_err(runtime_error)?;
                        }
                    }
                    observers
                        .flush(&mut registry, true)
                        .map_err(runtime_error)?;
                }
                Completion::Replay(operation_id, result) => {
                    if let Some(record) = replay_operations.get_mut(&operation_id) {
                        record.created = Instant::now(); // completed-result retention starts now
                        let result = if record.cancel.load(Ordering::Acquire) {
                            Err(command(
                                ErrorCode::OperationCancelled,
                                "view operation cancelled",
                            ))
                        } else {
                            result
                        };
                        match result {
                            Ok(view) => {
                                record.view.status = OperationStatus::Complete;
                                record.view.view = Some(*view);
                            }
                            Err(error) => {
                                record.view.status = OperationStatus::Failed;
                                record.view.error = Some(error);
                            }
                        }
                    }
                    while replay_operations
                        .values()
                        .filter(|r| r.view.status != OperationStatus::Running)
                        .count()
                        > 8
                    {
                        let oldest = replay_operations
                            .iter()
                            .filter(|(_, r)| r.view.status != OperationStatus::Running)
                            .min_by_key(|(_, r)| r.created)
                            .map(|(id, _)| *id);
                        if let Some(id) = oldest {
                            replay_operations.remove(&id);
                        } else {
                            break;
                        }
                    }
                }
                Completion::IndexNeeded(run_id) => {
                    if index_pending.len() < 128 {
                        index_pending.insert(run_id);
                    }
                }
                Completion::Index(run_id, result) => {
                    indexing.remove(&run_id);
                    match result {
                        Ok(()) => {
                            index_errors.remove(&run_id);
                            if analysis.indexed_count(run_id).map_err(runtime_error)?
                                < registry.get(run_id).map_err(runtime_error)?.committed_games
                                && index_pending.len() < 128
                            {
                                index_pending.insert(run_id);
                            }
                        }
                        Err(error) if error.code == ErrorCode::OperationCancelled && stopping => {
                            // Earlier whole-game index transactions remain valid;
                            // the interrupted game's transaction was discarded.
                            index_errors.remove(&run_id);
                        }
                        Err(error) => {
                            if index_errors.len() >= 64 {
                                index_errors.pop_first();
                            }
                            index_errors.insert(run_id, error.message);
                        }
                    }
                }
                Completion::Job(run_id, result) => {
                    active.remove(&run_id);
                    finishing.remove(&run_id);
                    if index_pending.len() < 128 {
                        index_pending.insert(run_id);
                    }
                    if let Err(error) = result {
                        eprintln!("kiln service: job {run_id}: {error}");
                        if let Ok(job) = registry.get(run_id)
                            && job.state == JobState::Complete
                            && job.report_status == ReportStatus::Building
                        {
                            let _ = registry.act(
                                "service",
                                &id().to_string(),
                                &JobMutation {
                                    run_id,
                                    expected_revision: job.revision,
                                    action: JobAction::ReportFailure {
                                        error: error.clone(),
                                    },
                                },
                            );
                        }
                        if let Ok(job) = registry.get(run_id)
                            && matches!(
                                job.state,
                                JobState::Queued
                                    | JobState::Running
                                    | JobState::PauseRequested
                                    | JobState::Cancelling
                            )
                        {
                            let _ = registry.act(
                                "service",
                                &id().to_string(),
                                &JobMutation {
                                    run_id,
                                    expected_revision: job.revision,
                                    action: JobAction::Fail {
                                        reason: error.message,
                                        recoverable: true,
                                    },
                                },
                            );
                        }
                    }
                }
                Completion::Validation(op, result) => {
                    preparing = false;
                    if let Some(operation) = operations.get_mut(&op) {
                        operation.created = Instant::now();
                        let result = if operation.cancel.load(Ordering::Acquire) {
                            Err(command(
                                ErrorCode::OperationCancelled,
                                "spec preparation cancelled",
                            ))
                        } else {
                            result
                        };
                        match result.and_then(|prepared| {
                            registry
                                .pin_submission(&caller, *prepared)
                                .map_err(runtime_error)
                        }) {
                            Ok(validation) => {
                                operation.view.status = OperationStatus::Complete;
                                operation.view.validation = Some(validation);
                            }
                            Err(error) => {
                                operation.view.status = OperationStatus::Failed;
                                operation.view.error = Some(error);
                            }
                        }
                    }
                }
            }
        }
        replay_operations.retain(|_, op| {
            op.view.status == OperationStatus::Running
                || op.created.elapsed() < Duration::from_secs(600)
        });
        operations.retain(|_, op| {
            op.view.status == OperationStatus::Running
                || op.created.elapsed() < Duration::from_secs(600)
        });
        // Bounded admission also bounds detached worker threads. Whole-job
        // leases inside Workspace enforce the stricter CPU slot budget.
        if !stopping
            && active.len() < (workspace.workers().capacity() as usize).min(32)
            && active.len() + finishing.len() < 32
        {
            let queued = registry.runnable(32).map_err(runtime_error)?;
            for run_id in queued {
                if active.len() >= (workspace.workers().capacity() as usize).min(32)
                    || active.len() + finishing.len() >= 32
                {
                    break;
                }
                if active.contains_key(&run_id) || finishing.contains_key(&run_id) {
                    continue;
                }
                let job = registry.get(run_id).map_err(runtime_error)?;
                if job.identity != identity {
                    registry
                        .act(
                            "service",
                            &id().to_string(),
                            &JobMutation {
                                run_id,
                                expected_revision: job.revision,
                                action: JobAction::Fail {
                                    reason: "installed build/data differs from frozen inputs"
                                        .into(),
                                    recoverable: true,
                                },
                            },
                        )
                        .map_err(runtime_error)?;
                    continue;
                }
                let control = Arc::new(RunControl::default());
                active.insert(run_id, Arc::clone(&control));
                let (w, d, l, tx) = (
                    Arc::clone(&workspace),
                    Arc::clone(&db),
                    Arc::clone(&library),
                    done_tx.clone(),
                );
                let spawned = spawn_worker("kiln-simulation", move || {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let emitted = std::sync::Mutex::new(Instant::now());
                        ManagedExecutor::new(&w, &d, &l).execute(run_id, &control, &|job| {
                            if job.state == JobState::Complete {
                                // Advisory only: if the completion queue is full,
                                // keep conservative admission until final exit.
                                let _ = tx.try_send(Completion::JobReporting(run_id));
                            }
                            if job.committed_games.0 > 0 {
                                let mut last = emitted
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                                if last.elapsed() >= Duration::from_millis(250)
                                    || matches!(
                                        job.state,
                                        JobState::Complete
                                            | JobState::Paused
                                            | JobState::Cancelled
                                            | JobState::Failed
                                    )
                                {
                                    let _ = tx.try_send(Completion::IndexNeeded(run_id));
                                    *last = Instant::now();
                                }
                            }
                        })
                    }))
                    .map_err(|_| command(ErrorCode::Internal, "simulation worker panicked"))
                    .and_then(|r| r.map(|_| ()).map_err(runtime_error));
                    let _ = tx.send(Completion::Job(run_id, result));
                });
                if let Err(error) = spawned {
                    active.remove(&run_id);
                    eprintln!("kiln service: cannot start simulation {run_id}: {error}");
                    let job = registry.get(run_id).map_err(runtime_error)?;
                    registry.act("service", &id().to_string(), &JobMutation {run_id,expected_revision:job.revision,
                        action:JobAction::Fail {reason:"cannot start simulation worker; retry explicitly when resources are available".into(),recoverable:true}}).map_err(runtime_error)?;
                }
            }
        }
        if !stopping {
            while indexing.len() < 2 {
                let Some(run_id) = index_pending
                    .iter()
                    .find(|run| !indexing.contains_key(run) && !index_errors.contains_key(run))
                    .copied()
                else {
                    break;
                };
                index_pending.remove(&run_id);
                let cancel = Arc::new(AtomicBool::new(false));
                indexing.insert(run_id, Arc::clone(&cancel));
                let w = Arc::clone(&workspace);
                let tx = done_tx.clone();
                let spawned = spawn_worker("kiln-index", move || {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        kiln_runtime::queries::QueryIndex::open(&w)
                            .and_then(|mut index| index.sync_run_controlled(run_id, &cancel))
                    }))
                    .map_err(|_| command(ErrorCode::Internal, "index worker panicked"))
                    .and_then(|r| r.map_err(runtime_error));
                    let _ = tx.send(Completion::Index(run_id, result));
                });
                if let Err(error) = spawned {
                    indexing.remove(&run_id);
                    if index_errors.len() >= 64 {
                        index_errors.pop_first();
                    }
                    index_errors.insert(
                        run_id,
                        "cannot start index worker; retry explicitly when resources are available"
                            .into(),
                    );
                    eprintln!("kiln service: cannot start index {run_id}: {error}");
                }
            }
        }
        // Limit commands handled per tick so a busy client cannot starve job
        // dispatch, completion adoption, stop requests or new connections.
        for _ in 0..32 {
            let Ok(call) = calls_rx.try_recv() else {
                break;
            };
            idle = Instant::now();
            if matches!(
                &call.request,
                Request::SessionsTrace { .. }
                    | Request::ToolsInspect { .. }
                    | Request::SessionsCreate { .. }
                    | Request::SessionsList { .. }
                    | Request::SessionsView { .. }
                    | Request::SessionsOptions { .. }
                    | Request::SessionsMutate { .. }
                    | Request::SessionsLobbyHost { .. }
                    | Request::SessionsLobbyView { .. }
                    | Request::SessionsHostStart { .. }
                    | Request::SessionsHostStop { .. }
                    | Request::SessionsHostStatus { .. }
                    | Request::SessionsInvite { .. }
            ) {
                if stopping {
                    let _ = call.reply.send(Err(command(
                        ErrorCode::ResourceLimit,
                        "service is draining",
                    )));
                    continue;
                }
                if let Err(failed) = play_tx.try_send(PlayCall::owner(call, Arc::clone(&playing))) {
                    let (queued, retryable) = match failed {
                        mpsc::TrySendError::Full(call) => (call, true),
                        mpsc::TrySendError::Disconnected(call) => (call, false),
                    };
                    let mut error = command(
                        ErrorCode::ResourceLimit,
                        "local play queue is full or unavailable",
                    );
                    error.retryable = retryable;
                    queued.reject(error);
                }
                continue;
            }
            if matches!(
                &call.request,
                Request::GamesList { .. }
                    | Request::GamesGet { .. }
                    | Request::JobsList { .. }
                    | Request::JobsProgress { .. }
                    | Request::LogsPage { .. }
                    | Request::ReportsGet { .. }
                    | Request::ReportsCards { .. }
                    | Request::ReportsDecks { .. }
                    | Request::ChartsQuery { .. }
            ) {
                let run_id = match &call.request {
                    Request::GamesList { params, .. } => Some(params.run_id),
                    Request::GamesGet { params, .. } => Some(params.game.run_id),
                    Request::JobsProgress { params, .. } => Some(params.run_id),
                    Request::LogsPage { params, .. } => Some(params.game.run_id),
                    Request::ReportsGet { params, .. } => Some(params.run_id),
                    Request::ReportsCards { params, .. } => Some(params.run_id),
                    Request::ReportsDecks { params, .. } => Some(params.run_id),
                    Request::ChartsQuery { params, .. } => Some(params.filters.run_id),
                    Request::JobsList { .. } => None,
                    _ => unreachable!(),
                };
                let uses_index = matches!(
                    &call.request,
                    Request::GamesList { .. } | Request::GamesGet { .. } | Request::LogsPage { .. }
                ) || matches!(&call.request,Request::ChartsQuery {params,..} if !params.chart_id.uses_saved_report());
                let readiness = (|| {
                    if stopping {
                        return Err(command(
                            ErrorCode::ResourceLimit,
                            "service is draining; no new analysis queries admitted",
                        ));
                    }
                    if let Some(run_id) = run_id {
                        let job = registry.get(run_id).map_err(runtime_error)?;
                        if uses_index
                            && analysis.indexed_count(run_id).map_err(runtime_error)?
                                < job.committed_games
                            && index_pending.len() < 128
                        {
                            index_pending.insert(run_id);
                        }
                        if uses_index && let Some(message) = index_errors.get(&run_id) {
                            return Err(WorkspaceError::new(
                                ErrorCode::ArtifactCorrupt,
                                message.clone(),
                            ));
                        }
                    }
                    if querying.load(Ordering::Acquire) >= 2 {
                        let mut error = command(
                            ErrorCode::ResourceLimit,
                            "two analysis queries are already active",
                        );
                        error.retryable = true;
                        return Err(error);
                    }
                    Ok(())
                })();
                if let Err(error) = readiness {
                    let _ = call.reply.send(Err(error));
                    continue;
                }
                querying.fetch_add(1, Ordering::AcqRel);
                let count = ConnectionCount(Arc::clone(&querying));
                let w = Arc::clone(&workspace);
                let cancel = Arc::clone(&call.sink.query_cancel);
                query_connections.retain(|_, flag| flag.strong_count() > 0);
                query_connections.insert(call.sink.connection, Arc::downgrade(&cancel));
                let rejected = call.reply.clone();
                let spawned = spawn_worker("kiln-analysis", move || {
                    let _count = count;
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        if cancel.load(Ordering::Acquire) {
                            return Err(command(
                                ErrorCode::OperationCancelled,
                                "view query cancelled",
                            ));
                        }
                        match call.request {
                            Request::JobsList { params, .. } => w
                                .registry()
                                .and_then(|mut registry| registry.list_controlled(&params, &cancel))
                                .map(ResultPayload::Jobs)
                                .map_err(runtime_error),
                            Request::JobsProgress { params, .. } => w
                                .registry()
                                .and_then(|mut registry| {
                                    registry.progress_controlled(&params, &cancel)
                                })
                                .map(ResultPayload::Progress)
                                .map_err(runtime_error),
                            Request::ReportsGet { params, .. } => {
                                kiln_runtime::reports::get_controlled(&w, &params, &cancel)
                                    .map(ResultPayload::Report)
                                    .map_err(runtime_error)
                            }
                            Request::ReportsCards { params, .. } => {
                                kiln_runtime::reports::cards_controlled(&w, &params, &cancel)
                                    .map(ResultPayload::ReportCards)
                                    .map_err(runtime_error)
                            }
                            Request::ReportsDecks { params, .. } => {
                                kiln_runtime::reports::decks_controlled(&w, &params, &cancel)
                                    .map(ResultPayload::ReportDecks)
                                    .map_err(runtime_error)
                            }
                            Request::ChartsQuery { params, .. }
                                if params.chart_id.uses_saved_report() =>
                            {
                                kiln_runtime::reports::chart_controlled(&w, &params, &cancel)
                                    .map(ResultPayload::Chart)
                                    .map_err(runtime_error)
                            }
                            request => {
                                let mut index = kiln_runtime::queries::QueryIndex::open(&w)
                                    .map_err(runtime_error)?;
                                match request {
                                    Request::ChartsQuery { params, .. } => index
                                        .chart_controlled(&params, &cancel)
                                        .map(ResultPayload::Chart)
                                        .map_err(runtime_error),
                                    Request::GamesGet { params, .. } => index
                                        .game_controlled(&params, &cancel)
                                        .map(ResultPayload::Game)
                                        .map_err(runtime_error),
                                    Request::GamesList { params, .. } => index
                                        .games_controlled(&params, &cancel)
                                        .map(ResultPayload::Games)
                                        .map_err(runtime_error),
                                    Request::LogsPage { params, .. } => index
                                        .logs_controlled(&params, &cancel)
                                        .map(ResultPayload::Logs)
                                        .map_err(runtime_error),
                                    _ => Err(command(
                                        ErrorCode::Internal,
                                        "unexpected analysis request",
                                    )),
                                }
                            }
                        }
                    }))
                    .unwrap_or_else(|_| {
                        Err(command(ErrorCode::Internal, "analysis worker panicked"))
                    });
                    let _ = call.reply.send(result);
                });
                if let Err(error) = spawned {
                    eprintln!("kiln service: cannot start analysis worker: {error}");
                    let _ = rejected.send(Err(command(
                        ErrorCode::ResourceLimit,
                        "cannot start analysis worker; retry when resources are available",
                    )));
                }
                continue;
            }
            let immediate = matches!(
                &call.request,
                Request::JobsSubmit { .. }
                    | Request::ReportsRetry { .. }
                    | Request::ReportsCancel { .. }
                    | Request::JobsPause { .. }
                    | Request::JobsCancel { .. }
                    | Request::JobsResume { .. }
                    | Request::ServiceStop { .. }
            );
            let call_kind = match &call.request {
                Request::JobsPause { .. } => MutationKind::Pause,
                Request::JobsCancel { .. } => MutationKind::Cancel,
                _ => MutationKind::Resume,
            };
            let result = (|| -> std::result::Result<ResultPayload, WorkspaceError> {
                match call.request {
                    Request::ArtifactsExport { params, .. } => {
                        let prior = exports.prior(&caller, &params).map_err(runtime_error)?;
                        let view = if let Some(view) = prior {
                            view
                        } else {
                            if stopping || exporting.load(Ordering::Acquire) > 0 {
                                let mut error = command(
                                    ErrorCode::ResourceLimit,
                                    "one artifact export is active or the service is draining",
                                );
                                error.retryable = !stopping;
                                return Err(error);
                            }
                            exports.begin(&caller, &params).map_err(runtime_error)?
                        };
                        if view.status == OperationStatus::Running
                            && exporting.load(Ordering::Acquire) == 0
                            && !stopping
                        {
                            let operation_id = view.operation_id;
                            let cancel = Arc::new(AtomicBool::new(view.cancel_requested));
                            export_cancels.insert(operation_id, Arc::clone(&cancel));
                            let w = Arc::clone(&workspace);
                            let tx = done_tx.clone();
                            exporting.fetch_add(1, Ordering::AcqRel);
                            let count = ConnectionCount(Arc::clone(&exporting));
                            if let Err(error) = spawn_worker("kiln-export", move || {
                                let _count = count;
                                let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    kiln_runtime::artifact_export::Exports::open(&w)?.execute(operation_id,&cancel).map(|_|())
                                })).unwrap_or_else(|_|Err(kiln_runtime::Error::Command(command(ErrorCode::Internal,"export worker failed; inspect its destination before retrying")))).map_err(runtime_error);
                                let _ = tx.send(Completion::Export(operation_id, result));
                            }) {
                                export_cancels.remove(&operation_id);
                                exports
                                    .fail(
                                        operation_id,
                                        command(
                                            ErrorCode::ResourceLimit,
                                            &format!("cannot start export worker: {error}"),
                                        ),
                                    )
                                    .map_err(runtime_error)?;
                                return Ok(ResultPayload::Export(
                                    exports.get(operation_id).map_err(runtime_error)?,
                                ));
                            }
                        }
                        Ok(ResultPayload::Export(view))
                    }
                    Request::ReportsCancel { params, .. } => {
                        if let Some(job) = registry
                            .prior_managed_action(&caller, &params, &JobAction::ReportCancel)
                            .map_err(runtime_error)?
                        {
                            return Ok(ResultPayload::Job(job));
                        }
                        let job = registry
                            .act_managed(&caller, &params, JobAction::ReportCancel)
                            .map_err(runtime_error)?;
                        if job.report_cancel_requested {
                            if let Some(cancel) = reporting.get(&params.run_id) {
                                cancel.store(true, Ordering::Release);
                            }
                            if let Some(control) = active
                                .get(&params.run_id)
                                .or_else(|| finishing.get(&params.run_id))
                            {
                                control.request_pause();
                            }
                        }
                        Ok(ResultPayload::Job(job))
                    }
                    Request::ReportsRetry { params, .. } => {
                        let action = JobAction::Report {
                            status: ReportStatus::Building,
                        };
                        if let Some(job) = registry
                            .prior_managed_action(&caller, &params, &action)
                            .map_err(runtime_error)?
                        {
                            return Ok(ResultPayload::Job(job));
                        }
                        if exports
                            .has_running_reports(params.run_id)
                            .map_err(runtime_error)?
                        {
                            let mut error = command(
                                ErrorCode::ResourceLimit,
                                "an export is copying this saved report; retry after it finishes",
                            );
                            error.retryable = true;
                            return Err(error);
                        }
                        if stopping
                            || !reporting.is_empty()
                            || active.contains_key(&params.run_id)
                            || finishing.contains_key(&params.run_id)
                        {
                            return Err(command(
                                ErrorCode::ResourceLimit,
                                "report builder is busy or service is draining",
                            ));
                        }
                        let current = registry.get(params.run_id).map_err(runtime_error)?;
                        if current.revision != params.expected_revision {
                            let mut error = command(
                                ErrorCode::RevisionConflict,
                                "report job revision changed; refresh before retrying",
                            );
                            error.current_revision = Some(current.revision);
                            return Err(error);
                        }
                        if current.state != JobState::Complete
                            || !matches!(
                                current.report_status,
                                ReportStatus::Pending | ReportStatus::Failed
                            )
                        {
                            return Err(command(
                                ErrorCode::InvalidTransition,
                                "report retry requires a complete job with a pending/failed report",
                            ));
                        }
                        if current.identity != identity {
                            return Err(command(
                                ErrorCode::VersionMismatch,
                                "report retry requires the frozen engine/data build",
                            ));
                        }
                        let job = registry
                            .act_managed(&caller, &params, action)
                            .map_err(runtime_error)?;
                        let cancel = Arc::new(AtomicBool::new(false));
                        reporting.insert(params.run_id, Arc::clone(&cancel));
                        let (w, d, l, tx) = (
                            Arc::clone(&workspace),
                            Arc::clone(&db),
                            Arc::clone(&library),
                            done_tx.clone(),
                        );
                        let run_id = params.run_id;
                        let spawned = std::thread::Builder::new()
                            .name("kiln-report-retry".into())
                            .spawn(move || {
                                let result =
                                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                        ManagedExecutor::new(&w, &d, &l)
                                            .retry_report_controlled(run_id, &cancel)
                                    }))
                                    .map_err(|_| {
                                        command(ErrorCode::Internal, "report builder panicked")
                                    })
                                    .and_then(|r| r.map(|_| ()).map_err(runtime_error));
                                let _ = tx.send(Completion::Report(run_id, result));
                            });
                        if let Err(error) = spawned {
                            reporting.remove(&run_id);
                            eprintln!("kiln service: cannot start report {run_id}: {error}");
                            let current = registry.get(run_id).map_err(runtime_error)?;
                            registry
                                .act(
                                    "service",
                                    &id().to_string(),
                                    &JobMutation {
                                        run_id,
                                        expected_revision: current.revision,
                                        action: JobAction::ReportFailure { error: command(ErrorCode::ResourceLimit,"cannot start report worker; retry explicitly when resources are available") },
                                    },
                                )
                                .map_err(runtime_error)?;
                        }
                        // Return the exact durable acknowledgement even if a
                        // later scheduling failure already changed its status.
                        Ok(ResultPayload::Job(job))
                    }
                    Request::GamesList { .. }
                    | Request::GamesGet { .. }
                    | Request::JobsList { .. }
                    | Request::JobsProgress { .. }
                    | Request::LogsPage { .. }
                    | Request::ReportsGet { .. }
                    | Request::ReportsCards { .. }
                    | Request::ReportsDecks { .. }
                    | Request::ChartsQuery { .. } => {
                        Err(command(ErrorCode::Internal, "analysis dispatch failed"))
                    }
                    Request::SessionsTrace { .. }
                    | Request::ToolsInspect { .. }
                    | Request::SessionsCreate { .. }
                    | Request::SessionsList { .. }
                    | Request::SessionsView { .. }
                    | Request::SessionsOptions { .. }
                    | Request::SessionsMutate { .. }
                    | Request::SessionsLobbyHost { .. }
                    | Request::SessionsLobbyView { .. }
                    | Request::SessionsHostStart { .. }
                    | Request::SessionsHostStop { .. }
                    | Request::SessionsHostStatus { .. }
                    | Request::SessionsInvite { .. } => {
                        Err(command(ErrorCode::Internal, "play dispatch failed"))
                    }
                    Request::ReplaysSeek { params, .. } => {
                        registry.get(params.game.run_id).map_err(runtime_error)?;
                        if stopping
                            || replaying.load(Ordering::Acquire) >= 1
                            || operations.len() + replay_operations.len() >= OPERATIONS
                        {
                            let mut error = command(
                                ErrorCode::ResourceLimit,
                                "replay worker is busy or operation capacity reached",
                            );
                            error.retryable = !stopping
                                && replaying.load(Ordering::Acquire) >= 1
                                && operations.len() + replay_operations.len() < OPERATIONS;
                            return Err(error);
                        }
                        let operation_id = id();
                        let cancel = Arc::new(AtomicBool::new(false));
                        let view = ReplayOperation {
                            kind: ReplayOperationKind::ReplaySeek,
                            operation_id,
                            status: OperationStatus::Running,
                            game: params.game.clone(),
                            view: None,
                            error: None,
                        };
                        replay_operations.insert(
                            operation_id,
                            ReplayRecord {
                                view: view.clone(),
                                created: Instant::now(),
                                cancel: Arc::clone(&cancel),
                            },
                        );
                        let w = Arc::clone(&workspace);
                        let identity = identity.clone();
                        let pool = Arc::clone(&replay_pool);
                        let tx = done_tx.clone();
                        replaying.fetch_add(1, Ordering::AcqRel);
                        let count = ConnectionCount(Arc::clone(&replaying));
                        let spawned = spawn_worker("kiln-replay", move || {
                            let _count = count;
                            let result =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    kiln_runtime::replays::seek_controlled(
                                        &w, &params, &identity, pool, &cancel,
                                    )
                                }))
                                .map_err(|_| command(ErrorCode::Internal, "replay worker panicked"))
                                .and_then(|r| r.map_err(runtime_error))
                                .and_then(|view| {
                                    local::encode_frame_limited(&view, 4 * 1024 * 1024).map_err(
                                    |error| match error {
                                        Error::FrameTooLarge => command(
                                            ErrorCode::ResourceLimit,
                                            "replay view exceeds 4 MiB; zone paging is required",
                                        ),
                                        _ => command(
                                            ErrorCode::Internal,
                                            "could not encode replay view",
                                        ),
                                    },
                                )?;
                                    Ok(Box::new(view))
                                });
                            let _ = tx.send(Completion::Replay(operation_id, result));
                        });
                        if let Err(error) = spawned {
                            eprintln!("kiln service: cannot start replay {operation_id}: {error}");
                            if let Some(record) = replay_operations.get_mut(&operation_id) {
                                record.created = Instant::now();
                                record.view.status = OperationStatus::Failed;
                                record.view.error = Some(command(
                                    ErrorCode::ResourceLimit,
                                    "cannot start replay worker; retry when resources are available",
                                ));
                                return Ok(ResultPayload::Replay(record.view.clone()));
                            }
                        }
                        Ok(ResultPayload::Replay(view))
                    }
                    Request::IndexesEnsure { params, .. } => {
                        let job = registry.get(params.run_id).map_err(runtime_error)?;
                        let indexed = analysis
                            .indexed_count(params.run_id)
                            .map_err(runtime_error)?;
                        if indexed > job.committed_games {
                            return Ok(ResultPayload::Index(IndexStatus {run_id:params.run_id,index_state:IndexState::Failed,indexed_games:indexed,committed_games:job.committed_games,message:Some("derived index is ahead of restored registry; recover original run artifacts before rebuilding".into())}));
                        }
                        if params.retry {
                            index_errors.remove(&params.run_id);
                        }
                        if let Some(message) = index_errors.get(&params.run_id) {
                            return Ok(ResultPayload::Index(IndexStatus {
                                run_id: params.run_id,
                                index_state: IndexState::Failed,
                                indexed_games: indexed,
                                committed_games: job.committed_games,
                                message: Some(message.clone()),
                            }));
                        }
                        let ready = indexed == job.committed_games
                            && !indexing.contains_key(&params.run_id);
                        if !ready && !indexing.contains_key(&params.run_id) {
                            if stopping || indexing.len() >= 2 {
                                return Err(command(
                                    ErrorCode::ResourceLimit,
                                    "index builders are busy or service is stopping",
                                ));
                            }
                            let cancel = Arc::new(AtomicBool::new(false));
                            indexing.insert(params.run_id, Arc::clone(&cancel));
                            let w = Arc::clone(&workspace);
                            let tx = done_tx.clone();
                            let run_id = params.run_id;
                            let spawned = spawn_worker("kiln-index", move || {
                                let result =
                                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                        kiln_runtime::queries::QueryIndex::open(&w).and_then(
                                            |mut index| index.sync_run_controlled(run_id, &cancel),
                                        )
                                    }))
                                    .map_err(|_| {
                                        command(ErrorCode::Internal, "index worker panicked")
                                    })
                                    .and_then(|r| r.map_err(runtime_error));
                                let _ = tx.send(Completion::Index(run_id, result));
                            });
                            if let Err(error) = spawned {
                                indexing.remove(&run_id);
                                let message="cannot start index worker; retry explicitly when resources are available".to_owned();
                                if index_errors.len() >= 64 {
                                    index_errors.pop_first();
                                }
                                index_errors.insert(run_id, message.clone());
                                eprintln!("kiln service: cannot start index {run_id}: {error}");
                                return Ok(ResultPayload::Index(IndexStatus {
                                    run_id,
                                    index_state: IndexState::Failed,
                                    indexed_games: indexed,
                                    committed_games: job.committed_games,
                                    message: Some(message),
                                }));
                            }
                        }
                        Ok(ResultPayload::Index(IndexStatus {
                            run_id: params.run_id,
                            index_state: if ready {
                                IndexState::Ready
                            } else {
                                IndexState::Building
                            },
                            indexed_games: indexed,
                            committed_games: job.committed_games,
                            message: None,
                        }))
                    }
                    Request::EventsSubscribe { params, .. } => observers
                        .subscribe(
                            &mut registry,
                            &workspace,
                            &params,
                            Arc::clone(&call.sink),
                            id(),
                        )
                        .map_err(runtime_error),
                    Request::EventsUnsubscribe { params, .. } => observers
                        .unsubscribe(call.sink.connection, params.subscription_id)
                        .map_err(runtime_error),
                    Request::Hello { params, .. } => {
                        if params.workspace_id != workspace.id() {
                            return Err(command(
                                ErrorCode::PermissionDenied,
                                "workspace identity mismatch",
                            ));
                        }
                        if params.client_name.is_empty()
                            || params.client_name.len() > 256
                            || params.client_build.len() > 256
                        {
                            return Err(command(
                                ErrorCode::ValidationFailed,
                                "invalid client identity",
                            ));
                        }
                        Ok(ResultPayload::Hello(HelloResult {
                            selected_protocol: Protocol::V1,
                            workspace_id: workspace.id(),
                            service_epoch: epoch,
                            service_build: BUILD_ID.into(),
                            identity: Some(identity.clone()),
                            capabilities: capabilities(),
                            modes: vec![
                                "pod".into(),
                                "goldfish".into(),
                                "ab".into(),
                                "opening_hands".into(),
                            ],
                            formats: vec!["commander".into()],
                            max_frame_bytes: MAX_FRAME_BYTES as u32,
                            max_page_size: 500,
                        }))
                    }
                    Request::WorkspaceGet { .. } => {
                        Ok(ResultPayload::Workspace(WorkspaceSummary {
                            workspace_id: workspace.id(),
                            canonical_path: workspace.root().display().to_string(),
                            worker_budget: workspace.workers().capacity(),
                            capabilities: capabilities(),
                        }))
                    }
                    Request::JobsGet { params, .. } => Ok(ResultPayload::Job(
                        registry.get(params.run_id).map_err(runtime_error)?,
                    )),
                    Request::SpecsValidate { params, .. } => {
                        if stopping || preparing || operations.len() >= OPERATIONS {
                            return Err(command(
                                ErrorCode::ResourceLimit,
                                "spec preparation is busy; retry after the current operation",
                            ));
                        }
                        if !Path::new(&params.source_directory).is_absolute() {
                            return Err(command(
                                ErrorCode::ValidationFailed,
                                "source_directory must be absolute",
                            ));
                        }
                        let op = id();
                        let view = ValidationOperation {
                            operation_id: op,
                            status: OperationStatus::Running,
                            validation: None,
                            error: None,
                        };
                        let cancel = Arc::new(AtomicBool::new(false));
                        operations.insert(
                            op,
                            Operation {
                                view: view.clone(),
                                created: Instant::now(),
                                cancel: Arc::clone(&cancel),
                            },
                        );
                        preparing = true;
                        let (w, d, l, tx) = (
                            Arc::clone(&workspace),
                            Arc::clone(&db),
                            Arc::clone(&library),
                            done_tx.clone(),
                        );
                        let spawned = std::thread::Builder::new()
                            .name("kiln-spec-prepare".into())
                            .spawn(move || {
                                let result =
                                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                        if cancel.load(Ordering::Acquire) {
                                            return Err(command(
                                                ErrorCode::OperationCancelled,
                                                "spec preparation cancelled",
                                            ));
                                        }
                                        let spec = kiln_protocol::load_spec(&params.spec_text)
                                            .map_err(|e| {
                                                command(ErrorCode::ValidationFailed, &e.to_string())
                                            })?
                                            .spec;
                                        ManagedExecutor::new(&w, &d, &l)
                                            .prepare_submission_controlled(
                                                spec,
                                                Path::new(&params.source_directory),
                                                params.profile,
                                                &cancel,
                                            )
                                            .map_err(runtime_error)
                                    }))
                                    .map_err(|_| {
                                        command(
                                            ErrorCode::Internal,
                                            "spec preparation worker panicked",
                                        )
                                    })
                                    .and_then(|r| r);
                                let _ = tx.send(Completion::Validation(op, result.map(Box::new)));
                            });
                        if let Err(error) = spawned {
                            preparing = false;
                            eprintln!("kiln service: cannot start preparation {op}: {error}");
                            if let Some(operation) = operations.get_mut(&op) {
                                operation.view.status = OperationStatus::Failed;
                                operation.view.error = Some(command(
                                    ErrorCode::ResourceLimit,
                                    "cannot start spec preparation worker",
                                ));
                                operation.created = Instant::now();
                                return Ok(ResultPayload::Validation(operation.view.clone()));
                            }
                        }
                        Ok(ResultPayload::Validation(view))
                    }
                    Request::OperationsGet { params, .. } => {
                        if let Some(view) =
                            exports.find(params.operation_id).map_err(runtime_error)?
                        {
                            return Ok(ResultPayload::Export(view));
                        }
                        if let Some(record) = replay_operations.get(&params.operation_id) {
                            Ok(ResultPayload::Replay(record.view.clone()))
                        } else {
                            Ok(ResultPayload::Validation(operations.get(&params.operation_id).ok_or_else(||command(ErrorCode::NotFound,"operation expired or belongs to an earlier service epoch"))?.view.clone()))
                        }
                    }
                    Request::OperationsCancel { params, .. } => {
                        if exports
                            .find(params.operation_id)
                            .map_err(runtime_error)?
                            .is_some()
                        {
                            let result =
                                exports.cancel(params.operation_id).map_err(runtime_error)?;
                            if result.cancel_requested
                                && let Some(cancel) = export_cancels.get(&params.operation_id)
                            {
                                cancel.store(true, Ordering::Release);
                            }
                            return Ok(ResultPayload::OperationCancel(result));
                        }
                        if let Some(record) = replay_operations.get(&params.operation_id) {
                            let requested = record.view.status == OperationStatus::Running;
                            if requested {
                                record.cancel.store(true, Ordering::Release);
                            }
                            Ok(ResultPayload::OperationCancel(OperationCancelResult {
                                kind: OperationCancelKind::CancelRequest,
                                operation_id: params.operation_id,
                                status: record.view.status.clone(),
                                cancel_requested: requested,
                            }))
                        } else if let Some(record) = operations.get(&params.operation_id) {
                            let requested = record.view.status == OperationStatus::Running;
                            if requested {
                                record.cancel.store(true, Ordering::Release);
                            }
                            Ok(ResultPayload::OperationCancel(OperationCancelResult {
                                kind: OperationCancelKind::CancelRequest,
                                operation_id: params.operation_id,
                                status: record.view.status.clone(),
                                cancel_requested: requested,
                            }))
                        } else {
                            Err(command(
                                ErrorCode::NotFound,
                                "operation expired or belongs to an earlier service epoch",
                            ))
                        }
                    }
                    Request::JobsSubmit { params, .. } => {
                        if stopping
                            && let Some(job) = registry
                                .prior_validated_submission(&caller, &params)
                                .map_err(runtime_error)?
                        {
                            return Ok(ResultPayload::Job(job));
                        }
                        if stopping {
                            return Err(command(
                                ErrorCode::ResourceLimit,
                                "service is draining; no new jobs admitted",
                            ));
                        }
                        Ok(ResultPayload::Job(
                            registry
                                .submit_validated(&caller, &params, &identity)
                                .map_err(runtime_error)?,
                        ))
                    }
                    Request::JobsPause { params, .. }
                    | Request::JobsCancel { params, .. }
                    | Request::JobsResume { params, .. } => {
                        // Method is captured independently below, before moving
                        // the strict shared parameter struct out of the request.
                        mutate(
                            &mut registry,
                            &active,
                            &caller,
                            &params,
                            call_kind,
                            &identity,
                            stopping,
                        )
                    }
                    Request::ServiceStop { params, .. } => {
                        if params.service_epoch != epoch {
                            return Err(command(
                                ErrorCode::VersionMismatch,
                                "service epoch changed",
                            ));
                        }
                        stopping = true;
                        play_stopping.store(true, Ordering::Release);
                        for (id, cancel) in &export_cancels {
                            exports.cancel(*id).map_err(runtime_error)?;
                            cancel.store(true, Ordering::Release);
                        }
                        for cancel in query_connections.values().filter_map(Weak::upgrade) {
                            cancel.store(true, Ordering::Release);
                        }
                        for record in replay_operations.values() {
                            if record.view.status == OperationStatus::Running {
                                record.cancel.store(true, Ordering::Release);
                            }
                        }
                        for cancel in reporting.values() {
                            cancel.store(true, Ordering::Release);
                        }
                        for operation in operations.values() {
                            if operation.view.status == OperationStatus::Running {
                                operation.cancel.store(true, Ordering::Release);
                            }
                        }
                        for cancel in indexing.values() {
                            cancel.store(true, Ordering::Release);
                        }
                        for (run_id, control) in active.iter().chain(finishing.iter()) {
                            let job = registry.get(*run_id).map_err(runtime_error)?;
                            if matches!(job.state, JobState::Queued | JobState::Running) {
                                let _ = registry.act(
                                    "service",
                                    &id().to_string(),
                                    &JobMutation {
                                        run_id: *run_id,
                                        expected_revision: job.revision,
                                        action: JobAction::Pause,
                                    },
                                );
                            }
                            control.request_pause();
                        }
                        Ok(ResultPayload::Stop(ServiceStopResult {
                            service_epoch: epoch,
                            stopping: true,
                        }))
                    }
                }
            })();
            let _ = call.reply.send(result);
            observers
                .flush(&mut registry, immediate)
                .map_err(runtime_error)?;
        }
        observers
            .flush(&mut registry, false)
            .map_err(runtime_error)?;
        if stopping
            && active.is_empty()
            && finishing.is_empty()
            && reporting.is_empty()
            && indexing.is_empty()
            && querying.load(Ordering::Acquire) == 0
            && replaying.load(Ordering::Acquire) == 0
            && exporting.load(Ordering::Acquire) == 0
            && !preparing
            && playing.load(Ordering::Acquire) == 0
        {
            break;
        }
        if !stopping {
            for _ in 0..8 {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if local::authenticate(&stream).is_err() {
                            continue;
                        }
                        if connected.load(Ordering::Acquire) >= CLIENTS {
                            continue;
                        }
                        connected.fetch_add(1, Ordering::AcqRel);
                        let count = ConnectionCount(Arc::clone(&connected));
                        let tx = calls_tx.clone();
                        let spawned = spawn_worker("kiln-connection", move || {
                            let _count = count;
                            if let Err(error) = connection(stream, &tx) {
                                eprintln!("kiln service: connection: {error}");
                            }
                        });
                        if let Err(error) = spawned {
                            eprintln!("kiln service: cannot start connection worker: {error}");
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(error) => return Err(error.into()),
                }
            }
        }
        if !active.is_empty()
            || !finishing.is_empty()
            || !reporting.is_empty()
            || !indexing.is_empty()
            || querying.load(Ordering::Acquire) > 0
            || replaying.load(Ordering::Acquire) > 0
            || exporting.load(Ordering::Acquire) > 0
            || preparing
            || connected.load(Ordering::Acquire) > 0
            || playing.load(Ordering::Acquire) > 0
            || friend_data_client.active_connections() > 0
            || friend_hosts
                .try_lock()
                .map(|mut hosts| hosts.active_count() > 0)
                .unwrap_or(true)
        {
            idle = Instant::now();
        }
        if idle.elapsed() >= Duration::from_secs(300)
            && registry.runnable(1).map_err(runtime_error)?.is_empty()
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    play_stopping.store(true, Ordering::Release);
    if let Ok(mut hosts) = friend_hosts.lock() {
        hosts.stop_all();
    }
    drop(play_tx);
    drop(guard);
    Ok(())
}
#[derive(Clone, Copy)]
enum MutationKind {
    Pause,
    Cancel,
    Resume,
}
fn mutate(
    registry: &mut kiln_runtime::Registry<'_>,
    active: &BTreeMap<Id, Arc<RunControl>>,
    caller: &str,
    params: &JobMutationParams,
    kind: MutationKind,
    identity: &EngineIdentity,
    stopping: bool,
) -> std::result::Result<ResultPayload, WorkspaceError> {
    let action = match kind {
        MutationKind::Pause => JobAction::Pause,
        MutationKind::Cancel => JobAction::Cancel,
        MutationKind::Resume => JobAction::Resume {
            identity: identity.clone(),
        },
    };
    if let Some(job) = registry
        .prior_managed_action(caller, params, &action)
        .map_err(runtime_error)?
    {
        return Ok(ResultPayload::Job(job));
    }
    if matches!(kind, MutationKind::Resume) && (stopping || active.contains_key(&params.run_id)) {
        return Err(command(
            ErrorCode::WorkspaceBusy,
            "job is still draining or service is stopping",
        ));
    }
    let job = registry
        .act_managed(caller, params, action)
        .map_err(runtime_error)?;
    let current = registry.get(params.run_id).map_err(runtime_error)?;
    if let Some(control) = active.get(&params.run_id) {
        if current.state == JobState::Cancelling {
            control.request_cancel();
        } else if matches!(current.state, JobState::PauseRequested | JobState::Paused) {
            control.request_pause();
        }
    }
    Ok(ResultPayload::Job(job))
}
fn capabilities() -> Vec<String> {
    [
        "tools.inspect",
        "sessions.trace",
        "sessions.create",
        "sessions.list",
        "sessions.view:local_owner",
        "sessions.view:temporal_events_v1",
        "sessions.options",
        "sessions.options:presentation_v1",
        "sessions.mutate",
        "sessions.lobby.host:local_owner",
        "sessions.lobby.view:local_owner",
        "sessions.host:tls_websocket_v1",
        "sessions.host:ephemeral_identity_v1",
        "sessions.invite:local_owner",
        "sessions.admission:nonblocking_fifo_v1",
        "replays.seek",
        "reports.get",
        "reports.cards",
        "reports.decks",
        "reports.retry",
        "reports.cancel",
        "charts.query",
        "queries.cancel_on_disconnect",
        "charts.query:outcome_counts",
        "charts.query:deck_win_rate",
        "charts.query:seat_win_rate",
        "charts.query:mulligans",
        "charts.query:opening_features",
        "charts.query:paired_delta",
        "charts.query:loss_destinations",
        "games.list:participant_filters",
        "charts.query:win_turn_histogram",
        "indexes.ensure",
        "games.list",
        "games.get",
        "artifacts.export",
        "artifacts.export:owner_originals",
        "logs.page",
        "logs.page:step_filter",
        "events.subscribe",
        "events.subscribe:game_logs",
        "events.unsubscribe",
        "workspace.get",
        "specs.validate",
        "operations.get",
        "operations.cancel",
        "operations.cancel:replay_seek",
        "operations.cancel:spec_preparation",
        "jobs.submit",
        "jobs.get",
        "jobs.progress",
        "jobs.list",
        "jobs.pause",
        "jobs.cancel",
        "jobs.resume",
        "service.stop",
        "kiln-log/1",
        "kiln-game-bundle/1",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}
fn publish(path: &Path, descriptor: &ServiceDescriptor) -> Result<()> {
    let temp = path.with_file_name(format!(".service-{}.partial", descriptor.service_epoch));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    serde_json::to_writer(&mut file, descriptor)?;
    file.sync_all()?;
    drop(file);
    fs::rename(temp, path)?;
    fs::File::open(
        path.parent()
            .ok_or_else(|| Error::Invalid("missing metadata directory".into()))?,
    )?
    .sync_all()?;
    Ok(())
}
fn configure_connection(stream: &UnixStream) -> std::io::Result<()> {
    // Accepted sockets inherit O_NONBLOCK on macOS. Timeouts alone do not
    // clear it: a response larger than the send buffer otherwise truncates
    // at WouldBlock. Only the listener stays nonblocking; each worker uses
    // bounded blocking I/O, independently of simulation and query workers.
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_millis(50)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    Ok(())
}
fn connection(stream: UnixStream, calls: &SyncSender<Call>) -> Result<()> {
    configure_connection(&stream)?;
    let mut reader = BufReader::new(stream);
    let mut greeted = false;
    let (sink, notifications) = Sink::new(id());
    struct Close(Arc<Sink>);
    impl Drop for Close {
        fn drop(&mut self) {
            self.0.closed.store(true, Ordering::Release);
            self.0.query_cancel.store(true, Ordering::Release);
        }
    }
    let _close = Close(Arc::clone(&sink));
    let mut frames = local::FrameReader::default();
    let mut last_request = Instant::now();
    loop {
        if sink.expired.load(Ordering::Acquire) {
            let response: Response<ResultPayload> = Response::Failure {
                protocol: Protocol::V1,
                request_id: "events".into(),
                error: command(
                    ErrorCode::CursorExpired,
                    "observer exceeded its buffer; reconnect for a fresh snapshot",
                ),
            };
            write_response(reader.get_mut(), &response)?;
            break;
        }
        for _ in 0..64 {
            let Ok(bytes) = notifications.try_recv() else {
                break;
            };
            sink.consumed(bytes.len());
            reader.get_mut().write_all(&bytes)?;
            reader.get_mut().write_all(b"\n")?;
        }
        if !sink.subscribed.load(Ordering::Acquire)
            && last_request.elapsed() > Duration::from_secs(10)
        {
            break;
        }
        let bytes = match frames.poll(&mut reader)? {
            local::FramePoll::Pending => continue,
            local::FramePoll::Closed => break,
            local::FramePoll::Frame(bytes) => bytes,
        };
        last_request = Instant::now();
        let parsed = decode_request(&bytes);
        let request_id = parsed.as_ref().map_or_else(
            |_| {
                serde_json::from_slice::<serde_json::Value>(&bytes)
                    .ok()
                    .and_then(|v| {
                        v.get("request_id")
                            .and_then(|x| x.as_str())
                            .map(|s| s.chars().take(256).collect())
                    })
                    .unwrap_or_default()
            },
            |r| r.request_id().to_owned(),
        );
        let mut close = false;
        let result = match parsed {
            Err(error) => {
                close = error.code == ErrorCode::IncompatibleProtocol;
                Err(error)
            }
            Ok(request) => {
                let hello = matches!(request, Request::Hello { .. });
                if hello == greeted {
                    close = true;
                    Err(command(
                        ErrorCode::AuthRequired,
                        "hello must be the first and only handshake",
                    ))
                } else {
                    let (tx, rx) = mpsc::sync_channel(1);
                    match calls.try_send(Call {
                        request,
                        reply: tx,
                        sink: Arc::clone(&sink),
                    }) {
                        Err(_) => Err(command(
                            ErrorCode::ResourceLimit,
                            "service command queue is busy",
                        )),
                        Ok(()) => match wait_reply(&rx, reader.get_ref())? {
                            WaitingReply::Reply(result) => {
                                if hello {
                                    greeted = result.is_ok();
                                    close = !greeted;
                                }
                                *result
                            }
                            WaitingReply::Closed => return Ok(()),
                            WaitingReply::TimedOut => {
                                close = true;
                                Err(command(
                                    ErrorCode::Internal,
                                    "service request timed out; mutation outcome may be uncertain",
                                ))
                            }
                        },
                    }
                }
            }
        };
        let response = match result {
            Ok(result) => Response::Success {
                protocol: Protocol::V1,
                request_id,
                result,
            },
            Err(error) => Response::Failure {
                protocol: Protocol::V1,
                request_id,
                error: bounded_error(error),
            },
        };
        write_response(reader.get_mut(), &response)?;
        if close {
            break;
        }
    }
    Ok(())
}

/// Size validation occurs before any response bytes are written. A transport
/// write failure remains an uncertain outcome; never replay a mutation here.
fn write_response(writer: &mut impl Write, response: &Response<ResultPayload>) -> Result<()> {
    match local::write_frame(writer, response) {
        Err(Error::FrameTooLarge) => {
            let request_id = match response {
                Response::Success { request_id, .. } | Response::Failure { request_id, .. } => {
                    request_id.clone()
                }
            };
            let fallback: Response<ResultPayload> = Response::Failure {
                protocol: Protocol::V1,
                request_id,
                error: command(
                    ErrorCode::ResourceLimit,
                    "response exceeds 8 MiB; reduce page size or narrow the query. A mutation may already be committed; retain its original idempotency key.",
                ),
            };
            local::write_frame(writer, &fallback)
        }
        result => result,
    }
}

enum WaitingReply {
    Reply(Box<std::result::Result<ResultPayload, WorkspaceError>>),
    Closed,
    TimedOut,
}
fn wait_reply(
    receiver: &std::sync::mpsc::Receiver<std::result::Result<ResultPayload, WorkspaceError>>,
    stream: &UnixStream,
) -> Result<WaitingReply> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match receiver.recv_timeout(Duration::from_millis(50)) {
            Ok(result) => return Ok(WaitingReply::Reply(Box::new(result))),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(WaitingReply::TimedOut),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if local::peer_disconnected(stream)? {
                    return Ok(WaitingReply::Closed);
                }
                if Instant::now() >= deadline {
                    return Ok(WaitingReply::TimedOut);
                }
            }
        }
    }
}

fn spawn_worker(name: &str, worker: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(worker)
        .map(|_| ())
}

#[cfg(test)]
mod connection_tests {
    use super::*;

    #[test]
    fn exhausted_play_budget_returns_retryable_before_dispatch_and_recovers() {
        let budget = kiln_runtime::scheduler::WorkerBudget::new(1).expect("budget");
        let bulk = budget.acquire(1, || false).expect("lease").expect("bulk");
        let error = admit_play(&budget, false).expect_err("immediate busy");
        assert_eq!(error.code, ErrorCode::ResourceLimit);
        assert!(error.retryable);
        drop(bulk);
        drop(admit_play(&budget, false).expect("retry admitted"));
    }
    #[test]
    fn draining_play_service_rejects_before_worker_admission() {
        let budget = kiln_runtime::scheduler::WorkerBudget::new(1).expect("budget");
        let error = admit_play(&budget, true).expect_err("draining");
        assert_eq!(error.code, ErrorCode::OperationCancelled);
        assert!(!error.retryable);
        assert!(budget.try_acquire(1).expect("capacity intact").is_some());
    }
    #[test]
    fn inherited_nonblocking_socket_delivers_a_large_complete_frame() {
        let (mut server, client) = UnixStream::pair().expect("socket pair");
        server.set_nonblocking(true).expect("inherited flag");
        configure_connection(&server).expect("worker socket settings");
        client
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("read bound");
        let payload = "large response 策略".repeat(100_000);
        let expected = serde_json::to_vec(&payload).expect("expected JSON");
        let writer = std::thread::spawn(move || {
            local::write_frame(&mut server, &payload).expect("complete bounded write");
        });
        // Fill the socket before reading so the regression cannot pass just
        // because both ends happened to drain a short response immediately.
        std::thread::sleep(Duration::from_millis(50));
        let mut reader = BufReader::new(client);
        assert_eq!(
            local::read_frame(&mut reader).expect("read"),
            Some(expected)
        );
        assert!(local::read_frame(&mut reader).expect("clean EOF").is_none());
        writer.join().expect("writer");
    }
}
