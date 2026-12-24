//! Local service lifetime and orchestration. Desktop and terminal clients
//! hold connections only; the service owns workspace guards and worker pools.
#[cfg(unix)]
mod observers;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::serve;

#[cfg(unix)]
pub mod friend_controls;

#[cfg(unix)]
pub mod friend_data;

#[cfg(unix)]
mod friend_transport;
