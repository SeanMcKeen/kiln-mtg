//! Typed local workbench client. Connection lifetime never owns a job.
use kiln_protocol::workspace::WorkspaceError;
#[cfg(unix)]
mod launch;
#[cfg(unix)]
mod log_subscriptions;
#[cfg(unix)]
mod subscriptions;
#[cfg(unix)]
pub use log_subscriptions::LogSubscription;
#[cfg(unix)]
pub use subscriptions::Subscription;
#[cfg(unix)]
pub mod local;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use launch::ServiceLauncher;
#[cfg(unix)]
pub use unix::Client;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("local transport: {0}")]
    Io(#[from] std::io::Error),
    #[error("local protocol: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Remote(#[from] WorkspaceError),
    #[error("{0}")]
    Invalid(String),
    #[error("workspace frame exceeds the configured byte limit")]
    FrameTooLarge,
    #[error("service changed during connection; reconnect")]
    ServiceChanged,
}
pub type Result<T> = std::result::Result<T, Error>;
pub fn request_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

impl Error {
    pub fn is_transport_unavailable(&self) -> bool {
        match self {
            Self::ServiceChanged => true,
            Self::Io(e) => matches!(
                e.kind(),
                std::io::ErrorKind::NotFound
                    | std::io::ErrorKind::ConnectionRefused
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::WouldBlock
            ),
            _ => false,
        }
    }
}
