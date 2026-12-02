//! Authenticated WebSocket connections and short-lived connection tickets.
//!
//! Browsers cannot attach an `Authorization` header to a WebSocket handshake.
//! This module therefore issues a one-use ticket over the authenticated HTTP
//! API and requires it in the first WebSocket frame, as specified by ADR-001.

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use axum::{
    Json,
    extract::{
        State, WebSocketUpgrade,
        ws::{CloseFrame, Message, WebSocket},
    },
    http::StatusCode,
    response::IntoResponse,
};
use futures_util::SinkExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    auth::identity::AuthIdentity,
    error::{AppError, ErrorResponse},
    state::AppState,
};

/// A ticket can only be used shortly after it was requested.
const WS_TICKET_TTL: Duration = Duration::from_secs(30);
/// An upgraded client must provide its ticket promptly.
const WS_AUTH_TIMEOUT: Duration = Duration::from_secs(10);
/// Custom close code for failed authentication after the WebSocket upgrade.
const WS_UNAUTHORIZED_CLOSE_CODE: u16 = 4401;

/// Identity associated with an issued WebSocket ticket.
#[derive(Clone, Copy)]
struct TicketIdentity {
    /// User UUID certified by the access token.
    user_id: Uuid,
    /// Token version checked again when the WebSocket ticket is consumed.
    token_version: i64,
}

/// A stored ticket identity and its monotonic expiration time.
struct StoredTicket {
    /// Identity that may consume this ticket once.
    identity: TicketIdentity,
    /// Expiration measured by the process monotonic clock.
    expires_at: Instant,
}

/// In-memory storage for short-lived, single-use WebSocket tickets.
///
/// Tickets are held only for the lifetime of this backend process, are stored
/// by SHA-256 digest, and are removed as soon as a client presents them.
#[derive(Default)]
pub(crate) struct WsTicketStore {
    /// Ticket digest to authenticated identity and expiration.
    tickets: Mutex<HashMap<[u8; 32], StoredTicket>>,
}

impl WsTicketStore {
    /// Create a random one-use ticket for an authenticated identity.
    ///
    /// # Errors
    /// Returns an error if the ticket store mutex was poisoned.
    fn issue(&self, identity: TicketIdentity) -> Result<String, ()> {
        let raw_ticket = Uuid::new_v4().simple().to_string();
        let digest = ticket_digest(&raw_ticket);
        let expires_at = Instant::now() + WS_TICKET_TTL;
        let mut tickets = self.tickets.lock().map_err(|_| ())?;
        tickets.retain(|_, ticket| ticket.expires_at > Instant::now());
        tickets.insert(
            digest,
            StoredTicket {
                identity,
                expires_at,
            },
        );
        Ok(raw_ticket)
    }

    /// Consume a ticket once and return the identity it represents.
    ///
    /// Expired, unknown, and previously consumed tickets all return `None`.
    ///
    /// # Errors
    /// Returns an error if the ticket store mutex was poisoned.
    fn consume(&self, raw_ticket: &str) -> Result<Option<TicketIdentity>, ()> {
        let mut tickets = self.tickets.lock().map_err(|_| ())?;
        let ticket = tickets.remove(&ticket_digest(raw_ticket));
        Ok(ticket
            .filter(|stored| stored.expires_at > Instant::now())
            .map(|stored| stored.identity))
    }
}

/// Public response returned when a WebSocket ticket is issued.
#[derive(Debug, Serialize, ToSchema)]
pub struct WsTicketResponse {
    /// Opaque, single-use credential to place in the first WebSocket frame.
    pub ticket: String,
    /// Number of seconds before the ticket expires.
    pub expires_in_seconds: u64,
}

/// First client frame accepted by the WebSocket gateway.
#[derive(Debug, Deserialize)]
struct WsAuthenticationFrame {
    /// Frame discriminator; must be `auth`.
    #[serde(rename = "type")]
    frame_type: String,
    /// Single-use value returned by `POST /auth/ws-ticket`.
    ticket: String,
}

/// Success frame sent once the ticket and current account are verified.
#[derive(Debug, Serialize)]
struct WsReadyFrame {
    /// Frame discriminator used by clients to confirm gateway authentication.
    #[serde(rename = "type")]
    frame_type: &'static str,
}

/// Error frame sent when the first client frame cannot authenticate.
#[derive(Debug, Serialize)]
struct WsAuthenticationErrorFrame {
    /// Frame discriminator used for a failed authentication attempt.
    #[serde(rename = "type")]
    frame_type: &'static str,
    /// Stable, non-sensitive failure code.
    code: &'static str,
}

