use crate::{Error, Result, local, request_id};
use kiln_protocol::workspace::{
    self, EmptyParams, HelloParams, HelloResult, OperationGetParams, OperationStatus, Protocol,
    Request, Response, ResultPayload, ServiceDescriptor, SpecValidateParams, SpecValidationResult,
};
use std::{
    fs,
    io::BufReader,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

#[derive(Debug)]
pub struct Client {
    pub(crate) reader: BufReader<UnixStream>,
    pub descriptor: ServiceDescriptor,
    pub hello: HelloResult,
    pub(crate) workspace: PathBuf,
    pub(crate) name: String,
}
impl Client {
    /// Consume a dedicated view connection. Cancellation closes it and never
    /// reconnects/replays a request. Only read-only analysis methods qualify;
    /// job mutations and async operations retain their separate explicit controls.
    pub fn query_cancellable(
        mut self,
        request: &Request,
        cancel: &AtomicBool,
    ) -> Result<ResultPayload> {
        if !matches!(
            request,
            Request::GamesList { .. }
                | Request::GamesGet { .. }
                | Request::JobsList { .. }
                | Request::JobsProgress { .. }
                | Request::LogsPage { .. }
                | Request::ChartsQuery { .. }
                | Request::ReportsGet { .. }
                | Request::ReportsCards { .. }
                | Request::ReportsDecks { .. }
        ) {
            return Err(Error::Invalid(
                "cancellable queries accept only read-only analysis methods".into(),
            ));
        }
        if !self
            .hello
            .capabilities
            .iter()
            .any(|c| c == "queries.cancel_on_disconnect")
        {
            return Err(Error::Invalid(
                "service does not advertise query cancellation on disconnect".into(),
            ));
        }
        let cancelled = || {
            Error::Remote(workspace::WorkspaceError::new(
                workspace::ErrorCode::OperationCancelled,
                "view query cancelled",
            ))
        };
        if cancel.load(Ordering::Acquire) {
            return Err(cancelled());
        }
        self.reader
            .get_mut()
            .set_read_timeout(Some(Duration::from_millis(50)))?;
        local::write_frame(self.reader.get_mut(), request)?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut frames = local::FrameReader::default();
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(cancelled());
            }
            if Instant::now() >= deadline {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "view query deadline exceeded",
                )
                .into());
            }
            let frame = frames.poll(&mut self.reader);
            if cancel.load(Ordering::Acquire) {
                return Err(cancelled());
            }
            match frame? {
                local::FramePoll::Pending => {}
                local::FramePoll::Closed => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "view query disconnected",
                    )
                    .into());
                }
                local::FramePoll::Frame(bytes) => {
                    let result = decode_response(&bytes, request);
                    if cancel.load(Ordering::Acquire) {
                        return Err(cancelled());
                    }
                    return result;
                }
            }
        }
    }

    pub fn connect(workspace: &Path, name: &str) -> Result<Self> {
        Self::connect_timeout(workspace, name, Duration::from_secs(10))
    }
    pub fn connect_timeout(workspace: &Path, name: &str, timeout: Duration) -> Result<Self> {
        let root = fs::canonicalize(workspace)?;
        let metadata = root.join(".kiln");
        local::private_metadata(&metadata, true)?;
        let path = metadata.join("service.json");
        local::private_metadata(&path, false)?;
        let bytes = local::read_owned_metadata(&path, 64 * 1024)?;
        let descriptor: ServiceDescriptor = serde_json::from_slice(&bytes)?;
        if descriptor.format != "kiln-service-discovery/1" {
            return Err(Error::Invalid("unsupported service descriptor".into()));
        }
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Config {
            format: String,
            workspace_id: kiln_protocol::workspace::Id,
        }
        let config: Config = serde_json::from_slice(&local::read_owned_metadata(
            &metadata.join("workspace.json"),
            4096,
        )?)?;
        if config.format != "kiln-workspace-config/1" {
            return Err(Error::Invalid(
                "unsupported workspace identity format".into(),
            ));
        }
        if config.workspace_id != descriptor.workspace_id {
            return Err(Error::Invalid(
                "service descriptor belongs to another workspace".into(),
            ));
        }
        let endpoint = Path::new(&descriptor.endpoint);
        local::private_metadata(
            endpoint
                .parent()
                .ok_or_else(|| Error::Invalid("invalid endpoint".into()))?,
            true,
        )?;
        let stream = UnixStream::connect(endpoint)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        local::authenticate(&stream)?;
        let mut reader = BufReader::new(stream);
        let request = Request::Hello {
            protocol: Protocol::V1,
            request_id: request_id(),
            params: HelloParams {
                workspace_id: descriptor.workspace_id,
                client_name: name.into(),
                client_build: env!("CARGO_PKG_VERSION").into(),
                supported_protocols: vec![workspace::VERSION.into()],
                requested_capabilities: vec![],
            },
        };
        let result = exchange(&mut reader, &request)?;
        let ResultPayload::Hello(hello) = result else {
            return Err(Error::Invalid("expected service hello".into()));
        };
        if hello.workspace_id != descriptor.workspace_id
            || hello.service_epoch != descriptor.service_epoch
        {
            return Err(Error::ServiceChanged);
        }
        Ok(Self {
            reader,
            descriptor,
            hello,
            workspace: root,
            name: name.into(),
        })
    }
    pub fn request(&mut self, request: &Request) -> Result<ResultPayload> {
        let first = exchange(&mut self.reader, request);
        if !first.as_ref().is_err_and(Error::is_transport_unavailable) || !replay_safe(request) {
            return first;
        }
        let original_workspace = self.descriptor.workspace_id;
        let deadline = Instant::now() + Duration::from_secs(10);
        for delay in [250, 500, 1000, 2000, 5000] {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining <= Duration::from_millis(1) {
                break;
            }
            std::thread::sleep(Duration::from_millis(delay).min(remaining));
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining <= Duration::from_millis(1) {
                break;
            }
            match Self::connect_timeout(&self.workspace, &self.name, remaining) {
                Ok(mut client) => {
                    if client.descriptor.workspace_id != original_workspace {
                        return Err(Error::Invalid(
                            "workspace identity changed; select the workspace again".into(),
                        ));
                    }
                    let result = exchange(&mut client.reader, request);
                    client
                        .reader
                        .get_mut()
                        .set_read_timeout(Some(Duration::from_secs(10)))?;
                    client
                        .reader
                        .get_mut()
                        .set_write_timeout(Some(Duration::from_secs(10)))?;
                    *self = client;
                    if !result.as_ref().is_err_and(Error::is_transport_unavailable) {
                        return result;
                    }
                }
                Err(error) if error.is_transport_unavailable() => {}
                Err(error) => return Err(error),
            }
            if Instant::now() >= deadline {
                break;
            }
        }
        first
    }
    pub fn workspace(&mut self) -> Result<workspace::WorkspaceSummary> {
        match self.request(&Request::WorkspaceGet {
            protocol: Protocol::V1,
            request_id: request_id(),
            params: EmptyParams {},
        })? {
            ResultPayload::Workspace(result) => Ok(result),
            _ => Err(Error::Invalid("unexpected workspace response".into())),
        }
    }
    pub fn validate(&mut self, params: SpecValidateParams) -> Result<SpecValidationResult> {
        let result = self.request(&Request::SpecsValidate {
            protocol: Protocol::V1,
            request_id: request_id(),
            params,
        })?;
        let ResultPayload::Validation(mut operation) = result else {
            return Err(Error::Invalid("expected validation operation".into()));
        };
        let deadline = Instant::now() + Duration::from_secs(600);
        loop {
            match operation.status {
                OperationStatus::Complete => {
                    return operation
                        .validation
                        .ok_or_else(|| Error::Invalid("missing validation result".into()));
                }
                OperationStatus::Failed => {
                    return Err(operation
                        .error
                        .ok_or_else(|| Error::Invalid("missing operation error".into()))?
                        .into());
                }
                OperationStatus::Running => {}
            }
            if Instant::now() >= deadline {
                return Err(Error::Invalid(
                    "spec preparation timed out; no job was submitted".into(),
                ));
            }
            std::thread::sleep(Duration::from_millis(100));
            let result = self.request(&Request::OperationsGet {
                protocol: Protocol::V1,
                request_id: request_id(),
                params: OperationGetParams {
                    operation_id: operation.operation_id,
                },
            })?;
            let ResultPayload::Validation(next) = result else {
                return Err(Error::Invalid("expected validation operation".into()));
            };
            operation = next;
        }
    }
}
fn exchange(reader: &mut BufReader<UnixStream>, request: &Request) -> Result<ResultPayload> {
    local::write_frame(reader.get_mut(), request)?;
    let bytes = local::read_frame(reader)?.ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "service disconnected")
    })?;
    decode_response(&bytes, request)
}

