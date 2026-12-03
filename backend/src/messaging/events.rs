//! Messaging events sent to local WebSocket connections and optional Redis peers.

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc};
use uuid::Uuid;

use crate::redis_bus::RedisRuntime;

use super::handlers::{ConversationResponse, MessageResponse};

/// Maximum number of messaging events buffered for slow local subscribers.
const MESSAGE_EVENT_CAPACITY: usize = 256;
/// Maximum local events waiting to be published while Redis is responsive.
const REDIS_PUBLISH_QUEUE_CAPACITY: usize = 256;
/// Shared Pub/Sub channel consumed by all backend instances.
const REDIS_EVENTS_CHANNEL: &str = "chat-isen:events";
/// Delay before retrying a failed Redis subscription.
const REDIS_SUBSCRIBE_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(2);

/// A persisted message and the participants authorized to receive its event.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct MessageCreatedEvent {
    /// Conversation room where the message was committed.
    pub(crate) conversation_id: Uuid,
    /// Message representation sent to authorized WebSocket clients.
    pub(crate) message: MessageResponse,
    /// Conversation members present when the message was committed.
    pub(crate) recipient_ids: Vec<Uuid>,
}

/// Kind of per-participant message receipt persisted by the messaging module.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReceiptKind {
    /// The participant's client received the message.
    Delivered,
    /// The participant opened and read the message.
    Read,
}

/// A persisted delivery or read marker for one conversation participant.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct MessageReceiptEvent {
    /// Conversation room where the receipt was recorded.
    pub(crate) conversation_id: Uuid,
    /// Message the participant has now delivered or read through.
    pub(crate) message_id: Uuid,
    /// Participant who acknowledged the message.
    pub(crate) user_id: Uuid,
    /// Receipt state recorded by the participant.
    pub(crate) kind: ReceiptKind,
    /// Timestamp assigned by PostgreSQL when the marker advanced.
    pub(crate) received_at: String,
    /// Conversation members present when the receipt was committed.
    pub(crate) recipient_ids: Vec<Uuid>,
}

/// A conversation snapshot delivered to one participant after a metadata change.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct ConversationChangedEvent {
    /// Conversation room affected by the change.
    pub(crate) conversation_id: Uuid,
    /// User who should receive this event.
    pub(crate) user_id: Uuid,
    /// Event discriminator (`conversation:created` or `conversation:updated`).
    pub(crate) created: bool,
    /// Recipient-specific response matching GET /conversations/{id}.
    pub(crate) conversation: ConversationResponse,
}

/// A participant removal or conversation deletion notification.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct ConversationRemovedEvent {
    /// Conversation room to leave.
    pub(crate) conversation_id: Uuid,
    /// User whose room access has ended.
    pub(crate) user_id: Uuid,
}

/// Presence transition scoped to connected users who share a conversation.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct PresenceUpdatedEvent {
    /// User whose connection count crossed zero.
    pub(crate) user_id: Uuid,
    /// Users authorized to receive this transition.
    pub(crate) recipient_ids: Vec<Uuid>,
    /// New state of the user.
    pub(crate) online: bool,
}

/// Ephemeral typing state broadcast to the other participants in one room.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct TypingUpdatedEvent {
    /// Conversation room where the participant is typing.
    pub(crate) conversation_id: Uuid,
    /// Authenticated participant whose typing state changed.
    pub(crate) user_id: Uuid,
    /// Other conversation participants authorized to receive the state.
    pub(crate) recipient_ids: Vec<Uuid>,
    /// Whether the participant started or stopped typing.
    pub(crate) is_typing: bool,
}

/// Event consumed by local WebSocket connections and optionally relayed through Redis.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", content = "event", rename_all = "snake_case")]
pub(crate) enum MessagingEvent {
    /// A new message is available to conversation participants.
    MessageCreated(MessageCreatedEvent),
    /// A participant's delivery or read marker advanced.
    ReceiptUpdated(MessageReceiptEvent),
    /// A conversation was created or its metadata/membership changed.
    ConversationChanged(ConversationChangedEvent),
    /// A conversation membership ended or the conversation was deleted.
    ConversationRemoved(ConversationRemovedEvent),
    /// A user's online state changed.
    PresenceUpdated(PresenceUpdatedEvent),
    /// A participant's ephemeral typing state changed.
    TypingUpdated(TypingUpdatedEvent),
}

/// One Redis message tagged with its originating backend instance.
#[derive(Debug, Deserialize, Serialize)]
struct RedisEventEnvelope {
    /// Origin used to suppress the event's echo back to its publisher.
    origin: Uuid,
    /// Application event delivered to local WebSocket connections.
    event: MessagingEvent,
}

