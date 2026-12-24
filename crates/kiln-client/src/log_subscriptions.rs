//! Owner-only selected-game original logs on a dedicated connection.
use crate::{Client, Error, Result, local, request_id};
use kiln_protocol::workspace::{
    EventTopic, EventsSubscribeParams, LiveLogAttempt, LiveLogEndStatus, LiveLogNotification,
    LiveLogPayload, LiveLogRowKind, LiveLogSnapshot, Protocol, Request, Response, ResultPayload,
    U64, artifacts::GameKey,
};
use std::time::Duration;

#[derive(Debug)]
pub struct LogSubscription {
    client: Client,
    pub snapshot: LiveLogSnapshot,
    frames: local::FrameReader,
    sequence: U64,
    active: Option<LiveLogAttempt>,
    invalid: bool,
}
impl Client {
    /// There is no provisional history replay. Snapshot offsets identify the
    /// first future rows; fetch committed history via logs.page after adoption.
    pub fn into_log_subscription(mut self, game: &GameKey) -> Result<LogSubscription> {
        let result = self.request(&Request::EventsSubscribe {
            protocol: Protocol::V1,
            request_id: request_id(),
            params: EventsSubscribeParams {
                topic: EventTopic::GameLogs,
                cursor: None,
                game: Some(game.clone()),
            },
        })?;
        let ResultPayload::LiveLogs(snapshot) = result else {
            return Err(Error::Invalid("expected live log snapshot".into()));
        };
        if snapshot.game != *game
            || snapshot.service_epoch != self.descriptor.service_epoch
            || snapshot.topic_sequence != U64(0)
        {
            return Err(Error::Invalid("live log snapshot scope mismatch".into()));
        }
        self.reader
            .get_mut()
            .set_read_timeout(Some(Duration::from_millis(50)))?;
        Ok(LogSubscription {
            client: self,
            frames: local::FrameReader::default(),
            sequence: snapshot.topic_sequence,
            active: snapshot.attempt.clone(),
            invalid: false,
            snapshot,
        })
    }
}
impl LogSubscription {
    /// Any error invalidates the provisional view. Discard its rows before
    /// reconnecting. None only means that no complete frame is available yet.
    pub fn poll(&mut self) -> Result<Option<LiveLogNotification>> {
        if self.invalid {
            return Err(Error::Invalid(
                "discard provisional logs and reconnect before polling again".into(),
            ));
        }
        let result = self.poll_frame();
        self.invalid = result.is_err();
        result
    }

    fn poll_frame(&mut self) -> Result<Option<LiveLogNotification>> {
        let bytes = match self.frames.poll(&mut self.client.reader)? {
            local::FramePoll::Pending => return Ok(None),
            local::FramePoll::Closed => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "live log subscription disconnected",
                )
                .into());
            }
            local::FramePoll::Frame(bytes) => bytes,
        };
        let value: serde_json::Value = serde_json::from_slice(&bytes)?;
        if value.get("error").is_some() {
            let response: Response<ResultPayload> = serde_json::from_value(value)?;
            if let Response::Failure { error, .. } = response {
                return Err(error.into());
            }
            return Err(Error::Invalid("unexpected live log response".into()));
        }
        let notification: LiveLogNotification = serde_json::from_value(value)?;
        if notification.subscription_id != self.snapshot.subscription_id
            || notification.service_epoch != self.snapshot.service_epoch
            || notification.game != self.snapshot.game
            || Some(notification.topic_sequence.0) != self.sequence.0.checked_add(1)
        {
            return Err(Error::Invalid(
                "live log notification scope/sequence mismatch".into(),
            ));
        }
        self.accept(&notification.payload)?;
        self.sequence = notification.topic_sequence;
        Ok(Some(notification))
    }

    fn accept(&mut self, payload: &LiveLogPayload) -> Result<()> {
        match payload {
            LiveLogPayload::Began { attempt } => {
                if self.active.is_some()
                    || attempt.next_decision != U64(0)
                    || attempt.next_event != U64(0)
                {
                    return Err(Error::Invalid("unexpected live log attempt start".into()));
                }
                self.active = Some(attempt.clone());
            }
            LiveLogPayload::Row {
                attempt_id,
                category,
                jsonl,
                committed,
            } => {
                let active = self
                    .active
                    .as_mut()
                    .ok_or_else(|| Error::Invalid("live row has no active attempt".into()))?;
                if *committed
                    || active.attempt_id != *attempt_id
                    || jsonl.len() > 1024 * 1024
                    || !jsonl.ends_with('\n')
                {
                    return Err(Error::Invalid("invalid provisional live row".into()));
                }
                let (offset, field, format) = match category {
                    LiveLogRowKind::Decision => (
                        &mut active.next_decision,
                        "choice_offset",
                        "kiln-decision/1",
                    ),
                    LiveLogRowKind::Event => {
                        if active.retention != kiln_protocol::workspace::Retention::Detailed {
                            return Err(Error::Invalid(
                                "compact live capture contains an event row".into(),
                            ));
                        }
                        (&mut active.next_event, "seq", "kiln-log/1")
                    }
                };
                let row: serde_json::Value = serde_json::from_str(jsonl)?;
                let expected = offset.0.to_string();
                if row.get("format").and_then(|v| v.as_str()) != Some(format)
                    || row.get(field).and_then(|v| v.as_str()) != Some(expected.as_str())
                {
                    return Err(Error::Invalid(
                        "original live row sequence/format mismatch".into(),
                    ));
                }
                offset.0 = offset
                    .0
                    .checked_add(1)
                    .ok_or_else(|| Error::Invalid("live row sequence overflow".into()))?;
            }
            LiveLogPayload::Ended {
                attempt_id,
                status,
                bundle_hash,
                saved_attempt,
            } => {
                if self.active.as_ref().map(|a| a.attempt_id) != Some(*attempt_id) {
                    return Err(Error::Invalid("unexpected live log attempt end".into()));
                }
                let valid = match status {
                    LiveLogEndStatus::Committed | LiveLogEndStatus::Failed => {
                        bundle_hash.as_ref().is_some_and(|s| {
                            s.len() == 64
                                && s.bytes()
                                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                        }) && saved_attempt.is_none()
                    }
                    LiveLogEndStatus::Superseded => {
                        bundle_hash.is_none() && saved_attempt.is_some_and(|id| id != *attempt_id)
                    }
                    LiveLogEndStatus::Abandoned => bundle_hash.is_none() && saved_attempt.is_none(),
                };
                if !valid {
                    return Err(Error::Invalid("inconsistent live log end status".into()));
                }
                self.active = None;
            }
        }
        Ok(())
    }

    /// Always replaces the preview, never starts a service or repeats a job.
    pub fn reconnect(&mut self) -> Result<LiveLogSnapshot> {
        let client = Client::connect(&self.client.workspace, &self.client.name)?;
        if client.descriptor.workspace_id != self.client.descriptor.workspace_id {
            return Err(Error::Invalid("workspace identity changed".into()));
        }
        *self = client.into_log_subscription(&self.snapshot.game)?;
        Ok(self.snapshot.clone())
    }
}
