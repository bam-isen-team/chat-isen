//! Messaging business operations shared by HTTP and WebSocket entry points.

use uuid::Uuid;

use crate::{auth::identity::AuthIdentity, error::AppError, state::AppState};

use super::{
    events::{
        MessageCreatedEvent, MessageReceiptEvent, MessagingEvent, ParticipantReceiptMarkers,
        ReceiptKind, TypingUpdatedEvent,
    },
    handlers::{MESSAGE_CONTENT_MAX, db_error, ensure_participant, validate_identity},
    repository,
};

/// Validate, persist, and publish a message created by an authenticated user.
///
/// Both REST and WebSocket clients call this use case, so message validation,
/// membership checks, persistence, and event publication remain consistent.
/// The event is published only after the database transaction commits.
///
/// # Errors
/// Returns `400` for blank or overlong content, `401` for an invalid or stale
/// access token, `403` for a non-participant, and `500` for database failures.
pub(crate) async fn send_message(
    state: &AppState,
    identity: AuthIdentity,
    conversation_id: Uuid,
    content: &str,
    client_message_id: Option<Uuid>,
) -> Result<MessageCreatedEvent, AppError> {
    validate_identity(state, identity).await?;
    let content = content.trim();
    if content.is_empty() || content.chars().count() > MESSAGE_CONTENT_MAX {
        return Err(AppError::Validation(format!(
            "content must contain 1 to {MESSAGE_CONTENT_MAX} characters"
        )));
    }

    let db_timer = state.metrics.time_db_operation("message_persist");
    let persisted = repository::persist_message(
        state,
        identity.user_id,
        conversation_id,
        content,
        client_message_id,
    )
    .await;
    drop(db_timer);
    let (message, recipient_ids, created) = persisted?;
    let event = MessageCreatedEvent {
        conversation_id,
        message,
        created,
        recipient_ids,
    };
    if created {
        state.metrics.record_message_sent();
        let _has_active_subscribers = state
            .messaging_events
            .publish(MessagingEvent::MessageCreated(event.clone()));
    }
    Ok(event)
}

/// Persist a delivery or read receipt and publish it when a marker advances.
///
/// Receipt updates are monotonic within a conversation. A repeated or older
/// acknowledgement is idempotent and produces no duplicate event.
///
/// # Errors
/// Returns `400` for an invalid message acknowledgement, `401` for an invalid
/// or stale access token, `403` for a non-participant, and `500` for database
/// failures.
pub(crate) async fn record_receipt(
    state: &AppState,
    identity: AuthIdentity,
    conversation_id: Uuid,
    message_id: Uuid,
    kind: ReceiptKind,
) -> Result<Option<MessageReceiptEvent>, AppError> {
    validate_identity(state, identity).await?;
    let event =
        repository::update_receipt(state, identity.user_id, conversation_id, message_id, kind)
            .await?;
    if let Some(event) = event.as_ref() {
        let _has_active_subscribers = state
            .messaging_events
            .publish(MessagingEvent::ReceiptUpdated(event.clone()));
    }
    Ok(event)
}

/// Publish an ephemeral typing state to the other authorized room members.
///
/// The caller's current token version and conversation membership are checked
/// for every update. Typing state is not persisted.
pub(crate) async fn publish_typing(
    state: &AppState,
    identity: AuthIdentity,
    conversation_id: Uuid,
    is_typing: bool,
) -> Result<(), AppError> {
    validate_identity(state, identity).await?;
    let client = state
        .pool
        .get()
        .await
        .map_err(|error| db_error(error, "checking out a database connection"))?;
    let rows = client
        .query(
            "SELECT user_id FROM conversation_participants \
             WHERE conversation_id = $1 ORDER BY user_id",
            &[&conversation_id],
        )
        .await
        .map_err(|error| db_error(error, "checking conversation membership for typing"))?;
    let mut recipient_ids: Vec<Uuid> = rows.iter().map(|row| row.get("user_id")).collect();
    if !recipient_ids.contains(&identity.user_id) {
        return Err(AppError::Forbidden);
    }
    recipient_ids.retain(|user_id| *user_id != identity.user_id);

    let _has_active_subscribers = state
        .messaging_events
        .publish(MessagingEvent::TypingUpdated(TypingUpdatedEvent {
            conversation_id,
            user_id: identity.user_id,
            recipient_ids,
            is_typing,
        }));
    Ok(())
}

/// Load all conversation rooms the authenticated user may join.
///
/// WebSocket reconnects use this result to restore authorized subscriptions.
///
/// # Errors
/// Returns `401` for an invalid or stale access token and `500` for database
/// failures.
pub(crate) async fn list_user_conversation_ids(
    state: &AppState,
    identity: AuthIdentity,
) -> Result<Vec<Uuid>, AppError> {
    validate_identity(state, identity).await?;
    let client = state
        .pool
        .get()
        .await
        .map_err(|error| db_error(error, "checking out a database connection"))?;
    let rows = client
        .query(
            "SELECT conversation_id FROM conversation_participants \
             WHERE user_id = $1 ORDER BY conversation_id",
            &[&identity.user_id],
        )
        .await
        .map_err(|error| db_error(error, "loading the user's conversation rooms"))?;
    Ok(rows.iter().map(|row| row.get("conversation_id")).collect())
}

/// Load the durable delivery and read markers for the user's conversation rooms.
pub(crate) async fn list_receipt_markers(
    state: &AppState,
    identity: AuthIdentity,
) -> Result<Vec<ParticipantReceiptMarkers>, AppError> {
    validate_identity(state, identity).await?;
    repository::list_receipt_markers(state, identity.user_id).await
}

/// List users who share at least one conversation with the given account.
pub(crate) async fn list_shared_user_ids(
    state: &AppState,
    user_id: Uuid,
) -> Result<Vec<Uuid>, AppError> {
    let client = state
        .pool
        .get()
        .await
        .map_err(|error| db_error(error, "checking out a database connection"))?;
    let rows = client
        .query(
            "SELECT DISTINCT other.user_id FROM conversation_participants mine \
             JOIN conversation_participants other ON other.conversation_id = mine.conversation_id \
             WHERE mine.user_id = $1 AND other.user_id <> $1 ORDER BY other.user_id",
            &[&user_id],
        )
        .await
        .map_err(|error| db_error(error, "loading shared conversation participants"))?;
    Ok(rows.iter().map(|row| row.get("user_id")).collect())
}

/// Confirm that the authenticated user may subscribe to one conversation.
///
/// # Errors
/// Returns `401` for an invalid or stale access token, `403` when the user is
/// not a participant, and `500` for database failures.
pub(crate) async fn subscribe_to_conversation(
    state: &AppState,
    identity: AuthIdentity,
    conversation_id: Uuid,
) -> Result<(), AppError> {
    validate_identity(state, identity).await?;
    ensure_participant(state, conversation_id, identity.user_id)
        .await
        .map(|_| ())
}
