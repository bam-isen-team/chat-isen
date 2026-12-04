//! Conversation and message endpoints with membership-based access control.
//!
//! Handlers in this module validate the signed-in user's current token version
//! before reading or changing messaging data. Conversation membership gates
//! reads and sends; group administration additionally requires the `admin`
//! role. Database writes that span multiple rows use transactions so a
//! conversation cannot be left half-created or without an administrator.

use super::{
    events::{ConversationChangedEvent, ConversationRemovedEvent, MessagingEvent},
    service,
};

// Re-export the API role type so response DTOs and OpenAPI can use this path.
pub use super::member_role::MemberRole;

use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    auth::identity::AuthIdentity,
    error::{AppError, ErrorResponse},
    state::AppState,
};

/// Default number of messages returned by a history request.
const PAGE_SIZE_DEFAULT: i64 = 50;
/// Largest page size accepted by the history endpoint.
const PAGE_SIZE_MAX: i64 = 100;
/// Default number of missed messages returned by a catch-up request.
const CATCH_UP_PAGE_SIZE_DEFAULT: i64 = 100;
/// Maximum number of characters accepted for a group name.
const GROUP_NAME_MAX: usize = 100;
/// Maximum number of initial, non-creator group participants.
const GROUP_PARTICIPANTS_MAX: usize = 100;
/// Maximum number of characters accepted in a message body.
pub(super) const MESSAGE_CONTENT_MAX: usize = 4000;

/// JSON body for creating or retrieving a direct conversation.
#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateDirectRequest {
    /// UUID of the other participant; it must differ from the authenticated user.
    user_id: Uuid,
}

/// JSON body for creating a group conversation.
#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateGroupRequest {
    /// Optional group name; whitespace-only names are treated as absent.
    name: Option<String>,
    /// Initial participants other than the creator, who is added as an admin.
    participant_ids: Vec<Uuid>,
}

/// JSON body for sending a message.
#[derive(Debug, Deserialize, ToSchema)]
pub struct SendMessageRequest {
    /// Plain-text content; it is trimmed and must contain 1–4000 characters.
    content: String,
    /// Stable client-generated ID used to make retries idempotent.
    client_message_id: Option<Uuid>,
}

/// JSON body for adding one participant to a group.
#[derive(Debug, Deserialize, ToSchema)]
pub struct AddParticipantRequest {
    /// UUID of the existing user to add.
    user_id: Uuid,
}

/// JSON body for changing a group's optional name.
#[derive(Debug, Deserialize, ToSchema)]
pub struct RenameGroupRequest {
    /// New name; `null`, an empty string, or whitespace clears the name.
    name: Option<String>,
}

/// JSON body for changing a group participant's role.
#[derive(Debug, Deserialize, ToSchema)]
pub struct ChangeParticipantRoleRequest {
    /// Requested role, either `admin` or `member`.
    role: MemberRole,
}

/// Conversation metadata visible to one of its participants.
#[derive(Clone, Debug, Deserialize, Serialize, ToSchema)]
pub struct ConversationResponse {
    /// Stable conversation UUID.
    id: Uuid,
    /// Conversation kind, currently `private` or `group`.
    kind: String,
    /// Optional name; normally absent for direct conversations.
    name: Option<String>,
    /// Creator UUID, or `None` if the creator account was deleted.
    created_by: Option<Uuid>,
    /// Creation time in RFC 3339 format.
    created_at: String,
    /// Last activity or metadata update time in RFC 3339 format.
    updated_at: String,
    /// Requesting participant's role (`admin` or `member`).
    role: MemberRole,
    /// Public profile and membership role for every participant.
    participants: Vec<ConversationParticipantResponse>,
}

/// Public profile of one member of a conversation.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ConversationParticipantResponse {
    /// User UUID.
    user_id: Uuid,
    /// Public username.
    username: String,
    /// Public display name.
    display_name: String,
    /// Membership role in this conversation.
    role: MemberRole,
}

/// One message in a history page or send response.
#[derive(Clone, Debug, Deserialize, Serialize, ToSchema)]
pub struct MessageResponse {
    /// Stable message UUID.
    id: Uuid,
    /// Parent conversation UUID.
    conversation_id: Uuid,
    /// Sender UUID, or `None` if the sender account was deleted.
    sender_id: Option<Uuid>,
    /// Plain-text message body.
    content: String,
    /// Optional client-generated ID used to deduplicate retried sends.
    client_message_id: Option<Uuid>,
    /// Message creation time in RFC 3339 format.
    created_at: String,
    /// Last message update time in RFC 3339 format.
    updated_at: String,
}

/// One chronological slice of a conversation's message history.
#[derive(Debug, Serialize, ToSchema)]
pub struct MessagesPage {
    /// Messages ordered from oldest to newest within this page.
    messages: Vec<MessageResponse>,
    /// Whether older messages remain before this page.
    has_more: bool,
    /// Timestamp component of the cursor for the next older page.
    next_before_created_at: Option<String>,
    /// UUID component of the cursor for the next older page.
    next_before_id: Option<Uuid>,
}

/// One chronological slice of messages newer than a synchronization cursor.
#[derive(Debug, Serialize, ToSchema)]
pub struct MessagesSincePage {
    /// Messages ordered from oldest to newest after the supplied cursor.
    messages: Vec<MessageResponse>,
    /// Whether more messages remain after this page.
    has_more: bool,
    /// Timestamp component of the cursor for the next catch-up request.
    next_after_created_at: Option<String>,
    /// UUID component of the cursor for the next catch-up request.
    next_after_id: Option<Uuid>,
}

/// Query parameters for cursor-based message history.
#[derive(Debug, Deserialize)]
pub struct HistoryQuery {
    /// Requested page size; defaults to 50 and is capped at 100.
    limit: Option<i64>,
    /// RFC 3339 timestamp paired with `before_id` for older-page requests.
    before_created_at: Option<String>,
    /// Message UUID paired with `before_created_at` to break timestamp ties.
    before_id: Option<Uuid>,
}

/// Query parameters for catching up on messages after the last known message.
#[derive(Debug, Deserialize)]
pub struct MessagesSinceQuery {
    /// UUID of the last message the client has already acknowledged.
    after_id: Uuid,
    /// Requested page size; defaults to 100 and is capped at 100.
    limit: Option<i64>,
}

