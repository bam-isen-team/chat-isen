//! PostgreSQL operations used by messaging use cases.

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::{error::AppError, state::AppState};

use super::{
    events::{MessageReceiptEvent, ReceiptKind},
    handlers::{MessageResponse, db_error, message_from_row},
};

/// Persist a message and return its current authorized conversation members.
///
/// Membership is locked with `FOR KEY SHARE` in the same transaction as the
/// insert. The message and conversation activity update commit atomically.
///
/// # Errors
/// Returns `403` when the sender is not a conversation participant and `500`
/// when a database operation fails.
pub(super) async fn persist_message(
    state: &AppState,
    user_id: Uuid,
    conversation_id: Uuid,
    content: &str,
) -> Result<(MessageResponse, Vec<Uuid>), AppError> {
    let mut client = state
        .pool
        .get()
        .await
        .map_err(|error| db_error(error, "checking out a database connection"))?;
    let transaction = client
        .transaction()
        .await
        .map_err(|error| db_error(error, "starting message creation"))?;
    let member = transaction
        .query_opt(
            "SELECT user_id FROM conversation_participants \
             WHERE conversation_id = $1 AND user_id = $2 FOR KEY SHARE",
            &[&conversation_id, &user_id],
        )
        .await
        .map_err(|error| db_error(error, "checking message sender membership"))?;
    if member.is_none() {
        return Err(AppError::Forbidden);
    }

    let row = transaction
        .query_one(
            "INSERT INTO messages (conversation_id, sender_id, content) VALUES ($1, $2, $3) \
             RETURNING id, conversation_id, sender_id, content, created_at, updated_at",
            &[&conversation_id, &user_id, &content],
        )
        .await
        .map_err(|error| db_error(error, "creating a message"))?;
    transaction
        .execute(
            "UPDATE conversations SET updated_at = now() WHERE id = $1",
            &[&conversation_id],
        )
        .await
        .map_err(|error| db_error(error, "updating conversation activity"))?;
    let recipient_rows = transaction
        .query(
            "SELECT user_id FROM conversation_participants WHERE conversation_id = $1",
            &[&conversation_id],
        )
        .await
        .map_err(|error| db_error(error, "loading message recipients"))?;
    let recipient_ids = recipient_rows
        .iter()
        .map(|recipient| recipient.get("user_id"))
        .collect();
    transaction
        .commit()
        .await
        .map_err(|error| db_error(error, "committing message creation"))?;

    Ok((message_from_row(&row), recipient_ids))
}

