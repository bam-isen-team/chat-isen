//! In-process messaging events published after successful database commits.

use tokio::sync::broadcast;
use uuid::Uuid;

use super::handlers::MessageResponse;

/// Maximum number of committed message events buffered for slow subscribers.
const MESSAGE_EVENT_CAPACITY: usize = 256;

/// A persisted message and the participants authorized to receive its event.
#[derive(Clone, Debug)]
pub(crate) struct MessageCreatedEvent {
    /// Conversation room where the message was committed.
    pub(crate) conversation_id: Uuid,
    /// Message representation sent to authorized WebSocket clients.
    pub(crate) message: MessageResponse,
    /// Conversation members present when the message was committed.
    pub(crate) recipient_ids: Vec<Uuid>,
}

/// Kind of per-participant message receipt persisted by the messaging module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReceiptKind {
    /// The participant's client received the message.
    Delivered,
    /// The participant opened and read the message.
    Read,
}

/// A persisted delivery or read marker for one conversation participant.
#[derive(Clone, Debug)]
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

/// Event published by a messaging operation after its database transaction commits.
#[derive(Clone, Debug)]
pub(crate) enum MessagingEvent {
    /// A new message is available to conversation participants.
    MessageCreated(MessageCreatedEvent),
    /// A participant's delivery or read marker advanced.
    ReceiptUpdated(MessageReceiptEvent),
}

/// Cloneable publisher and subscriber contract for messaging events.
///
/// This first in-process event bus supports the single backend instance shown
/// in the current architecture. A shared broker can replace it if the service
/// later runs multiple instances.
#[derive(Clone)]
pub(crate) struct MessagingEventBus {
    /// Sender shared by messaging services and WebSocket connections.
    sender: broadcast::Sender<MessagingEvent>,
}

impl Default for MessagingEventBus {
    /// Create an event bus with a bounded buffer for the latest messages.
    fn default() -> Self {
        let (sender, _) = broadcast::channel(MESSAGE_EVENT_CAPACITY);
        Self { sender }
    }
}

impl MessagingEventBus {
    /// Subscribe a WebSocket connection to committed messaging events.
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<MessagingEvent> {
        self.sender.subscribe()
    }

    /// Publish an event without failing the already-committed message request.
    ///
    /// Returns `false` when there are no active subscribers; persistence has
    /// already succeeded and HTTP or WebSocket delivery can continue normally.
    pub(crate) fn publish(&self, event: MessagingEvent) -> bool {
        self.sender.send(event).is_ok()
    }
}
