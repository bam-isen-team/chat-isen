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

/// Cloneable publisher and subscriber contract for messaging events.
///
/// This first in-process event bus supports the single backend instance shown
/// in the current architecture. A shared broker can replace it if the service
/// later runs multiple instances.
#[derive(Clone)]
pub(crate) struct MessageEventBus {
    /// Sender shared by the messaging use cases and WebSocket connections.
    sender: broadcast::Sender<MessageCreatedEvent>,
}

impl Default for MessageEventBus {
    /// Create an event bus with a bounded buffer for the latest messages.
    fn default() -> Self {
        let (sender, _) = broadcast::channel(MESSAGE_EVENT_CAPACITY);
        Self { sender }
    }
}

impl MessageEventBus {
    /// Subscribe a WebSocket connection to committed message events.
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<MessageCreatedEvent> {
        self.sender.subscribe()
    }

    /// Publish an event without failing the already-committed message request.
    ///
    /// Returns `false` when there are no active subscribers; persistence has
    /// already succeeded and HTTP or WebSocket delivery can continue normally.
    pub(crate) fn publish(&self, event: MessageCreatedEvent) -> bool {
        self.sender.send(event).is_ok()
    }
}
