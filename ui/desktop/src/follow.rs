//! Bounded native pull bridge for provisional owner logs. Slow windows expire;
//! rendering can never become backpressure on the simulation service.
use crate::bridge::{Desktop, error};
use kiln_client::Client;
use kiln_protocol::workspace::*;
use serde::Serialize;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
const BYTES: usize = 512 * 1024;
const ROWS: usize = 256;
#[derive(Default)]
struct Buffer {
    rows: VecDeque<LiveLogNotification>,
    bytes: usize,
    error: Option<WorkspaceError>,
}
impl Buffer {
    fn push(&mut self, row: LiveLogNotification) -> bool {
        if self.error.is_some() {
            return false;
        }
        let size = serde_json::to_vec(&row).map_or(BYTES + 1, |v| v.len());
        if self.rows.len() >= ROWS || size > BYTES.saturating_sub(self.bytes) {
            self.rows.clear();
            self.bytes = 0;
            self.error = Some(error(
                ErrorCode::CursorExpired,
                "Live preview overflowed; reconnect for future rows or open committed logs",
            ));
            return false;
        }
        self.bytes += size;
        self.rows.push_back(row);
        true
    }
}
pub(crate) struct Following {
    pub id: u64,
    stop: Arc<AtomicBool>,
    buffer: Arc<Mutex<Buffer>>,
}
impl Drop for Following {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
#[derive(Serialize)]
pub(crate) struct Started {
    pub stream_id: U64,
    pub snapshot: LiveLogSnapshot,
}
#[derive(Serialize)]
pub(crate) struct Batch {
    pub stream_id: U64,
    pub rows: Vec<LiveLogNotification>,
    pub error: Option<WorkspaceError>,
}
impl Desktop {
    pub fn follow_start(
        &self,
        generation: U64,
        run_id: Id,
        configuration: String,
        game_index: U64,
    ) -> Result<Started, WorkspaceError> {
        let root = self.selected(generation)?;
        if configuration.is_empty() || configuration.len() > 256 {
            return Err(error(
                ErrorCode::ValidationFailed,
                "choose a configuration name or ID",
            ));
        }
        let ticket = self.follow_generation.fetch_add(1, Ordering::AcqRel) + 1;
        let config_id = configuration
            .parse()
            .unwrap_or_else(|_| artifacts::configuration_id(run_id, &configuration));
        let client = Client::connect(&root, "kiln-desktop-live")
            .map_err(|e| error(ErrorCode::Internal, e.to_string()))?;
        let mut subscription = client
            .into_log_subscription(&artifacts::GameKey {
                run_id,
                config_id,
                game_index,
            })
            .map_err(|e| error(ErrorCode::Internal, e.to_string()))?;
        let snapshot = subscription.snapshot.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let buffer = Arc::new(Mutex::new(Buffer::default()));
        let active = Arc::clone(&stop);
        let incoming = Arc::clone(&buffer);
        let mut slot = self
            .follow
            .lock()
            .map_err(|_| error(ErrorCode::Internal, "live log lock failed"))?;
        if self.selection_epoch.load(Ordering::Acquire) != generation.0 {
            return Err(error(ErrorCode::OperationCancelled, "workspace changed"));
        }
        if ticket != self.follow_generation.load(Ordering::Acquire) {
            return Err(error(
                ErrorCode::OperationCancelled,
                "live log selection superseded",
            ));
        }
        std::thread::Builder::new().name("kiln-ui-live-logs".into()).spawn(move||{
   while !active.load(Ordering::Acquire){
    match subscription.poll(){
     Ok(None)=>{},
     Ok(Some(row))=>{let Ok(mut buffer)=incoming.lock()else{break;};if !buffer.push(row){break;}},
     Err(cause)=>{if let Ok(mut buffer)=incoming.lock(){buffer.rows.clear();buffer.bytes=0;buffer.error=Some(error(ErrorCode::CursorExpired,format!("Live preview disconnected: {cause}; discard provisional rows")));}break;}
    }
   }
  }).map_err(|e|error(ErrorCode::ResourceLimit,e.to_string()))?;
        *slot = Some(Following {
            id: ticket,
            stop,
            buffer,
        });
        Ok(Started {
            stream_id: ticket.into(),
            snapshot,
        })
    }
    pub fn follow_poll(&self, generation: U64, stream_id: U64) -> Result<Batch, WorkspaceError> {
        self.selected(generation)?;
        let slot = self
            .follow
            .lock()
            .map_err(|_| error(ErrorCode::Internal, "live log lock failed"))?;
        if self.selection_epoch.load(Ordering::Acquire) != generation.0 {
            return Err(error(ErrorCode::OperationCancelled, "workspace changed"));
        }
        let state = slot
            .as_ref()
            .filter(|state| state.id == stream_id.0)
            .ok_or_else(|| error(ErrorCode::OperationCancelled, "live log selection changed"))?;
        let mut buffer = state
            .buffer
            .lock()
            .map_err(|_| error(ErrorCode::Internal, "live log buffer lock failed"))?;
        let rows = buffer.rows.drain(..).collect();
        buffer.bytes = 0;
        Ok(Batch {
            stream_id,
            rows,
            error: buffer.error.clone(),
        })
    }
    pub fn follow_stop(&self, generation: U64, stream_id: U64) -> Result<(), WorkspaceError> {
        self.selected(generation)?;
        let mut slot = self
            .follow
            .lock()
            .map_err(|_| error(ErrorCode::Internal, "live log lock failed"))?;
        if slot.as_ref().is_some_and(|state| state.id == stream_id.0) {
            slot.take();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row() -> LiveLogNotification {
        let id: Id = "d86d389f-5e1a-4c62-986a-c57dd413c4dc".parse().expect("ID");
        LiveLogNotification {
            protocol: Protocol::V1,
            subscription_id: id,
            service_epoch: id,
            topic_sequence: 1.into(),
            game: artifacts::GameKey {
                run_id: id,
                config_id: id,
                game_index: 0.into(),
            },
            payload: LiveLogPayload::Began {
                attempt: LiveLogAttempt {
                    attempt_id: id,
                    retention: Retention::Detailed,
                    next_decision: 0.into(),
                    next_event: 0.into(),
                },
            },
        }
    }
    #[test]
    fn slow_preview_expires_and_discards_rows_without_affecting_another_buffer() {
        let mut slow = Buffer::default();
        let mut other = Buffer::default();
        for _ in 0..ROWS {
            assert!(slow.push(row()));
        }
        assert!(!slow.push(row()));
        assert!(slow.rows.is_empty());
        assert_eq!(slow.bytes, 0);
        assert_eq!(
            slow.error.as_ref().expect("expired").code,
            ErrorCode::CursorExpired
        );
        assert!(other.push(row()));
        assert_eq!(other.rows.len(), 1);
    }
    #[test]
    fn huge_row_expires_before_retaining_it() {
        let mut buffer = Buffer::default();
        let mut value = row();
        value.payload = LiveLogPayload::Row {
            attempt_id: value.subscription_id,
            category: LiveLogRowKind::Event,
            jsonl: "x".repeat(BYTES),
            committed: false,
        };
        assert!(!buffer.push(value));
        assert!(buffer.rows.is_empty());
    }
}
