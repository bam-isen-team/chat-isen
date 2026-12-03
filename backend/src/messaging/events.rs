//! In-process messaging events published after successful database commits.

use serde::Serialize;
use tokio::sync::broadcast;
use uuid::Uuid;

use super::handlers::{ConversationResponse, MessageResponse};

/// Maximum number of committed message events buffered for slow subscribers.
const MESSAGE_EVENT_CAPACITY: usize = 256;

/// A persisted message and the participants authorized to receive its event.
#[derive(Clone, Debug)]
pub(crate) struct MessageCreatedEvent {
    /// Conversation room where the message was committed.
    pub(crate) conversation_id: Uuid,
    /// Message representation sent to authorized WebSocket clients.
    pub(crate) message: MessageResponse,
    /// Whether this request inserted a new row instead of retrying an existing send.
    pub(crate) created: bool,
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
    /// Creation time of the message marker, used to reject stale client updates.
    pub(crate) message_created_at: String,
    /// Participant who acknowledged the message.
    pub(crate) user_id: Uuid,
    /// Receipt state recorded by the participant.
    pub(crate) kind: ReceiptKind,
    /// Timestamp assigned by PostgreSQL when the marker advanced.
    pub(crate) received_at: String,
    /// Conversation members present when the receipt was committed.
    pub(crate) recipient_ids: Vec<Uuid>,
}

/// One participant's durable delivery and read position in a conversation.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct ParticipantReceiptMarkers {
    /// Conversation containing these markers.
    pub(crate) conversation_id: Uuid,
    /// Participant whose markers are represented.
    pub(crate) user_id: Uuid,
    /// Highest message acknowledged as delivered.
    pub(crate) delivered: Option<ReceiptMarker>,
    /// Highest message acknowledged as read.
    pub(crate) read: Option<ReceiptMarker>,
}

/// Message position used to synchronize durable receipt markers.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct ReceiptMarker {
    /// Message at the marker position.
    pub(crate) message_id: Uuid,
    /// Creation time for stable ordering against locally loaded messages.
    pub(crate) message_created_at: String,
}

/// A conversation snapshot delivered to one participant after a metadata change.
#[derive(Clone, Debug)]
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
#[derive(Clone, Debug)]
pub(crate) struct ConversationRemovedEvent {
    /// Conversation room to leave.
    pub(crate) conversation_id: Uuid,
    /// User whose room access has ended.
    pub(crate) user_id: Uuid,
}

/// Presence transition scoped to connected users who share a conversation.
#[derive(Clone, Debug)]
pub(crate) struct PresenceUpdatedEvent {
    /// User whose connection count crossed zero.
    pub(crate) user_id: Uuid,
    /// Users authorized to receive this transition.
    pub(crate) recipient_ids: Vec<Uuid>,
    /// New state of the user.
    pub(crate) online: bool,
}

/// Event published by a messaging operation after its database transaction commits.
#[derive(Clone, Debug)]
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
