//! HTTP endpoints for call history and TURN credentials.

use std::time::SystemTime;

use axum::{
    Json,
    extract::{Path, Query, State},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::{
    auth::identity::AuthIdentity,
    error::{AppError, ErrorResponse},
    messaging::handlers::{ensure_participant, validate_identity},
    state::AppState,
};

use super::{
    model::{CALL_COLUMNS, CallResponse, call_from_row},
    service::{self, CallError},
    turn::{IceServersResponse, ice_servers_for},
};

/// Default number of calls returned by the history endpoint.
const CALLS_PAGE_SIZE_DEFAULT: i64 = 20;
/// Largest page size accepted by the history endpoint.
const CALLS_PAGE_SIZE_MAX: i64 = 100;

/// Pagination parameters of the call history.
#[derive(Debug, Deserialize, IntoParams)]
pub struct CallHistoryQuery {
    /// Page size, 1 to 100; defaults to 20.
    limit: Option<i64>,
    /// RFC 3339 `started_at` of the last call already received.
    before_started_at: Option<String>,
    /// ID of the last call already received, paired with the timestamp.
    before_id: Option<Uuid>,
}

/// One page of a conversation's call history, newest first.
#[derive(Debug, Serialize, ToSchema)]
pub struct CallsPage {
    /// Calls ordered from newest to oldest. Only metadata: no SDP or ICE data.
    calls: Vec<CallResponse>,
    /// Whether older calls remain.
    has_more: bool,
    /// Timestamp component of the cursor for the next older page.
    next_before_started_at: Option<String>,
    /// UUID component of the cursor for the next older page.
    next_before_id: Option<Uuid>,
}

/// List the calls of a conversation the caller belongs to.
///
/// The `(started_at, id)` cursor is stable for calls started at the same time.
///
/// # Errors
/// Returns `400` for an invalid page size or cursor, `401` for an invalid or
/// stale access token, `403` for a non-participant or unknown conversation,
/// and `500` for database failures.
#[utoipa::path(
    get,
    path = "/conversations/{conversation_id}/calls",
    tag = "Calls",
    security(("BearerAuth" = [])),
    params(
        ("conversation_id" = Uuid, Path, description = "Conversation ID"),
        CallHistoryQuery
    ),
    responses(
        (status = 200, description = "A page of calls, newest first", body = CallsPage),
        (status = 400, description = "Invalid page size or cursor", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Not a conversation participant", body = ErrorResponse),
        (status = 500, description = "Database error", body = ErrorResponse)
    )
)]
pub(crate) async fn list_conversation_calls(
    State(state): State<AppState>,
    identity: AuthIdentity,
    Path(conversation_id): Path<Uuid>,
    Query(query): Query<CallHistoryQuery>,
) -> Result<Json<CallsPage>, AppError> {
    validate_identity(&state, identity).await?;
    ensure_participant(&state, conversation_id, identity.user_id).await?;
    let limit = query.limit.unwrap_or(CALLS_PAGE_SIZE_DEFAULT);
    if !(1..=CALLS_PAGE_SIZE_MAX).contains(&limit) {
        return Err(AppError::Validation(format!(
            "limit must be between 1 and {CALLS_PAGE_SIZE_MAX}"
        )));
    }
    if query.before_started_at.is_some() != query.before_id.is_some() {
        return Err(AppError::Validation(
            "before_started_at and before_id must be provided together".into(),
        ));
    }
    let before_started_at: Option<DateTime<Utc>> = query
        .before_started_at
        .as_deref()
        .map(|value| DateTime::parse_from_rfc3339(value).map(|time| time.with_timezone(&Utc)))
        .transpose()
        .map_err(|_| {
            AppError::Validation("before_started_at must be a valid RFC 3339 timestamp".into())
        })?;

    let client = state.pool.get().await.map_err(|error| {
        tracing::error!(cause = %error, "checking out a database connection for call history failed");
        AppError::Internal
    })?;
    let mut rows = client
        .query(
            &format!(
                "SELECT {CALL_COLUMNS} FROM calls \
                 WHERE conversation_id = $1 \
                   AND ($2::timestamptz IS NULL OR (started_at, id) < ($2, $3)) \
                 ORDER BY started_at DESC, id DESC LIMIT $4"
            ),
            &[
                &conversation_id,
                &before_started_at,
                &query.before_id,
                &(limit + 1),
            ],
        )
        .await
        .map_err(|error| {
            tracing::error!(cause = %error, "loading call history failed");
            AppError::Internal
        })?;
    let has_more = rows.len() as i64 > limit;
    if has_more {
        rows.pop();
    }
    let calls = rows
        .iter()
        .map(call_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    let cursor = has_more.then(|| calls.last()).flatten();
    Ok(Json(CallsPage {
        next_before_started_at: cursor.map(|call| call.started_at.clone()),
        next_before_id: cursor.map(|call| call.id),
        has_more,
        calls,
    }))
}

/// Return STUN/TURN servers and temporary TURN credentials for a live call.
///
/// Only the caller and the callee of a ringing or active call receive
/// credentials. They are coturn REST credentials signed with a secret that
/// never leaves the backend, and they expire after `ttl_seconds`.
///
/// # Errors
/// Returns `401` for an invalid or stale access token, `403` for an unknown
/// call or a non-participant, `409` when the call is no longer ringing or
/// active, and `500` for database failures.
#[utoipa::path(
    get,
    path = "/calls/{call_id}/ice-servers",
    tag = "Calls",
    security(("BearerAuth" = [])),
    params(("call_id" = Uuid, Path, description = "Call ID")),
    responses(
        (status = 200, description = "ICE servers for RTCPeerConnection", body = IceServersResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 403, description = "Not a participant of this call", body = ErrorResponse),
        (status = 409, description = "The call is no longer ringing or active", body = ErrorResponse),
        (status = 500, description = "Database error", body = ErrorResponse)
    )
)]
pub(crate) async fn get_ice_servers(
    State(state): State<AppState>,
    identity: AuthIdentity,
    Path(call_id): Path<Uuid>,
) -> Result<Json<IceServersResponse>, AppError> {
    validate_identity(&state, identity).await?;
    service::load_live_call(&state, identity.user_id, call_id)
        .await
        .map_err(|error| match error {
            CallError::Forbidden => AppError::Forbidden,
            CallError::InvalidState => {
                AppError::StateConflict("call is no longer ringing or active")
            }
            _ => AppError::Internal,
        })?;
    Ok(Json(ice_servers_for(
        &state.config.turn,
        identity.user_id,
        SystemTime::now(),
    )))
}