/// Create a direct conversation, or return the existing conversation for that pair.
///
/// The two UUIDs are sorted before constructing `direct_pair_key`, so both
/// participants produce the same key regardless of who starts the request.
/// The conversation and its two participant rows are written in one
/// transaction. The database's unique key resolves concurrent create requests.
///
/// # Errors
/// Returns `400` for self-conversations or an unknown user, `401` for an
/// invalid or stale access token, and `500` for database failures.
#[utoipa::path(
    post,
    path = "/conversations/direct",
    tag = "Messaging",
    security(("BearerAuth" = [])),
    request_body = CreateDirectRequest,
    responses(
        (status = 200, description = "Existing or newly created direct conversation", body = ConversationResponse),
        (status = 400, description = "Invalid participant", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 500, description = "Database error", body = ErrorResponse)
    )
)]
pub(crate) async fn create_direct_conversation(
    State(state): State<AppState>,
    identity: AuthIdentity,
    Json(request): Json<CreateDirectRequest>,
) -> Result<Json<ConversationResponse>, AppError> {
    validate_identity(&state, identity).await?;
    if request.user_id == identity.user_id {
        return Err(AppError::Validation(
            "a direct conversation requires another user".into(),
        ));
    }

    let mut client = state
        .pool
        .get()
        .await
        .map_err(|err| db_error(err, "checking out a database connection"))?;
    let transaction = client
        .transaction()
        .await
        .map_err(|err| db_error(err, "starting a direct conversation transaction"))?;
    let target_exists = transaction
        .query_opt("SELECT id FROM users WHERE id = $1", &[&request.user_id])
        .await
        .map_err(|err| db_error(err, "checking a direct conversation participant"))?
        .is_some();
    if !target_exists {
        return Err(AppError::Validation("participant does not exist".into()));
    }

    // Canonicalize the pair so A→B and B→A address the same unique key.
    let (low, high) = if identity.user_id < request.user_id {
        (identity.user_id, request.user_id)
    } else {
        (request.user_id, identity.user_id)
    };
    let pair_key = format!("{low}:{high}");
    // `ON CONFLICT` makes creation idempotent, including concurrent requests.
    let inserted = transaction
        .query_opt(
            "INSERT INTO conversations (kind, direct_pair_key, created_by) \
             VALUES ('private', $1, $2) \
             ON CONFLICT (direct_pair_key) DO NOTHING RETURNING id",
            &[&pair_key, &identity.user_id],
        )
        .await
        .map_err(|err| db_error(err, "creating a direct conversation"))?;
    let was_created = inserted.is_some();
    let conversation_id = match inserted {
        Some(row) => row.get("id"),
        None => transaction
            .query_one(
                "SELECT id FROM conversations WHERE direct_pair_key = $1",
                &[&pair_key],
            )
            .await
            .map_err(|err| db_error(err, "loading an existing direct conversation"))?
            .get("id"),
    };

    for participant_id in [low, high] {
        transaction
            .execute(
                "INSERT INTO conversation_participants (conversation_id, user_id) VALUES ($1, $2) \
                 ON CONFLICT (conversation_id, user_id) DO NOTHING",
                &[&conversation_id, &participant_id],
            )
            .await
            .map_err(|err| db_error(err, "adding direct conversation participants"))?;
    }
    transaction
        .commit()
        .await
        .map_err(|err| db_error(err, "committing a direct conversation"))?;

    if was_created {
        publish_conversation_change(&state, conversation_id, vec![low, high], true).await;
    }

    load_conversation(&state, conversation_id, identity.user_id)
        .await
        .map(Json)
}

/// Create a group and add the creator as its first administrator.
///
/// The creator's UUID is removed from the supplied participant list, then
/// duplicate IDs are removed. A group must contain at least one other valid
/// user and cannot exceed [`GROUP_PARTICIPANTS_MAX`] initial participants.
/// The conversation and all membership rows commit atomically.
///
/// # Errors
/// Returns `400` for an invalid name or participant list, `401` for an invalid
/// or stale access token, and `500` for database failures.
#[utoipa::path(
    post,
    path = "/conversations/groups",
    tag = "Messaging",
    security(("BearerAuth" = [])),
    request_body = CreateGroupRequest,
    responses(
        (status = 201, description = "Group conversation created", body = ConversationResponse),
        (status = 400, description = "Invalid group or participants", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 500, description = "Database error", body = ErrorResponse)
    )
)]
pub(crate) async fn create_group_conversation(
    State(state): State<AppState>,
    identity: AuthIdentity,
    Json(request): Json<CreateGroupRequest>,
) -> Result<(StatusCode, Json<ConversationResponse>), AppError> {
    validate_identity(&state, identity).await?;
    let name = normalize_group_name(request.name)?;
    // The creator is inserted separately with the admin role below.
    let mut participants = request.participant_ids;
    participants.retain(|user_id| *user_id != identity.user_id);
    participants.sort_unstable();
    participants.dedup();
    if participants.is_empty() || participants.len() > GROUP_PARTICIPANTS_MAX {
        return Err(AppError::Validation(format!(
            "a group must include 1 to {GROUP_PARTICIPANTS_MAX} other participants"
        )));
    }

    let mut client = state
        .pool
        .get()
        .await
        .map_err(|err| db_error(err, "checking out a database connection"))?;
    let transaction = client
        .transaction()
        .await
        .map_err(|err| db_error(err, "starting a group conversation transaction"))?;
    for participant_id in &participants {
        let exists = transaction
            .query_opt("SELECT id FROM users WHERE id = $1", &[participant_id])
            .await
            .map_err(|err| db_error(err, "checking a group participant"))?
            .is_some();
        if !exists {
            return Err(AppError::Validation(
                "participant list contains an unknown user".into(),
            ));
        }
    }
    let row = transaction
        .query_one(
            "INSERT INTO conversations (kind, name, created_by) \
             VALUES ('group', $1, $2) RETURNING id",
            &[&name, &identity.user_id],
        )
        .await
        .map_err(|err| db_error(err, "creating a group conversation"))?;
    let conversation_id: Uuid = row.get("id");
    transaction
        .execute(
            "INSERT INTO conversation_participants (conversation_id, user_id, role) \
             VALUES ($1, $2, 'admin')",
            &[&conversation_id, &identity.user_id],
        )
        .await
        .map_err(|err| db_error(err, "adding the group creator"))?;
    let mut member_ids = vec![identity.user_id];
    for participant_id in participants {
        member_ids.push(participant_id);
        transaction
            .execute(
                "INSERT INTO conversation_participants (conversation_id, user_id) VALUES ($1, $2)",
                &[&conversation_id, &participant_id],
            )
            .await
            .map_err(|err| db_error(err, "adding a group participant"))?;
    }
    transaction
        .commit()
        .await
        .map_err(|err| db_error(err, "committing a group conversation"))?;

    publish_conversation_change(&state, conversation_id, member_ids, true).await;

    let conversation = load_conversation(&state, conversation_id, identity.user_id).await?;
    Ok((StatusCode::CREATED, Json(conversation)))
}