/// Cloneable publisher and subscriber contract for messaging events.
#[derive(Clone)]
pub(crate) struct MessagingEventBus {
    /// Sender shared by messaging services and WebSocket connections.
    sender: broadcast::Sender<MessagingEvent>,
    /// Bounded queue for cross-instance publications, absent when Redis is off.
    redis_publisher: Option<mpsc::Sender<MessagingEvent>>,
}

impl MessagingEventBus {
    /// Create the local event bus and start Redis publisher/subscriber tasks.
    pub(crate) fn new(redis: RedisRuntime) -> Self {
        let (sender, _) = broadcast::channel(MESSAGE_EVENT_CAPACITY);
        let instance_id = Uuid::new_v4();
        let redis_publisher = redis.client().map(|client| {
            let (publisher, receiver) = mpsc::channel(REDIS_PUBLISH_QUEUE_CAPACITY);
            tokio::spawn(publish_redis_events(receiver, redis.clone(), instance_id));
            tokio::spawn(subscribe_to_redis_events(
                client,
                redis,
                sender.clone(),
                instance_id,
            ));
            publisher
        });

        Self {
            sender,
            redis_publisher,
        }
    }

    /// Subscribe a WebSocket connection to committed messaging events.
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<MessagingEvent> {
        self.sender.subscribe()
    }

    /// Publish locally immediately and queue the event for cross-instance delivery.
    ///
    /// Returns `false` when there are no active subscribers; persistence has
    /// already succeeded and HTTP or WebSocket delivery can continue normally.
    pub(crate) fn publish(&self, event: MessagingEvent) -> bool {
        if let Some(redis_publisher) = &self.redis_publisher
            && let Err(error) = redis_publisher.try_send(event.clone())
        {
            tracing::warn!(
                error = %error,
                "could not queue a realtime event for Redis publication"
            );
        }
        self.sender.send(event).is_ok()
    }
}

/// Publish queued local events to Redis without blocking messaging requests.
async fn publish_redis_events(
    mut receiver: mpsc::Receiver<MessagingEvent>,
    redis: RedisRuntime,
    instance_id: Uuid,
) {
    while let Some(event) = receiver.recv().await {
        // Presence remains local because connection counts are currently
        // process-scoped; sharing these transitions could report a false offline
        // state while the user is still connected to another backend instance.
        if !is_redis_relayable(&event) {
            continue;
        }

        let envelope = RedisEventEnvelope {
            origin: instance_id,
            event,
        };
        let payload = match serde_json::to_string(&envelope) {
            Ok(payload) => payload,
            Err(error) => {
                tracing::error!(cause = %error, "could not serialize a realtime event for Redis");
                continue;
            }
        };
        if !redis.publish(REDIS_EVENTS_CHANNEL, &payload).await {
            tracing::warn!("could not publish a realtime event through Redis");
        }
    }
}

/// Subscribe to the shared Redis channel and forward remote events locally.
async fn subscribe_to_redis_events(
    client: redis::Client,
    redis: RedisRuntime,
    local_events: broadcast::Sender<MessagingEvent>,
    instance_id: Uuid,
) {
    loop {
        let mut subscriber = match client.get_async_pubsub().await {
            Ok(subscriber) => subscriber,
            Err(error) => {
                redis.mark_subscriber_available(false);
                tracing::warn!(
                    error_kind = ?error.kind(),
                    "could not connect the Redis subscriber; retrying"
                );
                tokio::time::sleep(REDIS_SUBSCRIBE_RETRY_DELAY).await;
                continue;
            }
        };
        if let Err(error) = subscriber.subscribe(REDIS_EVENTS_CHANNEL).await {
            redis.mark_subscriber_available(false);
            tracing::warn!(
                error_kind = ?error.kind(),
                "could not subscribe to the Redis events channel; retrying"
            );
            tokio::time::sleep(REDIS_SUBSCRIBE_RETRY_DELAY).await;
            continue;
        }

        redis.mark_subscriber_available(true);
        tracing::info!("subscribed to Redis realtime events");
        let mut messages = subscriber.on_message();
        while let Some(message) = messages.next().await {
            let payload = match message.get_payload::<String>() {
                Ok(payload) => payload,
                Err(error) => {
                    tracing::warn!(
                        error_kind = ?error.kind(),
                        "ignoring a Redis realtime event with an invalid payload"
                    );
                    continue;
                }
            };
            match decode_redis_event(&payload, instance_id) {
                Ok(Some(event)) => {
                    // This is a remote event. Publishing directly to the local
                    // broadcast sender prevents it from being sent back to Redis.
                    let _ = local_events.send(event);
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(
                        cause = %error,
                        "ignoring an invalid Redis realtime event"
                    );
                }
            }
        }

        redis.mark_subscriber_available(false);
        tracing::warn!("Redis realtime subscription ended; reconnecting");
        tokio::time::sleep(REDIS_SUBSCRIBE_RETRY_DELAY).await;
    }
}

