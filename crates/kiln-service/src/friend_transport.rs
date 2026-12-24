//! Explicit per-session LAN listener. No workspace owner envelope is accepted.
use crate::friend_data::FriendClient;
use kiln_friends::tls::{self, HostIdentity};
use kiln_protocol::workspace::*;
use std::{
    collections::BTreeMap,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::Duration,
};
mod peer;
#[cfg(test)]
mod tests;
struct Hosted {
    info: FriendHostingInfo,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
impl Hosted {
    fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
impl Drop for Hosted {
    fn drop(&mut self) {
        self.stop();
    }
}
pub(crate) struct Manager {
    data: FriendClient,
    identity: EngineIdentity,
    active: BTreeMap<Id, Hosted>,
    receipts: BTreeMap<String, (String, FriendHostingInfo)>,
}
fn invalid(text: &str) -> WorkspaceError {
    WorkspaceError::new(ErrorCode::ValidationFailed, text)
}
fn failed(text: &str) -> WorkspaceError {
    WorkspaceError::new(ErrorCode::ResourceLimit, text)
}
impl Manager {
    pub(crate) fn new(data: FriendClient, identity: EngineIdentity) -> Self {
        Self {
            data,
            identity,
            active: BTreeMap::new(),
            receipts: BTreeMap::new(),
        }
    }
    pub(crate) fn prior(
        &self,
        p: &FriendListenParams,
    ) -> Result<Option<FriendHostingInfo>, WorkspaceError> {
        if p.idempotency_key.is_empty() || p.idempotency_key.len() > 256 {
            return Err(invalid("hosting request key must be 1–256 bytes"));
        }
        let digest = serde_json::to_string(p).map_err(|_| invalid("invalid hosting request"))?;
        match self.receipts.get(&p.idempotency_key) {
            Some((saved, info)) if saved == &digest => Ok(Some(info.clone())),
            Some(_) => Err(WorkspaceError::new(
                ErrorCode::IdempotencyConflict,
                "hosting key names another request",
            )),
            None => Ok(None),
        }
    }
    fn reap(&mut self) {
        let ended = self
            .active
            .iter()
            .filter_map(|(id, host)| {
                host.thread
                    .as_ref()
                    .is_none_or(JoinHandle::is_finished)
                    .then_some(*id)
            })
            .collect::<Vec<_>>();
        for id in ended {
            self.active.remove(&id);
        }
    }
    pub(crate) fn start(
        &mut self,
        p: &FriendListenParams,
    ) -> Result<FriendHostingInfo, WorkspaceError> {
        if let Some(info) = self.prior(p)? {
            return Ok(info);
        }
        self.reap();
        self.data.check_ready()?;
        if self.active.contains_key(&p.session_id) {
            return Err(WorkspaceError::new(
                ErrorCode::InvalidTransition,
                "session is already hosted; query its status",
            ));
        }
        if self.active.len() >= 4 || self.receipts.len() >= 1024 {
            return Err(failed("hosting listener/receipt limit reached"));
        }
        let address: SocketAddr = p
            .bind_address
            .parse()
            .map_err(|_| invalid("enter a numeric IP address and port"))?;
        tls::validate_address(address).map_err(|_| {
            invalid(
                "choose one unicast or loopback address; wildcard/scoped addresses are unavailable",
            )
        })?;
        let listener = std::net::TcpListener::bind(address)
            .map_err(|_| failed("cannot bind hosting address; verify this interface and port"))?;
        listener
            .set_nonblocking(true)
            .map_err(|_| failed("cannot configure listener"))?;
        let address = listener
            .local_addr()
            .map_err(|_| failed("cannot read hosting address"))?;
        let identity = HostIdentity::generate(address.ip())
            .map_err(|_| failed("cannot generate private hosting identity"))?;
        let info = FriendHostingInfo {
            hosting_id: Id::from_uuid(uuid::Uuid::new_v4()).expect("id"),
            session_id: p.session_id,
            address: address.to_string(),
            root_certificate: identity.root_certificate,
            root_sha256: identity.root_sha256,
            ephemeral_identity: true,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let context = Arc::new(peer::Context {
            info: info.clone(),
            identity: self.identity.clone(),
            data: self.data.clone(),
            stop: Arc::clone(&stop),
            tls: tokio_rustls::TlsAcceptor::from(identity.config),
        });
        let (ready, started) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("kiln-friend-lan".into())
            .spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    let _ = ready.send(false);
                    return;
                };
                runtime.block_on(async move {
                    let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
                        let _ = ready.send(false);
                        return;
                    };
                    let _ = ready.send(true);
                    peer::listen(listener, context).await;
                });
            })
            .map_err(|_| failed("cannot start hosting worker"))?;
        let mut hosted = Hosted {
            info: info.clone(),
            stop,
            thread: Some(thread),
        };
        if started.recv_timeout(Duration::from_secs(3)) != Ok(true) {
            hosted.stop();
            return Err(failed("hosting worker did not start"));
        }
        self.receipts.insert(
            p.idempotency_key.clone(),
            (
                serde_json::to_string(p).map_err(|_| invalid("invalid hosting request"))?,
                info.clone(),
            ),
        );
        self.active.insert(p.session_id, hosted);
        Ok(info)
    }
    pub(crate) fn status(&mut self, session_id: Id) -> FriendHostStatus {
        self.reap();
        FriendHostStatus {
            kind: FriendHostStatusKind::FriendHostStatus,
            session_id,
            hosting: self.active.get(&session_id).map(|h| h.info.clone()),
        }
    }
    pub(crate) fn stop(
        &mut self,
        p: &FriendListenStopParams,
    ) -> Result<FriendHostStatus, WorkspaceError> {
        self.reap();
        if let Some(host) = self.active.get(&p.session_id)
            && host.info.hosting_id != p.hosting_id
        {
            return Err(WorkspaceError::new(
                ErrorCode::RevisionConflict,
                "hosting instance changed; refresh before stopping",
            ));
        }
        self.active.remove(&p.session_id);
        Ok(self.status(p.session_id))
    }
    pub(crate) fn active_count(&mut self) -> usize {
        self.reap();
        self.active.len()
    }
    pub(crate) fn stop_all(&mut self) {
        self.active.clear();
    }
}
impl Drop for Manager {
    fn drop(&mut self) {
        self.stop_all();
    }
}