/// List conversations for the authenticated participant only.
///
/// The join filters results by the current user's membership and includes
/// that user's role in each response. Results are ordered by recent activity.
#[utoipa::path(
    get,
    path = "/conversations",
    tag = "Messaging",
    security(("BearerAuth" = [])),
    responses(
        (status = 200, description = "The user's conversations", body = [ConversationResponse]),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 500, description = "Database error", body = ErrorResponse)
    )
)]
pub(crate) async fn list_conversations(
    State(state): State<AppState>,
    identity: AuthIdentity,
) -> Result<Json<Vec<ConversationResponse>>, AppError> {
    validate_identity(&state, identity).await?;
    let client = state
        .pool
        .get()
        .await
        .map_err(|err| db_error(err, "checking out a database connection"))?;
    let rows = client
        .query(
            "SELECT c.id, c.kind::text AS kind, c.name, c.created_by, c.created_at, \
                    c.updated_at, me.role::text AS role, \
                    jsonb_agg(jsonb_build_object(\
                        'user_id', p.user_id, 'username', u.username, \
                        'display_name', u.display_name, 'role', p.role::text\
                    ) ORDER BY p.user_id)::text AS participants \
             FROM conversations c \
             JOIN conversation_participants me ON me.conversation_id = c.id AND me.user_id = $1 \
             JOIN conversation_participants p ON p.conversation_id = c.id \
             JOIN users u ON u.id = p.user_id \
             GROUP BY c.id, me.role \
             ORDER BY c.updated_at DESC, c.id DESC",
            &[&identity.user_id],
        )
        .await
        .map_err(|err| db_error(err, "listing conversations"))?;
    let conversations = rows
        .into_iter()
        .map(conversation_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(conversations))
}

/// Retrieve conversation metadata for one of its participants.
///
/// Returns `403 Forbidden` when the caller has no membership, including when
/// the requested conversation does not exist, so its existence is not exposed.
#[utoipa::path(
    get,
    path = "/conversations/{conversation_id}",
    tag = "Messaging",
    security(("BearerAuth" = [])),
    params(("conversation_id" = Uuid, Path, description = "Conversation ID")),
    responses(
        (status = 200, description = "Conversation metadata", body = ConversationResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Not a conversation participant", body = ErrorResponse),
        (status = 500, description = "Database error", body = ErrorResponse)
    )
)]
pub(crate) async fn get_conversation(
    State(state): State<AppState>,
    identity: AuthIdentity,
    Path(conversation_id): Path<Uuid>,
) -> Result<Json<ConversationResponse>, AppError> {
    validate_identity(&state, identity).await?;
    load_conversation(&state, conversation_id, identity.user_id)
        .await
        .map(Json)
}

/// Return a deterministic, cursor-paginated message history.
///
/// The database query reads newest-first with `(created_at, id)` as a stable
/// cursor key. It fetches one extra row to determine `has_more`, removes that
/// sentinel row, then reverses the retained page to chronological order. When
/// older rows remain, the cursor points to the oldest message in this page.
///
/// Both cursor fields must be supplied together. The timestamp must be RFC
/// 3339, and `limit` must be between 1 and [`PAGE_SIZE_MAX`].
///
/// # Errors
/// Returns `400` for an invalid limit or cursor, `401` for an invalid or stale
/// access token, `403` for a non-participant, and `500` for database failures.
#[utoipa::path(
    get,
    path = "/conversations/{conversation_id}/messages",
    tag = "Messaging",
    security(("BearerAuth" = [])),
    params(
        ("conversation_id" = Uuid, Path, description = "Conversation ID"),
        ("limit" = Option<i64>, Query, description = "Page size, 1 to 100; defaults to 50"),
        ("before_created_at" = Option<String>, Query, description = "RFC 3339 cursor timestamp"),
        ("before_id" = Option<Uuid>, Query, description = "Message ID paired with the timestamp cursor")
    ),
    responses(
        (status = 200, description = "A page of messages", body = MessagesPage),
        (status = 400, description = "Invalid pagination cursor", body = ErrorResponse),
        (status = 403, description = "Not a conversation participant", body = ErrorResponse)
    )
)]
pub(crate) async fn list_messages(
    State(state): State<AppState>,
    identity: AuthIdentity,
    Path(conversation_id): Path<Uuid>,
    Query(query): Query<HistoryQuery>,
) -> Result<Json<MessagesPage>, AppError> {
    validate_identity(&state, identity).await?;
    ensure_participant(&state, conversation_id, identity.user_id).await?;
    let limit = query.limit.unwrap_or(PAGE_SIZE_DEFAULT);
    if !(1..=PAGE_SIZE_MAX).contains(&limit) {
        return Err(AppError::Validation(format!(
            "limit must be between 1 and {PAGE_SIZE_MAX}"
        )));
    }
    if query.before_created_at.is_some() != query.before_id.is_some() {
        return Err(AppError::Validation(
            "before_created_at and before_id must be provided together".into(),
        ));
    }
    let before_created_at: Option<DateTime<Utc>> = query
        .before_created_at
        .as_deref()
        .map(|value| {
            DateTime::parse_from_rfc3339(value).map(|timestamp| timestamp.with_timezone(&Utc))
        })
        .transpose()
        .map_err(|_| {
            AppError::Validation("before_created_at must be a valid RFC 3339 timestamp".into())
        })?;
    let before_id = query.before_id;

    let client = state
        .pool
        .get()
        .await
        .map_err(|err| db_error(err, "checking out a database connection"))?;
    let mut rows = client
        .query(
            "SELECT id, conversation_id, sender_id, content, client_message_id, created_at, updated_at \
             FROM messages \
             WHERE conversation_id = $1 \
               AND ($2::timestamptz IS NULL OR (created_at, id) < ($2, $3)) \
             ORDER BY created_at DESC, id DESC LIMIT $4",
            &[
                &conversation_id,
                &before_created_at,
                &before_id,
                &(limit + 1),
            ],
        )
        .await
        .map_err(|err| db_error(err, "loading message history"))?;
    // The extra row indicates another page; it must not be returned to the client.
    let has_more = rows.len() as i64 > limit;
    if has_more {
        rows.pop();
    }
    // Rows are still newest-first here, so the last retained row is the oldest
    // item in the page and the correct boundary for the next older request.
    let next_cursor = if has_more {
        rows.last().map(message_from_row)
    } else {
        None
    };
    let mut messages: Vec<_> = rows.iter().map(message_from_row).collect();
    messages.reverse();
    Ok(Json(MessagesPage {
        messages,
        has_more,
        next_before_created_at: next_cursor
            .as_ref()
            .map(|message| message.created_at.clone()),
        next_before_id: next_cursor.map(|message| message.id),
    }))
}

