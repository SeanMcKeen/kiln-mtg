//! Pinned TLS and bounded friend frames. No workspace owner or model access.
pub mod client;
#[cfg(feature = "profiles")]
pub mod profiles;
pub mod tls;
pub mod vault;
use kiln_protocol::workspace::{ErrorCode, WorkspaceError};
#[derive(thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("friend connection I/O failed")]
    Io(#[from] std::io::Error),
    #[error("friend TLS/WebSocket connection failed")]
    Socket(#[from] tokio_tungstenite::tungstenite::Error),
    #[error("friend request rejected")]
    Command(WorkspaceError),
}
pub type Result<T> = std::result::Result<T, Error>;
pub fn transport_error() -> WorkspaceError {
    WorkspaceError::new(
        ErrorCode::Internal,
        "friend transport failed; retain the original credentials and request key",
    )
}

impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FriendTransportError([REDACTED])")
    }
}

#[cfg(feature = "guest")]
pub mod guest;