fn decode_response(bytes: &[u8], request: &Request) -> Result<ResultPayload> {
    let response: Response<ResultPayload> = serde_json::from_slice(bytes)?;
    match response {
        Response::Success {
            request_id, result, ..
        } if request_id == request.request_id() => Ok(result),
        Response::Failure {
            request_id, error, ..
        } if request_id == request.request_id() => Err(error.into()),
        _ => Err(Error::Invalid("response correlation mismatch".into())),
    }
}

fn replay_safe(request: &Request) -> bool {
    matches!(
        request,
        Request::ArtifactsExport { .. }
            | Request::ChartsQuery { .. }
            | Request::ReportsGet { .. }
            | Request::ReportsCards { .. }
            | Request::ReportsDecks { .. }
            | Request::ReportsRetry { .. }
            | Request::ReportsCancel { .. }
            | Request::GamesList { .. }
            | Request::GamesGet { .. }
            | Request::LogsPage { .. }
            | Request::IndexesEnsure { .. }
            | Request::WorkspaceGet { .. }
            | Request::JobsGet { .. }
            | Request::JobsProgress { .. }
            | Request::JobsList { .. }
            | Request::OperationsGet { .. }
            | Request::OperationsCancel { .. }
            | Request::JobsSubmit { .. }
            | Request::JobsPause { .. }
            | Request::JobsCancel { .. }
            | Request::JobsResume { .. }
    )
}
