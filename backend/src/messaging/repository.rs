//! PostgreSQL operations used by messaging use cases.

use uuid::Uuid;

use crate::{error::AppError, state::AppState};

use super::handlers::{MessageResponse, db_error, message_from_row};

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