/// Advance one participant's delivery or read marker for a conversation.
///
/// Markers only move forward in `(created_at, id)` order. Reading a message
/// also advances delivery through that message unless delivery is already
/// further ahead. The participant row is locked to serialize concurrent acks.
///
/// # Errors
/// Returns `400` when the message is unknown or belongs to the sender, `403`
/// when the user is not a participant, and `500` for database failures.
pub(super) async fn update_receipt(
    state: &AppState,
    user_id: Uuid,
    conversation_id: Uuid,
    message_id: Uuid,
    kind: ReceiptKind,
) -> Result<Option<MessageReceiptEvent>, AppError> {
    let mut client = state
        .pool
        .get()
        .await
        .map_err(|error| db_error(error, "checking out a database connection"))?;
    let transaction = client
        .transaction()
        .await
        .map_err(|error| db_error(error, "starting message receipt update"))?;
    let participant = transaction
        .query_opt(
            "SELECT last_delivered_message_id, last_read_message_id \
             FROM conversation_participants \
             WHERE conversation_id = $1 AND user_id = $2 FOR UPDATE",
            &[&conversation_id, &user_id],
        )
        .await
        .map_err(|error| db_error(error, "checking receipt participant membership"))?
        .ok_or(AppError::Forbidden)?;
    let delivered_message_id: Option<Uuid> = participant.get("last_delivered_message_id");
    let read_message_id: Option<Uuid> = participant.get("last_read_message_id");

    let target = transaction
        .query_opt(
            "SELECT sender_id, created_at FROM messages \
             WHERE conversation_id = $1 AND id = $2",
            &[&conversation_id, &message_id],
        )
        .await
        .map_err(|error| db_error(error, "checking the acknowledged message"))?
        .ok_or_else(|| {
            AppError::Validation("message does not belong to this conversation".into())
        })?;
    let sender_id: Option<Uuid> = target.get("sender_id");
    if sender_id == Some(user_id) {
        return Err(AppError::Validation(
            "a participant cannot acknowledge their own message".into(),
        ));
    }
    let target_created_at: DateTime<Utc> = target.get("created_at");

    let current_marker_id = match kind {
        ReceiptKind::Delivered => delivered_message_id,
        ReceiptKind::Read => read_message_id,
    };
    if let Some(current_message_id) = current_marker_id {
        let current = transaction
            .query_one(
                "SELECT created_at FROM messages WHERE conversation_id = $1 AND id = $2",
                &[&conversation_id, &current_message_id],
            )
            .await
            .map_err(|error| db_error(error, "loading the current receipt marker"))?;
        let current_created_at: DateTime<Utc> = current.get("created_at");
        if (target_created_at, message_id) <= (current_created_at, current_message_id) {
            transaction
                .commit()
                .await
                .map_err(|error| db_error(error, "finishing an unchanged receipt update"))?;
            return Ok(None);
        }
    }

    let delivery_is_ahead = if let Some(delivered_id) = delivered_message_id {
        let current = transaction
            .query_one(
                "SELECT created_at FROM messages WHERE conversation_id = $1 AND id = $2",
                &[&conversation_id, &delivered_id],
            )
            .await
            .map_err(|error| db_error(error, "loading the current delivery marker"))?;
        let delivered_created_at: DateTime<Utc> = current.get("created_at");
        (delivered_created_at, delivered_id) > (target_created_at, message_id)
    } else {
        false
    };

    let updated = match (kind, delivery_is_ahead) {
        (ReceiptKind::Delivered, _) => {
            transaction
                .query_one(
                    "UPDATE conversation_participants \
                 SET last_delivered_message_id = $3, last_delivered_at = now() \
                 WHERE conversation_id = $1 AND user_id = $2 \
                 RETURNING last_delivered_at AS receipt_at",
                    &[&conversation_id, &user_id, &message_id],
                )
                .await
        }
        (ReceiptKind::Read, true) => {
            transaction
                .query_one(
                    "UPDATE conversation_participants \
                 SET last_read_message_id = $3, last_read_at = now() \
                 WHERE conversation_id = $1 AND user_id = $2 \
                 RETURNING last_read_at AS receipt_at",
                    &[&conversation_id, &user_id, &message_id],
                )
                .await
        }
        (ReceiptKind::Read, false) => {
            transaction
                .query_one(
                    "UPDATE conversation_participants \
                 SET last_delivered_message_id = $3, last_delivered_at = now(), \
                     last_read_message_id = $3, last_read_at = now() \
                 WHERE conversation_id = $1 AND user_id = $2 \
                 RETURNING last_read_at AS receipt_at",
                    &[&conversation_id, &user_id, &message_id],
                )
                .await
        }
    }
    .map_err(|error| db_error(error, "persisting a message receipt"))?;
    let received_at: DateTime<Utc> = updated.get("receipt_at");
    let recipient_rows = transaction
        .query(
            "SELECT user_id FROM conversation_participants WHERE conversation_id = $1",
            &[&conversation_id],
        )
        .await
        .map_err(|error| db_error(error, "loading message receipt recipients"))?;
    let recipient_ids = recipient_rows
        .iter()
        .map(|recipient| recipient.get("user_id"))
        .collect();
    transaction
        .commit()
        .await
        .map_err(|error| db_error(error, "committing a message receipt"))?;

    Ok(Some(MessageReceiptEvent {
        conversation_id,
        message_id,
        user_id,
        kind,
        received_at: received_at.to_rfc3339(),
        recipient_ids,
    }))
}
