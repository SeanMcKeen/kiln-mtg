//! Dedicated subscription connections. Polling never advances another
//! observer; reconnect replaces the snapshot rather than replaying UI intent.
use crate::{Client, Error, Result, local, request_id};
use kiln_protocol::workspace::{
    ErrorCode, EventTopic, EventsSubscribeParams, JobNotification, Protocol, Request, Response,
    ResultPayload, SubscriptionSnapshot,
};
use std::time::Duration;

#[derive(Debug)]
pub struct Subscription {
    client: Client,
    pub snapshot: SubscriptionSnapshot,
    frames: local::FrameReader,
    cursor: String,
    sequence: kiln_protocol::workspace::U64,
}
impl Client {
    pub fn into_subscription(mut self, params: EventsSubscribeParams) -> Result<Subscription> {
        if params.topic != EventTopic::Jobs || params.game.is_some() {
            return Err(Error::Invalid(
                "use into_log_subscription for selected game logs".into(),
            ));
        }
        let result = self.request(&Request::EventsSubscribe {
            protocol: Protocol::V1,
            request_id: request_id(),
            params,
        })?;
        let ResultPayload::Subscription(snapshot) = result else {
            return Err(Error::Invalid("expected subscription snapshot".into()));
        };
        self.reader
            .get_mut()
            .set_read_timeout(Some(Duration::from_millis(50)))?;
        let cursor = snapshot.cursor.clone();
        let sequence = snapshot.topic_sequence;
        Ok(Subscription {
            client: self,
            snapshot,
            frames: local::FrameReader::default(),
            cursor,
            sequence,
        })
    }
}
impl Subscription {
    /// Returns after one bounded socket read. None means no complete frame;
    /// partial frames remain buffered with their original assembly deadline.
    pub fn poll(&mut self) -> Result<Option<JobNotification>> {
        let bytes = match self.frames.poll(&mut self.client.reader)? {
            local::FramePoll::Pending => return Ok(None),
            local::FramePoll::Closed => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "subscription disconnected",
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
            return Err(Error::Invalid(
                "unexpected response in notification stream".into(),
            ));
        }
        let notification: JobNotification = serde_json::from_value(value)?;
        if notification.subscription_id != self.snapshot.subscription_id
            || notification.service_epoch != self.snapshot.service_epoch
            || notification.resource_revision != notification.job.revision
        {
            return Err(Error::Invalid(
                "notification scope/revision mismatch".into(),
            ));
        }
        if notification.topic_sequence <= self.sequence {
            return Ok(None);
        }
        self.sequence = notification.topic_sequence;
        self.cursor = notification.cursor.clone();
        Ok(Some(notification))
    }
    /// Fetch a new owner snapshot after disconnect/overflow or an epoch change.
    /// This never starts a service or resends job/seat mutations.
    pub fn reconnect(&mut self) -> Result<SubscriptionSnapshot> {
        let workspace = self.client.workspace.clone();
        let name = self.client.name.clone();
        let expected = self.client.descriptor.workspace_id;
        let client = Client::connect(&workspace, &name)?;
        if client.descriptor.workspace_id != expected {
            return Err(Error::Invalid("workspace identity changed".into()));
        }
        let new = match client.into_subscription(EventsSubscribeParams {
            topic: EventTopic::Jobs,
            cursor: Some(self.cursor.clone()),
            game: None,
        }) {
            Err(Error::Remote(error)) if error.code == ErrorCode::CursorExpired => {
                Client::connect(&workspace, &name)?.into_subscription(EventsSubscribeParams {
                    topic: EventTopic::Jobs,
                    cursor: None,
                    game: None,
                })?
            }
            result => result?,
        };
        *self = new;
        Ok(self.snapshot.clone())
    }
}