/// Return messages committed after the client's last acknowledged message.
///
/// The `(created_at, id)` cursor handles messages with identical timestamps.
/// Results are ordered oldest-first and paginated so reconnecting clients can
/// retrieve every missed message without downloading all conversation history.
///
/// # Errors
/// Returns `400` for an invalid page size or cursor, `401` for an invalid or
/// stale access token, `403` for a non-participant, and `500` for database
/// failures.
#[utoipa::path(
    get,
    path = "/conversations/{conversation_id}/messages/since",
    tag = "Messaging",
    security(("BearerAuth" = [])),
    params(
        ("conversation_id" = Uuid, Path, description = "Conversation ID"),
        ("after_id" = Uuid, Query, description = "ID of the last message already received"),
        ("limit" = Option<i64>, Query, description = "Page size, 1 to 100; defaults to 100")
    ),
    responses(
        (status = 200, description = "Messages after the synchronization cursor", body = MessagesSincePage),
        (status = 400, description = "Invalid page size or cursor", body = ErrorResponse),
        (status = 403, description = "Not a conversation participant", body = ErrorResponse)
    )
)]
pub(crate) async fn list_messages_since(
    State(state): State<AppState>,
    identity: AuthIdentity,
    Path(conversation_id): Path<Uuid>,
    Query(query): Query<MessagesSinceQuery>,
) -> Result<Json<MessagesSincePage>, AppError> {
    validate_identity(&state, identity).await?;
    ensure_participant(&state, conversation_id, identity.user_id).await?;
    let limit = query.limit.unwrap_or(CATCH_UP_PAGE_SIZE_DEFAULT);
    if !(1..=PAGE_SIZE_MAX).contains(&limit) {
        return Err(AppError::Validation(format!(
            "limit must be between 1 and {PAGE_SIZE_MAX}"
        )));
    }

    let client = state
        .pool
        .get()
        .await
        .map_err(|error| db_error(error, "checking out a database connection"))?;
    let cursor = client
        .query_opt(
            "SELECT created_at FROM messages WHERE conversation_id = $1 AND id = $2",
            &[&conversation_id, &query.after_id],
        )
        .await
        .map_err(|error| db_error(error, "checking the message catch-up cursor"))?
        .ok_or_else(|| {
            AppError::Validation("after_id must identify a message in this conversation".into())
        })?;
    let after_created_at: DateTime<Utc> = cursor.get("created_at");
    let mut rows = client
        .query(
            "SELECT id, conversation_id, sender_id, content, client_message_id, created_at, updated_at \
             FROM messages \
             WHERE conversation_id = $1 AND (created_at, id) > ($2, $3) \
             ORDER BY created_at ASC, id ASC LIMIT $4",
            &[
                &conversation_id,
                &after_created_at,
                &query.after_id,
                &(limit + 1),
            ],
        )
        .await
        .map_err(|error| db_error(error, "loading messages after the catch-up cursor"))?;
    let has_more = rows.len() as i64 > limit;
    if has_more {
        rows.pop();
    }
    let messages: Vec<_> = rows.iter().map(message_from_row).collect();
    let next_cursor = messages.last();

    Ok(Json(MessagesSincePage {
        next_after_created_at: next_cursor.map(|message| message.created_at.clone()),
        next_after_id: next_cursor.map(|message| message.id),
        messages,
        has_more,
    }))
}

/// Send a message only when the authenticated user belongs to the conversation.
///
/// Membership is locked with `FOR KEY SHARE` in the same transaction as the
/// insert. This prevents a concurrent participant removal from racing the
/// authorization check. Message creation and the conversation activity update
/// commit together.
///
/// # Errors
/// Returns `400` for blank or overlong content, `401` for an invalid or stale
/// access token, `403` for a non-participant, and `500` for database failures.
#[utoipa::path(
    post,
    path = "/conversations/{conversation_id}/messages",
    tag = "Messaging",
    security(("BearerAuth" = [])),
    params(("conversation_id" = Uuid, Path, description = "Conversation ID")),
    request_body = SendMessageRequest,
    responses(
        (status = 201, description = "Message created", body = MessageResponse),
        (status = 200, description = "Existing message returned for an idempotent retry", body = MessageResponse),
        (status = 403, description = "Not a conversation participant", body = ErrorResponse)
    )
)]
pub(crate) async fn send_message(
    State(state): State<AppState>,
    identity: AuthIdentity,
    Path(conversation_id): Path<Uuid>,
    Json(request): Json<SendMessageRequest>,
) -> Result<(StatusCode, Json<MessageResponse>), AppError> {
    let event = service::send_message(
        &state,
        identity,
        conversation_id,
        &request.content,
        request.client_message_id,
    )
    .await?;
    let status = if event.created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(event.message)))
}