/// Decode an event and suppress self-echoes from Redis Pub/Sub.
fn decode_redis_event(
    payload: &str,
    instance_id: Uuid,
) -> Result<Option<MessagingEvent>, serde_json::Error> {
    let envelope: RedisEventEnvelope = serde_json::from_str(payload)?;
    Ok((envelope.origin != instance_id).then_some(envelope.event))
}

/// Presence aggregation is process-local and cannot yet be relayed safely.
fn is_redis_relayable(event: &MessagingEvent) -> bool {
    !matches!(event, MessagingEvent::PresenceUpdated(_))
}

#[cfg(test)]
mod tests {
    use super::{
        MessageReceiptEvent, MessagingEvent, MessagingEventBus, ReceiptKind, RedisEventEnvelope,
        decode_redis_event, is_redis_relayable,
    };
    use crate::redis_bus::RedisRuntime;
    use rstest::rstest;
    use uuid::Uuid;

    fn receipt_event() -> MessagingEvent {
        MessagingEvent::ReceiptUpdated(MessageReceiptEvent {
            conversation_id: Uuid::from_u128(1),
            message_id: Uuid::from_u128(2),
            user_id: Uuid::from_u128(3),
            kind: ReceiptKind::Read,
            received_at: "2026-01-02T03:04:05Z".to_owned(),
            recipient_ids: vec![Uuid::from_u128(3), Uuid::from_u128(4)],
        })
    }

    #[rstest]
    fn round_trips_a_receipt_event_through_the_redis_envelope() {
        let instance_id = Uuid::from_u128(42);
        let envelope = RedisEventEnvelope {
            origin: Uuid::from_u128(7),
            event: receipt_event(),
        };
        let payload = serde_json::to_string(&envelope).expect("serialize Redis envelope");

        let event = decode_redis_event(&payload, instance_id)
            .expect("valid Redis envelope")
            .expect("event from a different instance");
        let MessagingEvent::ReceiptUpdated(receipt) = event else {
            panic!("expected receipt event");
        };
        assert_eq!(receipt.conversation_id, Uuid::from_u128(1));
        assert_eq!(receipt.message_id, Uuid::from_u128(2));
        assert_eq!(receipt.kind, ReceiptKind::Read);
        assert_eq!(
            receipt.recipient_ids,
            vec![Uuid::from_u128(3), Uuid::from_u128(4)]
        );
    }

    #[rstest]
    fn discards_an_event_published_by_the_same_instance() {
        let instance_id = Uuid::from_u128(42);
        let envelope = RedisEventEnvelope {
            origin: instance_id,
            event: receipt_event(),
        };
        let payload = serde_json::to_string(&envelope).expect("serialize Redis envelope");

        assert!(
            decode_redis_event(&payload, instance_id)
                .expect("valid Redis envelope")
                .is_none()
        );
    }

    #[rstest]
    fn does_not_relay_process_local_presence_events() {
        let event = MessagingEvent::PresenceUpdated(super::PresenceUpdatedEvent {
            user_id: Uuid::from_u128(1),
            recipient_ids: vec![Uuid::from_u128(2)],
            online: false,
        });

        assert!(!is_redis_relayable(&event));
        assert!(is_redis_relayable(&receipt_event()));
    }

    #[rstest]
    fn relays_typing_state_through_redis() {
        let event = MessagingEvent::TypingUpdated(super::TypingUpdatedEvent {
            conversation_id: Uuid::from_u128(1),
            user_id: Uuid::from_u128(2),
            recipient_ids: vec![Uuid::from_u128(3)],
            is_typing: true,
        });

        assert!(is_redis_relayable(&event));
    }

    #[rstest]
    #[tokio::test]
    async fn keeps_local_event_delivery_when_redis_is_disabled() {
        let redis = RedisRuntime::new(None).expect("disabled Redis runtime");
        let bus = MessagingEventBus::new(redis);
        let mut receiver = bus.subscribe();

        assert!(bus.publish(receipt_event()));
        let received = receiver.recv().await.expect("locally published event");
        assert!(matches!(received, MessagingEvent::ReceiptUpdated(_)));
    }
}