/// Issue a single-use ticket for a WebSocket connection.
///
/// The access token is verified by [`AuthIdentity`], and the current database
/// token version is checked before any ticket is created. The returned ticket
/// expires after 30 seconds and is never logged or stored in plaintext.
///
/// # Errors
/// Returns `401` for a missing, invalid, or stale access token and `500` for
/// database or in-memory ticket-store failures.
#[utoipa::path(
    post,
    path = "/auth/ws-ticket",
    tag = "Authentication",
    security(("BearerAuth" = [])),
    responses(
        (status = 201, description = "Single-use WebSocket ticket created", body = WsTicketResponse),
        (status = 401, description = "Access token is missing, invalid, or stale", body = ErrorResponse),
        (status = 500, description = "Ticket service is unavailable", body = ErrorResponse)
    )
)]
pub(crate) async fn create_ws_ticket(
    State(state): State<AppState>,
    identity: AuthIdentity,
) -> Result<(StatusCode, Json<WsTicketResponse>), AppError> {
    validate_identity(&state, identity).await?;
    let ticket_identity = TicketIdentity {
        user_id: identity.user_id,
        token_version: identity.token_version,
    };
    let ticket = state
        .ws_tickets
        .issue(ticket_identity)
        .map_err(|_| AppError::Internal)?;

    Ok((
        StatusCode::CREATED,
        Json(WsTicketResponse {
            ticket,
            expires_in_seconds: WS_TICKET_TTL.as_secs(),
        }),
    ))
}

/// Upgrade an HTTP request to an authenticated WebSocket session.
///
/// The connection is upgraded before authentication because browsers cannot
/// send the session's bearer header in the WebSocket handshake. The first
/// frame must contain the single-use ticket; unauthenticated clients receive
/// a stable error and close code `4401`.
pub(crate) async fn websocket_upgrade(
    State(state): State<AppState>,
    upgrade: WebSocketUpgrade,
) -> impl IntoResponse {
    upgrade.on_upgrade(move |socket| handle_socket(socket, state))
}

/// Authenticate a new socket and keep the authenticated connection alive.
async fn handle_socket(mut socket: WebSocket, state: AppState) {
    let first_frame = tokio::time::timeout(WS_AUTH_TIMEOUT, socket.recv()).await;
    let Ok(Some(Ok(Message::Text(text)))) = first_frame else {
        close_unauthorized(&mut socket).await;
        return;
    };

    let Ok(frame) = serde_json::from_str::<WsAuthenticationFrame>(&text) else {
        close_unauthorized(&mut socket).await;
        return;
    };
    if frame.frame_type != "auth" {
        close_unauthorized(&mut socket).await;
        return;
    }

    let identity = match state.ws_tickets.consume(&frame.ticket) {
        Ok(Some(identity)) => identity,
        Ok(None) | Err(()) => {
            close_unauthorized(&mut socket).await;
            return;
        }
    };
    if validate_ticket_identity(&state, identity).await.is_err() {
        close_unauthorized(&mut socket).await;
        return;
    }

    let ready = serde_json::to_string(&WsReadyFrame {
        frame_type: "connection:ready",
    })
    .expect("WebSocket ready frame is serializable");
    if socket.send(Message::Text(ready.into())).await.is_err() {
        return;
    }

    // Keep the connection open and answer control pings. Conversation rooms
    // and application events are added in the following implementation step.
    while let Some(Ok(message)) = socket.recv().await {
        match message {
            Message::Ping(payload) => {
                if socket.send(Message::Pong(payload)).await.is_err() {
                    break;
                }
            }
            Message::Close(_) => break,
            Message::Text(_) | Message::Binary(_) | Message::Pong(_) => {}
        }
    }
}

/// Send a stable authentication error and close the socket with code `4401`.
async fn close_unauthorized(socket: &mut WebSocket) {
    let error = serde_json::to_string(&WsAuthenticationErrorFrame {
        frame_type: "error",
        code: "unauthorized",
    })
    .expect("WebSocket error frame is serializable");
    let _ = socket.send(Message::Text(error.into())).await;
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code: WS_UNAUTHORIZED_CLOSE_CODE,
            reason: "unauthorized".into(),
        })))
        .await;
}

/// Verify that the ticket's user still exists and its access token is current.
async fn validate_ticket_identity(
    state: &AppState,
    identity: TicketIdentity,
) -> Result<(), AppError> {
    let client = state.pool.get().await.map_err(|error| {
        tracing::error!(cause = %error, "checking out a database connection for WebSocket auth failed");
        AppError::Internal
    })?;
    let row = client
        .query_opt(
            "SELECT token_version FROM users WHERE id = $1",
            &[&identity.user_id],
        )
        .await
        .map_err(|error| {
            tracing::error!(cause = %error, "checking the WebSocket account failed");
            AppError::Internal
        })?
        .ok_or(AppError::Unauthenticated)?;
    let current_version: i32 = row.get("token_version");
    if i64::from(current_version) != identity.token_version {
        return Err(AppError::Unauthenticated);
    }
    Ok(())
}

/// Confirm the access token's token version against the live user record.
async fn validate_identity(state: &AppState, identity: AuthIdentity) -> Result<(), AppError> {
    validate_ticket_identity(
        state,
        TicketIdentity {
            user_id: identity.user_id,
            token_version: identity.token_version,
        },
    )
    .await
}

/// Hash ticket values before using them as keys in the in-memory ticket map.
fn ticket_digest(ticket: &str) -> [u8; 32] {
    Sha256::digest(ticket.as_bytes()).into()
}
