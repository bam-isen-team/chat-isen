//! Authenticated user discovery endpoints.

use axum::{
    Json,
    extract::{Query, State},
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    auth::identity::AuthIdentity,
    error::{AppError, ErrorResponse},
    messaging::handlers::validate_identity,
    state::AppState,
};

/// Default number of matching users returned by search.
const SEARCH_LIMIT_DEFAULT: i64 = 10;
/// Maximum number of matching users returned by search.
const SEARCH_LIMIT_MAX: i64 = 20;

/// Search terms and result-count limit for public user discovery.
#[derive(Debug, Deserialize)]
pub struct UserSearchQuery {
    /// Case-insensitive substring matched against username or display name.
    q: String,
    /// Maximum results to return; defaults to 10 and cannot exceed 20.
    limit: Option<i64>,
}

/// Public account fields available to user search.
#[derive(Debug, Serialize, ToSchema)]
pub struct UserSearchResult {
    /// Stable user UUID.
    id: Uuid,
    /// Public username.
    username: String,
    /// Public display name.
    display_name: String,
}

/// Find users by a case-insensitive substring of username or display name.
///
/// Results omit the authenticated user and never select or return email.
#[utoipa::path(
    get,
    path = "/users/search",
    tag = "Users",
    security(("BearerAuth" = [])),
    params(
        ("q" = String, Query, description = "Search text, 1 to 50 characters"),
        ("limit" = Option<i64>, Query, description = "Result count, defaults to 10 and is capped at 20")
    ),
    responses(
        (status = 200, description = "Matching public user profiles", body = [UserSearchResult]),
        (status = 400, description = "Invalid search text or limit", body = ErrorResponse),
        (status = 401, description = "Authentication required", body = ErrorResponse),
        (status = 500, description = "Database error", body = ErrorResponse)
    )
)]
pub(crate) async fn search_users(
    State(state): State<AppState>,
    identity: AuthIdentity,
    Query(query): Query<UserSearchQuery>,
) -> Result<Json<Vec<UserSearchResult>>, AppError> {
    validate_identity(&state, identity).await?;
    let search = query.q.trim();
    let length = search.chars().count();
    if !(1..=50).contains(&length) {
        return Err(AppError::Validation(
            "q must contain 1 to 50 characters".into(),
        ));
    }
    let limit = query.limit.unwrap_or(SEARCH_LIMIT_DEFAULT);
    if !(1..=SEARCH_LIMIT_MAX).contains(&limit) {
        return Err(AppError::Validation(format!(
            "limit must be between 1 and {SEARCH_LIMIT_MAX}"
        )));
    }

    let client = state.pool.get().await.map_err(|error| {
        tracing::error!(cause = %error, "database connection checkout failed during user search");
        AppError::Internal
    })?;
    let rows = client
        .query(
            "SELECT id, username, display_name FROM users \
         WHERE id <> $1 AND (position(lower($2) in lower(username)) > 0 \
                            OR position(lower($2) in lower(display_name)) > 0) \
         ORDER BY lower(username), id LIMIT $3",
            &[&identity.user_id, &search, &limit],
        )
        .await
        .map_err(|error| {
            tracing::error!(cause = %error, "user search query failed");
            AppError::Internal
        })?;

    Ok(Json(
        rows.into_iter()
            .map(|row| UserSearchResult {
                id: row.get("id"),
                username: row.get("username"),
                display_name: row.get("display_name"),
            })
            .collect(),
    ))
}