/// Add an existing user to a group; only group admins may do so.
///
/// Adding an existing participant is idempotent and still returns `204`.
/// Authorization and insertion run in one transaction while holding a lock on
/// the conversation, preventing an admin removal from racing this operation.
///
/// # Errors
/// Returns `400` for an invalid target, `401` for an invalid or stale access
/// token, `403` unless the caller is a group admin, and `500` on database errors.
#[utoipa::path(
    post,
    path = "/conversations/{conversation_id}/participants",
    tag = "Messaging",
    security(("BearerAuth" = [])),
    params(("conversation_id" = Uuid, Path, description = "Conversation ID")),
    request_body = AddParticipantRequest,
    responses((status = 204, description = "Participant added"), (status = 403, description = "Admin access required", body = ErrorResponse))
)]
pub(crate) async fn add_participant(
    State(state): State<AppState>,
    identity: AuthIdentity,
    Path(conversation_id): Path<Uuid>,
    Json(request): Json<AddParticipantRequest>,
) -> Result<StatusCode, AppError> {
    validate_identity(&state, identity).await?;
    if request.user_id == identity.user_id {
        return Err(AppError::Validation(
            "the current participant is already in this conversation".into(),
        ));
    }
    let mut client = state
        .pool
        .get()
        .await
        .map_err(|err| db_error(err, "checking out a database connection"))?;
    let transaction = client
        .transaction()
        .await
        .map_err(|err| db_error(err, "starting participant addition"))?;
    require_group_admin_in_transaction(&transaction, conversation_id, identity.user_id).await?;
    let result = transaction
        .execute(
            "INSERT INTO conversation_participants (conversation_id, user_id) \
             SELECT $1, id FROM users WHERE id = $2 \
             ON CONFLICT (conversation_id, user_id) DO NOTHING",
            &[&conversation_id, &request.user_id],
        )
        .await
        .map_err(|err| db_error(err, "adding a conversation participant"))?;
    if result == 0 {
        let exists = transaction
            .query_opt("SELECT id FROM users WHERE id = $1", &[&request.user_id])
            .await
            .map_err(|err| db_error(err, "checking a participant account"))?
            .is_some();
        if !exists {
            return Err(AppError::Validation("participant does not exist".into()));
        }
    } else {
        transaction
            .execute(
                "UPDATE conversations SET updated_at = now() WHERE id = $1",
                &[&conversation_id],
            )
            .await
            .map_err(|err| {
                db_error(
                    err,
                    "updating conversation activity after participant addition",
                )
            })?;
    }
    transaction
        .commit()
        .await
        .map_err(|err| db_error(err, "committing participant addition"))?;
    if result > 0 {
        publish_conversation_change(&state, conversation_id, vec![request.user_id], true).await;
        if let Ok(mut members) = conversation_member_ids(&state, conversation_id).await {
            members.retain(|member| *member != request.user_id);
            publish_conversation_change(&state, conversation_id, members, false).await;
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Remove a participant from a group; only group admins may do so.
///
/// The transaction serializes admin changes for this conversation and refuses
/// to remove the last admin. A missing target membership returns `403`.
///
/// # Errors
/// Returns `400` if the change would leave no admins, `401` for an invalid or
/// stale access token, `403` unless the caller is a group admin or the target
/// is a participant, and `500` on database errors.
#[utoipa::path(
    delete,
    path = "/conversations/{conversation_id}/participants/{user_id}",
    tag = "Messaging",
    security(("BearerAuth" = [])),
    params(
        ("conversation_id" = Uuid, Path, description = "Conversation ID"),
        ("user_id" = Uuid, Path, description = "Participant user ID")
    ),
    responses((status = 204, description = "Participant removed"), (status = 403, description = "Admin access required", body = ErrorResponse))
)]
pub(crate) async fn remove_participant(
    State(state): State<AppState>,
    identity: AuthIdentity,
    Path((conversation_id, user_id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, AppError> {
    validate_identity(&state, identity).await?;
    let mut client = state
        .pool
        .get()
        .await
        .map_err(|err| db_error(err, "checking out a database connection"))?;
    let transaction = client
        .transaction()
        .await
        .map_err(|err| db_error(err, "starting participant removal"))?;
    require_group_admin_in_transaction(&transaction, conversation_id, identity.user_id).await?;
    let mut members = transaction
        .query(
            "SELECT user_id FROM conversation_participants WHERE conversation_id = $1",
            &[&conversation_id],
        )
        .await
        .map_err(|err| db_error(err, "loading group participants before removal"))?
        .iter()
        .map(|row| row.get::<_, Uuid>("user_id"))
        .collect::<Vec<_>>();
    let target = transaction
        .query_opt(
            "SELECT role::text AS role FROM conversation_participants WHERE conversation_id = $1 AND user_id = $2 FOR UPDATE",
            &[&conversation_id, &user_id],
        )
        .await
        .map_err(|err| db_error(err, "loading the participant to remove"))?;
    if target.is_none() {
        return Err(AppError::Forbidden);
    }
    let target_role = target
        .as_ref()
        .map(|row| member_role_from_db(&row.get::<_, String>("role")))
        .transpose()?;
    if target_role == Some(MemberRole::Admin) {
        let admins: i64 = transaction
            .query_one(
                "SELECT count(*) FROM conversation_participants WHERE conversation_id = $1 AND role = 'admin'",
                &[&conversation_id],
            )
            .await
            .map_err(|err| db_error(err, "checking group administrators"))?
            .get(0);
        if admins <= 1 {
            return Err(AppError::Validation(
                "a group must retain at least one administrator".into(),
            ));
        }
    }
    transaction
        .execute(
            "DELETE FROM conversation_participants WHERE conversation_id = $1 AND user_id = $2",
            &[&conversation_id, &user_id],
        )
        .await
        .map_err(|err| db_error(err, "removing a conversation participant"))?;
    transaction
        .execute(
            "UPDATE conversations SET updated_at = now() WHERE id = $1",
            &[&conversation_id],
        )
        .await
        .map_err(|err| {
            db_error(
                err,
                "updating conversation activity after participant removal",
            )
        })?;
    transaction
        .commit()
        .await
        .map_err(|err| db_error(err, "committing participant removal"))?;
    members.retain(|member| *member != user_id);
    publish_conversation_change(&state, conversation_id, members, false).await;
    publish_conversation_removed(&state, conversation_id, vec![user_id]);
    Ok(StatusCode::NO_CONTENT)
}

/// Rename or clear a group's optional name; only group admins may do so.
///
/// The name is trimmed; `null`, empty, or whitespace-only values clear it.
/// The admin check and update share a transaction and a conversation lock.
///
/// # Errors
/// Returns `400` for a name longer than [`GROUP_NAME_MAX`], `401` for an
/// invalid or stale access token, `403` unless the caller is a group admin,
/// and `500` on database errors.
#[utoipa::path(
    patch,
    path = "/conversations/{conversation_id}",
    tag = "Messaging",
    security(("BearerAuth" = [])),
    params(("conversation_id" = Uuid, Path, description = "Conversation ID")),
    request_body = RenameGroupRequest,
    responses((status = 204, description = "Group name updated"), (status = 403, description = "Admin access required", body = ErrorResponse))
)]
pub(crate) async fn rename_group(
    State(state): State<AppState>,
    identity: AuthIdentity,
    Path(conversation_id): Path<Uuid>,
    Json(request): Json<RenameGroupRequest>,
) -> Result<StatusCode, AppError> {
    validate_identity(&state, identity).await?;
    let name = normalize_group_name(request.name)?;
    let mut client = state
        .pool
        .get()
        .await
        .map_err(|err| db_error(err, "checking out a database connection"))?;
    let transaction = client
        .transaction()
        .await
        .map_err(|err| db_error(err, "starting group rename"))?;
    require_group_admin_in_transaction(&transaction, conversation_id, identity.user_id).await?;
    transaction
        .execute(
            "UPDATE conversations SET name = $1, updated_at = now() \
             WHERE id = $2 AND kind = 'group'",
            &[&name, &conversation_id],
        )
        .await
        .map_err(|err| db_error(err, "renaming a group conversation"))?;
    transaction
        .commit()
        .await
        .map_err(|err| db_error(err, "committing group rename"))?;
    if let Ok(members) = conversation_member_ids(&state, conversation_id).await {
        publish_conversation_change(&state, conversation_id, members, false).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Delete a group and its cascading messages and memberships; only an admin may do so.
#[utoipa::path(
    delete,
    path = "/conversations/{conversation_id}",
    tag = "Messaging",
    security(("BearerAuth" = [])),
    params(("conversation_id" = Uuid, Path, description = "Conversation ID")),
    responses(
        (status = 204, description = "Group deleted"),
        (status = 400, description = "Private conversations cannot be deleted here", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Group admin access required", body = ErrorResponse),
        (status = 500, description = "Database error", body = ErrorResponse)
    )
)]
pub(crate) async fn delete_group(
    State(state): State<AppState>,
    identity: AuthIdentity,
    Path(conversation_id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    validate_identity(&state, identity).await?;
    let mut client = state
        .pool
        .get()
        .await
        .map_err(|err| db_error(err, "checking out a database connection"))?;
    let transaction = client
        .transaction()
        .await
        .map_err(|err| db_error(err, "starting group deletion"))?;
    let conversation = transaction
        .query_opt(
            "SELECT kind::text AS kind FROM conversations WHERE id = $1 FOR UPDATE",
            &[&conversation_id],
        )
        .await
        .map_err(|err| db_error(err, "locking a conversation for deletion"))?
        .ok_or(AppError::Forbidden)?;
    if conversation.get::<_, String>("kind") == "private" {
        return Err(AppError::Validation(
            "private conversations cannot be deleted with this route".into(),
        ));
    }
    let role = transaction.query_opt(
        "SELECT role::text AS role FROM conversation_participants WHERE conversation_id = $1 AND user_id = $2",
        &[&conversation_id, &identity.user_id],
    ).await.map_err(|err| db_error(err, "checking group deletion permission"))?
        .map(|row| member_role_from_db(&row.get::<_, String>("role")))
        .transpose()?;
    if role != Some(MemberRole::Admin) {
        return Err(AppError::Forbidden);
    }
    let members = transaction
        .query(
            "SELECT user_id FROM conversation_participants WHERE conversation_id = $1",
            &[&conversation_id],
        )
        .await
        .map_err(|err| db_error(err, "loading group members before deletion"))?
        .iter()
        .map(|row| row.get::<_, Uuid>("user_id"))
        .collect::<Vec<_>>();
    transaction
        .execute(
            "DELETE FROM conversations WHERE id = $1",
            &[&conversation_id],
        )
        .await
        .map_err(|err| db_error(err, "deleting a group conversation"))?;
    transaction
        .commit()
        .await
        .map_err(|err| db_error(err, "committing group deletion"))?;
    publish_conversation_removed(&state, conversation_id, members);
    Ok(StatusCode::NO_CONTENT)
}

/// Leave a group; an admin must promote another member before leaving as the last admin.
#[utoipa::path(
    post,
    path = "/conversations/{conversation_id}/leave",
    tag = "Messaging",
    security(("BearerAuth" = [])),
    params(("conversation_id" = Uuid, Path, description = "Conversation ID")),
    responses(
        (status = 204, description = "Group left"),
        (status = 400, description = "Private conversation or last administrator", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Not a group member", body = ErrorResponse),
        (status = 500, description = "Database error", body = ErrorResponse)
    )
)]
pub(crate) async fn leave_group(
    State(state): State<AppState>,
    identity: AuthIdentity,
    Path(conversation_id): Path<Uuid>,
) -> Result<StatusCode, AppError> {
    validate_identity(&state, identity).await?;
    let mut client = state
        .pool
        .get()
        .await
        .map_err(|err| db_error(err, "checking out a database connection"))?;
    let transaction = client
        .transaction()
        .await
        .map_err(|err| db_error(err, "starting group leave"))?;
    let conversation = transaction
        .query_opt(
            "SELECT kind::text AS kind FROM conversations WHERE id = $1 FOR UPDATE",
            &[&conversation_id],
        )
        .await
        .map_err(|err| db_error(err, "locking a conversation for leave"))?
        .ok_or(AppError::Forbidden)?;
    if conversation.get::<_, String>("kind") == "private" {
        return Err(AppError::Validation(
            "private conversations cannot be left with this route".into(),
        ));
    }
    let own_role = transaction.query_opt(
        "SELECT role::text AS role FROM conversation_participants WHERE conversation_id = $1 AND user_id = $2",
        &[&conversation_id, &identity.user_id],
    ).await.map_err(|err| db_error(err, "checking group membership"))?
        .map(|row| member_role_from_db(&row.get::<_, String>("role")))
        .transpose()?
        .ok_or(AppError::Forbidden)?;
    let member_count: i64 = transaction
        .query_one(
            "SELECT count(*) FROM conversation_participants WHERE conversation_id = $1",
            &[&conversation_id],
        )
        .await
        .map_err(|err| db_error(err, "counting group members"))?
        .get(0);
    let admin_count: i64 = transaction.query_one(
        "SELECT count(*) FROM conversation_participants WHERE conversation_id = $1 AND role = 'admin'", &[&conversation_id],
    ).await.map_err(|err| db_error(err, "counting group administrators"))?.get(0);
    if own_role == MemberRole::Admin && admin_count == 1 && member_count > 1 {
        return Err(AppError::Validation(
            "promote another member to admin before leaving this group".into(),
        ));
    }
    if member_count == 1 {
        transaction
            .execute(
                "DELETE FROM conversations WHERE id = $1",
                &[&conversation_id],
            )
            .await
            .map_err(|err| db_error(err, "deleting an empty group"))?;
        transaction
            .commit()
            .await
            .map_err(|err| db_error(err, "committing empty group deletion"))?;
        publish_conversation_removed(&state, conversation_id, vec![identity.user_id]);
    } else {
        let remaining = transaction.query(
            "SELECT user_id FROM conversation_participants WHERE conversation_id = $1 AND user_id <> $2",
            &[&conversation_id, &identity.user_id],
        ).await.map_err(|err| db_error(err, "loading remaining group members"))?.iter()
            .map(|row| row.get::<_, Uuid>("user_id")).collect::<Vec<_>>();
        transaction
            .execute(
                "DELETE FROM conversation_participants WHERE conversation_id = $1 AND user_id = $2",
                &[&conversation_id, &identity.user_id],
            )
            .await
            .map_err(|err| db_error(err, "leaving a group"))?;
        transaction
            .execute(
                "UPDATE conversations SET updated_at = now() WHERE id = $1",
                &[&conversation_id],
            )
            .await
            .map_err(|err| db_error(err, "updating conversation activity after group leave"))?;
        transaction
            .commit()
            .await
            .map_err(|err| db_error(err, "committing group leave"))?;
        publish_conversation_change(&state, conversation_id, remaining, false).await;
        publish_conversation_removed(&state, conversation_id, vec![identity.user_id]);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Change a participant's role; only group admins may change roles.
#[utoipa::path(
    patch,
    path = "/conversations/{conversation_id}/participants/{user_id}",
    tag = "Messaging",
    security(("BearerAuth" = [])),
    params(("conversation_id" = Uuid, Path, description = "Conversation ID"), ("user_id" = Uuid, Path, description = "Participant user ID")),
    request_body = ChangeParticipantRoleRequest,
    responses(
        (status = 204, description = "Role changed"),
        (status = 400, description = "Invalid role or last admin", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Admin access or target membership required", body = ErrorResponse),
        (status = 500, description = "Database error", body = ErrorResponse)
    )
)]
pub(crate) async fn change_participant_role(
    State(state): State<AppState>,
    identity: AuthIdentity,
    Path((conversation_id, user_id)): Path<(Uuid, Uuid)>,
    Json(request): Json<ChangeParticipantRoleRequest>,
) -> Result<StatusCode, AppError> {
    validate_identity(&state, identity).await?;
    let mut client = state
        .pool
        .get()
        .await
        .map_err(|err| db_error(err, "checking out a database connection"))?;
    let transaction = client
        .transaction()
        .await
        .map_err(|err| db_error(err, "starting role change"))?;
    require_group_admin_in_transaction(&transaction, conversation_id, identity.user_id).await?;
    let target = transaction.query_opt(
        "SELECT role::text AS role FROM conversation_participants WHERE conversation_id = $1 AND user_id = $2 FOR UPDATE",
        &[&conversation_id, &user_id],
    ).await.map_err(|err| db_error(err, "checking target group membership"))?.ok_or(AppError::Forbidden)?;
    let old_role = member_role_from_db(&target.get::<_, String>("role"))?;
    if old_role == MemberRole::Admin && request.role == MemberRole::Member {
        let admins: i64 = transaction.query_one(
            "SELECT count(*) FROM conversation_participants WHERE conversation_id = $1 AND role = 'admin'", &[&conversation_id],
        ).await.map_err(|err| db_error(err, "counting group administrators"))?.get(0);
        if admins <= 1 {
            return Err(AppError::Validation(
                "a group must retain at least one administrator".into(),
            ));
        }
    }
    transaction.execute(
        "UPDATE conversation_participants SET role = $3::text::member_role WHERE conversation_id = $1 AND user_id = $2",
        &[&conversation_id, &user_id, &request.role.as_db_value()],
    ).await.map_err(|err| db_error(err, "updating a participant role"))?;
    transaction
        .execute(
            "UPDATE conversations SET updated_at = now() WHERE id = $1",
            &[&conversation_id],
        )
        .await
        .map_err(|err| db_error(err, "updating conversation activity after role change"))?;
    transaction
        .commit()
        .await
        .map_err(|err| db_error(err, "committing role change"))?;
    if let Ok(members) = conversation_member_ids(&state, conversation_id).await {
        publish_conversation_change(&state, conversation_id, members, false).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Publish a recipient-specific conversation snapshot after a committed change.
async fn publish_conversation_change(
    state: &AppState,
    conversation_id: Uuid,
    user_ids: Vec<Uuid>,
    created: bool,
) {
    for user_id in user_ids {
        if let Ok(conversation) = load_conversation(state, conversation_id, user_id).await {
            let _ = state
                .messaging_events
                .publish(MessagingEvent::ConversationChanged(
                    ConversationChangedEvent {
                        conversation_id,
                        user_id,
                        created,
                        conversation,
                    },
                ));
        }
    }
}

/// Publish room removal to the affected current or former participants.
fn publish_conversation_removed(state: &AppState, conversation_id: Uuid, user_ids: Vec<Uuid>) {
    for user_id in user_ids {
        let _ = state
            .messaging_events
            .publish(MessagingEvent::ConversationRemoved(
                ConversationRemovedEvent {
                    conversation_id,
                    user_id,
                },
            ));
    }
}

/// Load current conversation members for event fanout.
async fn conversation_member_ids(
    state: &AppState,
    conversation_id: Uuid,
) -> Result<Vec<Uuid>, AppError> {
    let client = state
        .pool
        .get()
        .await
        .map_err(|err| db_error(err, "checking out a database connection"))?;
    let rows = client.query(
        "SELECT user_id FROM conversation_participants WHERE conversation_id = $1 ORDER BY user_id",
        &[&conversation_id],
    ).await.map_err(|err| db_error(err, "loading conversation members for event delivery"))?;
    Ok(rows.iter().map(|row| row.get("user_id")).collect())
}

/// Reject deleted users and access tokens invalidated by a token-version change.
///
/// JWT signature verification happens in [`AuthIdentity`]'s extractor. This
/// database lookup adds the current-account check required for messaging.
pub(crate) async fn validate_identity(
    state: &AppState,
    identity: AuthIdentity,
) -> Result<(), AppError> {
    let client = state
        .pool
        .get()
        .await
        .map_err(|err| db_error(err, "checking out a database connection"))?;
    let row = client
        .query_opt(
            "SELECT token_version FROM users WHERE id = $1",
            &[&identity.user_id],
        )
        .await
        .map_err(|err| db_error(err, "checking the authenticated account"))?
        .ok_or(AppError::Unauthenticated)?;
    let current_version: i32 = row.get("token_version");
    if i64::from(current_version) != identity.token_version {
        return Err(AppError::Unauthenticated);
    }
    Ok(())
}

/// Return the user's role in a conversation or hide the conversation with 403.
pub(crate) async fn ensure_participant(
    state: &AppState,
    conversation_id: Uuid,
    user_id: Uuid,
) -> Result<MemberRole, AppError> {
    let client = state
        .pool
        .get()
        .await
        .map_err(|err| db_error(err, "checking out a database connection"))?;
    client
        .query_opt(
            "SELECT role::text AS role FROM conversation_participants WHERE conversation_id = $1 AND user_id = $2",
            &[&conversation_id, &user_id],
        )
        .await
        .map_err(|err| db_error(err, "checking conversation membership"))?
        .map(|row| member_role_from_db(&row.get::<_, String>("role")))
        .transpose()?
        .ok_or(AppError::Forbidden)
}

/// Lock a conversation and verify that the caller is one of its group admins.
///
/// The conversation lock serializes admin mutations. Membership is read in a
/// separate statement after acquiring the lock so it sees a prior admin change.
async fn require_group_admin_in_transaction(
    transaction: &tokio_postgres::Transaction<'_>,
    conversation_id: Uuid,
    user_id: Uuid,
) -> Result<(), AppError> {
    let conversation = transaction
        .query_opt(
            "SELECT kind::text AS kind FROM conversations WHERE id = $1 FOR UPDATE",
            &[&conversation_id],
        )
        .await
        .map_err(|err| db_error(err, "locking a group conversation"))?
        .ok_or(AppError::Forbidden)?;
    let kind: String = conversation.get("kind");
    let role = transaction
        .query_opt(
            "SELECT role::text AS role FROM conversation_participants \
             WHERE conversation_id = $1 AND user_id = $2",
            &[&conversation_id, &user_id],
        )
        .await
        .map_err(|err| db_error(err, "checking group administrator membership"))?
        .map(|row| member_role_from_db(&row.get::<_, String>("role")))
        .transpose()?
        .ok_or(AppError::Forbidden)?;
    if kind != "group" || role != MemberRole::Admin {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

/// Load metadata only when the requesting user is a participant.
async fn load_conversation(
    state: &AppState,
    conversation_id: Uuid,
    user_id: Uuid,
) -> Result<ConversationResponse, AppError> {
    let client = state
        .pool
        .get()
        .await
        .map_err(|err| db_error(err, "checking out a database connection"))?;
    let row = client
        .query_opt(
            "SELECT c.id, c.kind::text AS kind, c.name, c.created_by, c.created_at, \
                    c.updated_at, me.role::text AS role, \
                    jsonb_agg(jsonb_build_object(\
                        'user_id', p.user_id, 'username', u.username, \
                        'display_name', u.display_name, 'role', p.role::text\
                    ) ORDER BY p.user_id)::text AS participants \
             FROM conversations c \
             JOIN conversation_participants me ON me.conversation_id = c.id AND me.user_id = $2 \
             JOIN conversation_participants p ON p.conversation_id = c.id \
             JOIN users u ON u.id = p.user_id \
             WHERE c.id = $1 GROUP BY c.id, me.role",
            &[&conversation_id, &user_id],
        )
        .await
        .map_err(|err| db_error(err, "loading a conversation"))?
        .ok_or(AppError::Forbidden)?;
    conversation_from_row(row)
}

/// Convert a PostgreSQL conversation row into the public JSON response shape.
fn conversation_from_row(row: tokio_postgres::Row) -> Result<ConversationResponse, AppError> {
    let created_at: DateTime<Utc> = row.get("created_at");
    let updated_at: DateTime<Utc> = row.get("updated_at");
    let participants = serde_json::from_str(&row.get::<_, String>("participants")).map_err(|error| {
        tracing::error!(cause = %error, "database returned invalid conversation participant data");
        AppError::Internal
    })?;
    Ok(ConversationResponse {
        id: row.get("id"),
        kind: row.get("kind"),
        name: row.get("name"),
        created_by: row.get("created_by"),
        created_at: created_at.to_rfc3339(),
        updated_at: updated_at.to_rfc3339(),
        role: member_role_from_db(&row.get::<_, String>("role"))?,
        participants,
    })
}

/// Convert a PostgreSQL enum label to its strongly typed Rust representation.
fn member_role_from_db(value: &str) -> Result<MemberRole, AppError> {
    MemberRole::from_db_label(value).ok_or_else(|| {
        tracing::error!(role = value, "database returned an unknown member role");
        AppError::Internal
    })
}

/// Convert a PostgreSQL message row into the public JSON response shape.
pub(super) fn message_from_row(row: &tokio_postgres::Row) -> MessageResponse {
    let created_at: DateTime<Utc> = row.get("created_at");
    let updated_at: DateTime<Utc> = row.get("updated_at");
    MessageResponse {
        id: row.get("id"),
        conversation_id: row.get("conversation_id"),
        sender_id: row.get("sender_id"),
        content: row.get("content"),
        client_message_id: row.get("client_message_id"),
        created_at: created_at.to_rfc3339(),
        updated_at: updated_at.to_rfc3339(),
    }
}

/// Trim a group name, map blank values to `None`, and enforce the schema limit.
fn normalize_group_name(name: Option<String>) -> Result<Option<String>, AppError> {
    let name = name
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    if name
        .as_ref()
        .is_some_and(|value| value.chars().count() > GROUP_NAME_MAX)
    {
        return Err(AppError::Validation(format!(
            "group name must be at most {GROUP_NAME_MAX} characters"
        )));
    }
    Ok(name)
}

/// Log the internal database cause and return a generic API error to the client.
pub(super) fn db_error(error: impl std::fmt::Display, action: &str) -> AppError {
    tracing::error!(cause = %error, action, "messaging database operation failed");
    AppError::Internal
}

#[cfg(test)]
mod tests {
    use super::{GROUP_NAME_MAX, MemberRole, normalize_group_name};
    use rstest::rstest;

    /// Whitespace-only group names are treated as absent and other names are trimmed.
    #[rstest]
    fn group_name_is_optional_and_trimmed() {
        assert_eq!(normalize_group_name(None).unwrap(), None);
        assert_eq!(
            normalize_group_name(Some("  team  ".into()))
                .unwrap()
                .as_deref(),
            Some("team")
        );
        assert_eq!(normalize_group_name(Some("   ".into())).unwrap(), None);
    }

    /// Accept names up to the database limit and reject longer names.
    #[rstest]
    #[case::at_limit(GROUP_NAME_MAX, true)]
    #[case::above_limit(GROUP_NAME_MAX + 1, false)]
    fn group_name_obeys_the_schema_limit(#[case] length: usize, #[case] is_valid: bool) {
        assert_eq!(
            normalize_group_name(Some("x".repeat(length))).is_ok(),
            is_valid
        );
    }

    /// Keep role JSON labels lowercase and reject values outside the enum.
    #[rstest]
    #[case::member(MemberRole::Member, "member")]
    #[case::admin(MemberRole::Admin, "admin")]
    fn member_role_uses_database_labels(#[case] role: MemberRole, #[case] label: &str) {
        let json = serde_json::to_string(&role).expect("serialize member role");

        assert_eq!(json, format!("\"{label}\""));
        assert_eq!(
            serde_json::from_str::<MemberRole>(&json).expect("deserialize member role"),
            role
        );
        assert!(serde_json::from_str::<MemberRole>("\"owner\"").is_err());
    }
}
