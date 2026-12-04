//! Authenticated WebSocket connections and short-lived connection tickets.
//!
//! Browsers cannot attach an `Authorization` header to a WebSocket handshake.
//! This module therefore issues a one-use ticket over the authenticated HTTP
//! API and requires it in the first WebSocket frame, as specified by ADR-001.

use std::{
    collections::{HashMap, HashSet},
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
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    auth::identity::AuthIdentity,
    calls::{
        model::{CallResponse, CallStatus, CallType, EndReason},
        service::{self as call_service, CallError},
        signal::{SensitiveText, WebRtcSignal},
    },
    error::{AppError, ErrorResponse},
    messaging::{
        events::{MessagingEvent, ParticipantReceiptMarkers, PresenceUpdatedEvent, ReceiptKind},
        handlers::MessageResponse,
        service,
    },
    state::AppState,
};

/// A ticket can only be used shortly after it was requested.
const WS_TICKET_TTL: Duration = Duration::from_secs(30);
/// An upgraded client must provide its ticket promptly.
const WS_AUTH_TIMEOUT: Duration = Duration::from_secs(10);
/// Custom close code for failed authentication after the WebSocket upgrade.
const WS_UNAUTHORIZED_CLOSE_CODE: u16 = 4401;
/// Interval between server ping frames used to detect stale connections.
const WS_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(15);
/// Maximum time to wait for a pong before dropping a stale connection.
const WS_HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(30);

/// In-process count of authenticated sockets per user, supporting multiple tabs.
#[derive(Default)]
pub(crate) struct PresenceStore {
    connections: Mutex<HashMap<Uuid, usize>>,
}

impl PresenceStore {
    /// Add a socket and report whether this is the user's first connection.
    fn connect(&self, user_id: Uuid) -> Result<bool, ()> {
        let mut connections = self.connections.lock().map_err(|_| ())?;
        let count = connections.entry(user_id).or_default();
        let first = *count == 0;
        *count += 1;
        Ok(first)
    }

    /// Remove one socket and report whether the user became offline.
    fn disconnect(&self, user_id: Uuid) -> Result<bool, ()> {
        let mut connections = self.connections.lock().map_err(|_| ())?;
        let Some(count) = connections.get_mut(&user_id) else {
            return Ok(false);
        };
        *count -= 1;
        if *count == 0 {
            connections.remove(&user_id);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Register a socket without a WebSocket (unit tests of shared presence).
    #[cfg(test)]
    pub(crate) fn connect_for_tests(&self, user_id: Uuid) {
        let _ = self.connect(user_id);
    }

    /// Unregister a socket registered with [`Self::connect_for_tests`].
    #[cfg(test)]
    pub(crate) fn disconnect_for_tests(&self, user_id: Uuid) {
        let _ = self.disconnect(user_id);
    }

    /// Number of sockets this instance holds for the user (0 if poisoned).
    pub(crate) fn count(&self, user_id: Uuid) -> usize {
        self.connections
            .lock()
            .map(|connections| connections.get(&user_id).copied().unwrap_or_default())
            .unwrap_or_default()
    }

    /// Copy of every user's local socket count, used to sync shared presence.
    pub(crate) fn snapshot(&self) -> Result<Vec<(Uuid, usize)>, ()> {
        let connections = self.connections.lock().map_err(|_| ())?;
        Ok(connections
            .iter()
            .map(|(user, count)| (*user, *count))
            .collect())
    }

    /// Return the online users from a database-authorized peer set.
    fn online_peers(&self, peer_ids: &[Uuid]) -> Result<Vec<Uuid>, ()> {
        let connections = self.connections.lock().map_err(|_| ())?;
        Ok(peer_ids
            .iter()
            .copied()
            .filter(|id| connections.contains_key(id))
            .collect())
    }
}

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

/// Application command accepted from an authenticated WebSocket client.
///
/// SDP and ICE fields use [`SensitiveText`] so a `Debug` print of a frame can
/// never write them to the logs.
#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum WsClientFrame {
    /// Ring the other member of a private two-member conversation.
    #[serde(rename = "call:invite")]
    CallInvite {
        /// Private conversation where the call happens.
        conversation_id: Uuid,
        /// The other member of the conversation.
        target_user_id: Uuid,
        /// `audio` or `video`.
        call_type: CallType,
    },
    /// Accept a ringing call (callee only).
    #[serde(rename = "call:accept")]
    CallAccept { call_id: Uuid },
    /// Decline a ringing call (callee only).
    #[serde(rename = "call:reject")]
    CallReject { call_id: Uuid },
    /// Hang up, cancel or decline a live call; `reason` is `hangup` (default) or `failed`.
    #[serde(rename = "call:hangup")]
    CallHangup {
        call_id: Uuid,
        #[serde(default)]
        reason: Option<EndReason>,
    },
    /// SDP offer for the other participant.
    #[serde(rename = "webrtc:offer")]
    WebRtcOffer { call_id: Uuid, sdp: SensitiveText },
    /// SDP answer for the other participant.
    #[serde(rename = "webrtc:answer")]
    WebRtcAnswer { call_id: Uuid, sdp: SensitiveText },
    /// Trickled ICE candidate for the other participant.
    #[serde(rename = "webrtc:ice-candidate")]
    WebRtcIceCandidate {
        call_id: Uuid,
        candidate: SensitiveText,
        #[serde(default)]
        sdp_mid: Option<String>,
        #[serde(default)]
        sdp_mline_index: Option<u16>,
    },
    /// Persist a new message and publish it to the conversation participants.
    #[serde(rename = "message:send")]
    SendMessage {
        /// Target conversation UUID.
        conversation_id: Uuid,
        /// Plain-text message content.
        content: String,
        /// Stable client-generated ID used to deduplicate retried sends.
        client_message_id: Option<Uuid>,
    },
    /// Join another conversation after checking current membership.
    #[serde(rename = "conversation:subscribe")]
    Subscribe {
        /// Conversation UUID to subscribe to.
        conversation_id: Uuid,
    },
    /// Broadcast the authenticated participant's temporary typing state.
    #[serde(rename = "typing")]
    Typing {
        /// Conversation UUID being viewed.
        conversation_id: Uuid,
        /// True when typing starts and false when it stops.
        is_typing: bool,
    },
    /// Acknowledge receipt of a message.
    #[serde(rename = "message:delivered")]
    MessageDelivered {
        /// Conversation UUID containing the message.
        conversation_id: Uuid,
        /// Message through which delivery has completed.
        message_id: Uuid,
    },
    /// Acknowledge that a message has been read.
    #[serde(rename = "message:read")]
    MessageRead {
        /// Conversation UUID containing the message.
        conversation_id: Uuid,
        /// Message through which reading has completed.
        message_id: Uuid,
    },
}

impl WsClientFrame {
    fn metric_name(&self) -> &'static str {
        match self {
            Self::CallInvite { .. } => "call_invite",
            Self::CallAccept { .. } => "call_accept",
            Self::CallReject { .. } => "call_reject",
            Self::CallHangup { .. } => "call_hangup",
            Self::WebRtcOffer { .. } => "webrtc_offer",
            Self::WebRtcAnswer { .. } => "webrtc_answer",
            Self::WebRtcIceCandidate { .. } => "webrtc_ice_candidate",
            Self::SendMessage { .. } => "message_send",
            Self::Subscribe { .. } => "conversation_subscribe",
            Self::Typing { .. } => "typing",
            Self::MessageDelivered { .. } => "message_delivered",
            Self::MessageRead { .. } => "message_read",
        }
    }
}

/// Application event sent to an authenticated WebSocket client.
#[derive(Debug, Serialize)]
#[serde(tag = "type")]
enum WsServerFrame {
    /// Online participants sharing at least one conversation with this user.
    #[serde(rename = "presence:snapshot")]
    PresenceSnapshot { online_user_ids: Vec<Uuid> },
    /// A shared participant crossed the online/offline boundary.
    #[serde(rename = "presence:update")]
    PresenceUpdate { user_id: Uuid, status: &'static str },
    /// A conversation was created for this user.
    #[serde(rename = "conversation:created")]
    ConversationCreated {
        conversation: crate::messaging::handlers::ConversationResponse,
    },
    /// A conversation the user belongs to changed.
    #[serde(rename = "conversation:updated")]
    ConversationUpdated {
        conversation: crate::messaging::handlers::ConversationResponse,
    },
    /// The user no longer belongs to a conversation.
    #[serde(rename = "conversation:removed")]
    ConversationRemoved { conversation_id: Uuid },
    /// A conversation participant started or stopped typing.
    #[serde(rename = "typing")]
    Typing {
        /// Conversation UUID being viewed.
        conversation_id: Uuid,
        /// Participant whose typing state changed.
        user_id: Uuid,
        /// Whether the participant is still typing.
        is_typing: bool,
    },
    /// Message committed to a conversation the client is subscribed to.
    #[serde(rename = "message:new")]
    MessageNew {
        /// Newly created message details.
        message: MessageResponse,
    },
    /// Private acknowledgement of a retry that matched an existing message.
    #[serde(rename = "message:sent")]
    MessageSent {
        /// Previously persisted message details.
        message: MessageResponse,
    },
    /// Conversation room subscriptions restored or extended for this socket.
    #[serde(rename = "conversations:subscribed")]
    ConversationsSubscribed {
        /// Conversation UUIDs the user is currently authorized to join.
        conversation_ids: Vec<Uuid>,
        /// Durable receipt positions to restore client message states.
        receipt_markers: Vec<ParticipantReceiptMarkers>,
    },
    /// Confirmation that a requested conversation room was joined.
    #[serde(rename = "conversation:subscribed")]
    ConversationSubscribed {
        /// Conversation UUID that was joined.
        conversation_id: Uuid,
    },
    /// Delivery marker advanced for a conversation participant.
    #[serde(rename = "message:delivered")]
    MessageDelivered {
        /// Conversation UUID containing the message.
        conversation_id: Uuid,
        /// Message through which delivery has completed.
        message_id: Uuid,
        /// Creation time of the message marker.
        message_created_at: String,
        /// Participant whose client received the message.
        user_id: Uuid,
        /// Database timestamp when the delivery marker advanced.
        delivered_at: String,
    },
    /// Read marker advanced for a conversation participant.
    #[serde(rename = "message:read")]
    MessageRead {
        /// Conversation UUID containing the message.
        conversation_id: Uuid,
        /// Message through which reading has completed.
        message_id: Uuid,
        /// Creation time of the message marker.
        message_created_at: String,
        /// Participant who read the message.
        user_id: Uuid,
        /// Database timestamp when the read marker advanced.
        read_at: String,
    },
    /// Stable error code that does not reveal internal database details.
    #[serde(rename = "error")]
    Error {
        /// Error category suitable for client handling.
        code: &'static str,
    },
    /// A call command was refused; same `error` frame, with the call it concerns.
    #[serde(rename = "error")]
    CallError {
        /// `invalid_request`, `forbidden`, `invalid_state`, `busy`,
        /// `not_supported`, `payload_too_large`, `unauthorized` or `internal_error`.
        code: &'static str,
        /// Call referenced by the refused command, when it had one.
        #[serde(skip_serializing_if = "Option::is_none")]
        call_id: Option<Uuid>,
    },
    /// Sent to the caller: the invitation is ringing (gives the `call_id`).
    #[serde(rename = "call:ringing")]
    CallRinging { call: CallResponse },
    /// Sent to every socket of the callee.
    #[serde(rename = "call:invite")]
    CallInvite { call: CallResponse },
    /// The callee accepted; other callee tabs stop ringing.
    #[serde(rename = "call:accept")]
    CallAccept { call: CallResponse },
    /// The callee declined.
    #[serde(rename = "call:reject")]
    CallReject { call: CallResponse },
    /// The call ended; `call.end_reason` says why.
    #[serde(rename = "call:hangup")]
    CallHangup { call: CallResponse },
    /// Nobody answered in time.
    #[serde(rename = "call:missed")]
    CallMissed { call: CallResponse },
    /// SDP offer from the other participant.
    #[serde(rename = "webrtc:offer")]
    WebRtcOffer {
        call_id: Uuid,
        from_user_id: Uuid,
        sdp: SensitiveText,
    },
    /// SDP answer from the other participant.
    #[serde(rename = "webrtc:answer")]
    WebRtcAnswer {
        call_id: Uuid,
        from_user_id: Uuid,
        sdp: SensitiveText,
    },
    /// ICE candidate from the other participant.
    #[serde(rename = "webrtc:ice-candidate")]
    WebRtcIceCandidate {
        call_id: Uuid,
        from_user_id: Uuid,
        candidate: SensitiveText,
        sdp_mid: Option<String>,
        sdp_mline_index: Option<u16>,
    },
}

/// Frame announcing a call transition to one of its participants.
fn call_frame(call: CallResponse, user_id: Uuid) -> WsServerFrame {
    match call.status {
        CallStatus::Ringing if call.caller_id == Some(user_id) => {
            WsServerFrame::CallRinging { call }
        }
        CallStatus::Ringing => WsServerFrame::CallInvite { call },
        CallStatus::Active => WsServerFrame::CallAccept { call },
        CallStatus::Declined => WsServerFrame::CallReject { call },
        CallStatus::Missed => WsServerFrame::CallMissed { call },
        CallStatus::Ended => WsServerFrame::CallHangup { call },
    }
}

/// Frame delivering a relayed signaling message to its recipient.
fn signal_frame(call_id: Uuid, from_user_id: Uuid, signal: WebRtcSignal) -> WsServerFrame {
    match signal {
        WebRtcSignal::Offer { sdp } => WsServerFrame::WebRtcOffer {
            call_id,
            from_user_id,
            sdp: SensitiveText(sdp),
        },
        WebRtcSignal::Answer { sdp } => WsServerFrame::WebRtcAnswer {
            call_id,
            from_user_id,
            sdp: SensitiveText(sdp),
        },
        WebRtcSignal::IceCandidate {
            candidate,
            sdp_mid,
            sdp_mline_index,
        } => WsServerFrame::WebRtcIceCandidate {
            call_id,
            from_user_id,
            candidate: SensitiveText(candidate),
            sdp_mid,
            sdp_mline_index,
        },
    }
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
    tag = "Auth",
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
        state.metrics.record_auth_attempt("websocket", false);
        close_unauthorized(&mut socket).await;
        return;
    };

    let Ok(frame) = serde_json::from_str::<WsAuthenticationFrame>(&text) else {
        state.metrics.record_auth_attempt("websocket", false);
        close_unauthorized(&mut socket).await;
        return;
    };
    if frame.frame_type != "auth" {
        state.metrics.record_auth_attempt("websocket", false);
        close_unauthorized(&mut socket).await;
        return;
    }

    let ticket_identity = match state.ws_tickets.consume(&frame.ticket) {
        Ok(Some(identity)) => identity,
        Ok(None) | Err(()) => {
            state.metrics.record_auth_attempt("websocket", false);
            close_unauthorized(&mut socket).await;
            return;
        }
    };
    if validate_ticket_identity(&state, ticket_identity)
        .await
        .is_err()
    {
        state.metrics.record_auth_attempt("websocket", false);
        close_unauthorized(&mut socket).await;
        return;
    }

    state.metrics.record_auth_attempt("websocket", true);
    let identity = AuthIdentity {
        user_id: ticket_identity.user_id,
        token_version: ticket_identity.token_version,
    };
    run_authenticated_socket(socket, state, identity).await;
}

/// Restore authorized conversation rooms and process client commands and events.
async fn run_authenticated_socket(mut socket: WebSocket, state: AppState, identity: AuthIdentity) {
    let _active_connection = state.metrics.track_ws_connection();
    // Subscribe before loading room state so messages committed during setup
    // are buffered and can be delivered after the initial confirmation.
    let mut message_events = state.messaging_events.subscribe();
    let conversation_ids = match service::list_user_conversation_ids(&state, identity).await {
        Ok(conversation_ids) => conversation_ids,
        Err(AppError::Internal) => {
            close_internal_error(&mut socket).await;
            return;
        }
        Err(_) => {
            close_unauthorized(&mut socket).await;
            return;
        }
    };
    let receipt_markers = match service::list_receipt_markers(&state, identity).await {
        Ok(markers) => markers,
        Err(AppError::Internal) => {
            close_internal_error(&mut socket).await;
            return;
        }
        Err(_) => {
            close_unauthorized(&mut socket).await;
            return;
        }
    };
    let mut subscribed_conversations: HashSet<_> = conversation_ids.iter().copied().collect();
    let peer_ids = match service::list_shared_user_ids(&state, identity.user_id).await {
        Ok(peer_ids) => peer_ids,
        Err(_) => {
            close_internal_error(&mut socket).await;
            return;
        }
    };
    let first_connection = match state.presence.connect(identity.user_id) {
        Ok(first) => first,
        Err(()) => {
            close_internal_error(&mut socket).await;
            return;
        }
    };
    if send_server_frame(
        &mut socket,
        &WsReadyFrame {
            frame_type: "connection:ready",
        },
    )
    .await
    .is_err()
    {
        let _ = state.presence.disconnect(identity.user_id);
        return;
    }
    if send_server_frame(
        &mut socket,
        &WsServerFrame::ConversationsSubscribed {
            conversation_ids,
            receipt_markers,
        },
    )
    .await
    .is_err()
    {
        let _ = state.presence.disconnect(identity.user_id);
        return;
    }
    let online_user_ids = match state.presence.online_peers(&peer_ids) {
        Ok(ids) => ids,
        Err(()) => {
            let _ = state.presence.disconnect(identity.user_id);
            close_internal_error(&mut socket).await;
            return;
        }
    };
    if send_server_frame(
        &mut socket,
        &WsServerFrame::PresenceSnapshot { online_user_ids },
    )
    .await
    .is_err()
    {
        let _ = state.presence.disconnect(identity.user_id);
        return;
    }
    if first_connection {
        publish_presence(&state, identity.user_id, peer_ids.clone(), true);
    }

    let mut heartbeat = tokio::time::interval_at(
        tokio::time::Instant::now() + WS_HEARTBEAT_INTERVAL,
        WS_HEARTBEAT_INTERVAL,
    );
    let mut last_ping_sent: Option<tokio::time::Instant> = None;

    loop {
        tokio::select! {
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        handle_client_frame(
                            &mut socket,
                            &state,
                            identity,
                            &mut subscribed_conversations,
                            &text,
                        ).await;
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        if socket.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Pong(_))) => last_ping_sent = None,
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(Message::Binary(_))) => {
                        if send_server_frame(
                            &mut socket,
                            &WsServerFrame::Error { code: "invalid_event" },
                        ).await.is_err() {
                            break;
                        }
                    }
                }
            }
            event = message_events.recv() => {
                match event {
                    Ok(MessagingEvent::MessageCreated(event))
                        if subscribed_conversations.contains(&event.conversation_id)
                            && event.recipient_ids.contains(&identity.user_id) =>
                    {
                        if send_server_frame(
                            &mut socket,
                            &WsServerFrame::MessageNew { message: event.message },
                        ).await.is_err() {
                            break;
                        }
                    }
                    Ok(MessagingEvent::ReceiptUpdated(event))
                        if subscribed_conversations.contains(&event.conversation_id)
                            && event.recipient_ids.contains(&identity.user_id) =>
                    {
                        let frame = match event.kind {
                            ReceiptKind::Delivered => WsServerFrame::MessageDelivered {
                                conversation_id: event.conversation_id,
                                message_id: event.message_id,
                                message_created_at: event.message_created_at,
                                user_id: event.user_id,
                                delivered_at: event.received_at,
                            },
                            ReceiptKind::Read => WsServerFrame::MessageRead {
                                conversation_id: event.conversation_id,
                                message_id: event.message_id,
                                message_created_at: event.message_created_at,
                                user_id: event.user_id,
                                read_at: event.received_at,
                            },
                        };
                        if send_server_frame(&mut socket, &frame).await.is_err() {
                            break;
                        }
                    }
                    Ok(MessagingEvent::TypingUpdated(event))
                        if subscribed_conversations.contains(&event.conversation_id)
                            && event.recipient_ids.contains(&identity.user_id) =>
                    {
                        if send_server_frame(
                            &mut socket,
                            &WsServerFrame::Typing {
                                conversation_id: event.conversation_id,
                                user_id: event.user_id,
                                is_typing: event.is_typing,
                            },
                        )
                        .await
                        .is_err()
                        {
                            break;
                        }
                    }
                    Ok(MessagingEvent::PresenceUpdated(event))
                        if event.recipient_ids.contains(&identity.user_id) =>
                    {
                        let status = if event.online { "online" } else { "offline" };
                        if send_server_frame(
                            &mut socket,
                            &WsServerFrame::PresenceUpdate { user_id: event.user_id, status },
                        ).await.is_err() {
                            break;
                        }
                    }
                    Ok(MessagingEvent::CallChanged(event))
                        if event.call.has_participant(identity.user_id) =>
                    {
                        if send_server_frame(&mut socket, &call_frame(event.call, identity.user_id))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Ok(MessagingEvent::WebRtcSignal(event))
                        if event.to_user_id == identity.user_id =>
                    {
                        if send_server_frame(
                            &mut socket,
                            &signal_frame(event.call_id, event.from_user_id, event.signal),
                        )
                        .await
                        .is_err()
                        {
                            break;
                        }
                    }
                    Ok(MessagingEvent::ConversationChanged(event))
                        if event.user_id == identity.user_id =>
                    {
                        subscribed_conversations.insert(event.conversation_id);
                        let frame = if event.created {
                            WsServerFrame::ConversationCreated { conversation: event.conversation }
                        } else {
                            WsServerFrame::ConversationUpdated { conversation: event.conversation }
                        };
                        if send_server_frame(&mut socket, &frame).await.is_err() {
                            break;
                        }
                    }
                    Ok(MessagingEvent::ConversationRemoved(event))
                        if event.user_id == identity.user_id =>
                    {
                        subscribed_conversations.remove(&event.conversation_id);
                        if send_server_frame(
                            &mut socket,
                            &WsServerFrame::ConversationRemoved { conversation_id: event.conversation_id },
                        ).await.is_err() {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        if send_server_frame(
                            &mut socket,
                            &WsServerFrame::Error { code: "resync_required" },
                        ).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            _ = heartbeat.tick() => {
                let now = tokio::time::Instant::now();
                if last_ping_sent.is_some_and(|sent| now.duration_since(sent) >= WS_HEARTBEAT_TIMEOUT) {
                    break;
                }
                if socket.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
                last_ping_sent = Some(now);
            }
        }
    }
    if matches!(state.presence.disconnect(identity.user_id), Ok(true))
        && let Ok(peer_ids) = service::list_shared_user_ids(&state, identity.user_id).await
    {
        publish_presence(&state, identity.user_id, peer_ids, false);
    }
}

/// Publish an online-state transition to users who share one or more rooms.
fn publish_presence(state: &AppState, user_id: Uuid, recipient_ids: Vec<Uuid>, online: bool) {
    let _ = state
        .messaging_events
        .publish(MessagingEvent::PresenceUpdated(PresenceUpdatedEvent {
            user_id,
            recipient_ids,
            online,
        }));
}

/// Apply one typed client command to the authenticated connection.
async fn handle_client_frame(
    socket: &mut WebSocket,
    state: &AppState,
    identity: AuthIdentity,
    subscribed_conversations: &mut HashSet<Uuid>,
    text: &str,
) {
    let frame = match serde_json::from_str::<WsClientFrame>(text) {
        Ok(frame) => frame,
        Err(_) => {
            state.metrics.record_ws_event("invalid");
            let _ = send_server_frame(
                socket,
                &WsServerFrame::Error {
                    code: "invalid_event",
                },
            )
            .await;
            return;
        }
    };
    state.metrics.record_ws_event(frame.metric_name());

    let (call_id, result) = match frame {
        WsClientFrame::CallInvite {
            conversation_id,
            target_user_id,
            call_type,
        } => (
            None,
            call_service::invite(state, identity, conversation_id, target_user_id, call_type)
                .await
                .map(drop),
        ),
        WsClientFrame::CallAccept { call_id } => (
            Some(call_id),
            call_service::accept(state, identity, call_id)
                .await
                .map(drop),
        ),
        WsClientFrame::CallReject { call_id } => (
            Some(call_id),
            call_service::reject(state, identity, call_id)
                .await
                .map(drop),
        ),
        WsClientFrame::CallHangup { call_id, reason } => (
            Some(call_id),
            call_service::hangup(
                state,
                identity,
                call_id,
                reason.unwrap_or(EndReason::Hangup),
            )
            .await
            .map(drop),
        ),
        WsClientFrame::WebRtcOffer { call_id, sdp } => (
            Some(call_id),
            call_service::relay_signal(
                state,
                identity,
                call_id,
                WebRtcSignal::Offer { sdp: sdp.0 },
            )
            .await,
        ),
        WsClientFrame::WebRtcAnswer { call_id, sdp } => (
            Some(call_id),
            call_service::relay_signal(
                state,
                identity,
                call_id,
                WebRtcSignal::Answer { sdp: sdp.0 },
            )
            .await,
        ),
        WsClientFrame::WebRtcIceCandidate {
            call_id,
            candidate,
            sdp_mid,
            sdp_mline_index,
        } => (
            Some(call_id),
            call_service::relay_signal(
                state,
                identity,
                call_id,
                WebRtcSignal::IceCandidate {
                    candidate: candidate.0,
                    sdp_mid,
                    sdp_mline_index,
                },
            )
            .await,
        ),
        other => {
            handle_messaging_frame(socket, state, identity, subscribed_conversations, other).await;
            return;
        }
    };
    if let Err(error) = result {
        let _ = send_server_frame(socket, &call_error_frame(error, call_id)).await;
    }
}

/// Error frame for a refused call or signaling command.
fn call_error_frame(error: CallError, call_id: Option<Uuid>) -> WsServerFrame {
    WsServerFrame::CallError {
        code: error.code(),
        call_id,
    }
}

/// Apply one messaging or room command to the authenticated connection.
async fn handle_messaging_frame(
    socket: &mut WebSocket,
    state: &AppState,
    identity: AuthIdentity,
    subscribed_conversations: &mut HashSet<Uuid>,
    frame: WsClientFrame,
) {
    match frame {
        WsClientFrame::SendMessage {
            conversation_id,
            content,
            client_message_id,
        } => match service::send_message(
            state,
            identity,
            conversation_id,
            &content,
            client_message_id,
        )
        .await
        {
            Ok(event) => {
                let _ = send_server_frame(
                    socket,
                    &WsServerFrame::MessageSent {
                        message: event.message,
                    },
                )
                .await;
            }
            Err(error) => {
                let _ = send_server_frame(
                    socket,
                    &WsServerFrame::Error {
                        code: app_error_code(&error),
                    },
                )
                .await;
            }
        },
        WsClientFrame::Subscribe { conversation_id } => {
            match service::subscribe_to_conversation(state, identity, conversation_id).await {
                Ok(()) => {
                    subscribed_conversations.insert(conversation_id);
                    let _ = send_server_frame(
                        socket,
                        &WsServerFrame::ConversationSubscribed { conversation_id },
                    )
                    .await;
                }
                Err(error) => {
                    let _ = send_server_frame(
                        socket,
                        &WsServerFrame::Error {
                            code: app_error_code(&error),
                        },
                    )
                    .await;
                }
            }
        }
        WsClientFrame::Typing {
            conversation_id,
            is_typing,
        } => {
            if let Err(error) =
                service::publish_typing(state, identity, conversation_id, is_typing).await
            {
                let _ = send_server_frame(
                    socket,
                    &WsServerFrame::Error {
                        code: app_error_code(&error),
                    },
                )
                .await;
            }
        }
        WsClientFrame::MessageDelivered {
            conversation_id,
            message_id,
        } => {
            if let Err(error) = service::record_receipt(
                state,
                identity,
                conversation_id,
                message_id,
                ReceiptKind::Delivered,
            )
            .await
            {
                let _ = send_server_frame(
                    socket,
                    &WsServerFrame::Error {
                        code: app_error_code(&error),
                    },
                )
                .await;
            }
        }
        WsClientFrame::MessageRead {
            conversation_id,
            message_id,
        } => {
            if let Err(error) = service::record_receipt(
                state,
                identity,
                conversation_id,
                message_id,
                ReceiptKind::Read,
            )
            .await
            {
                let _ = send_server_frame(
                    socket,
                    &WsServerFrame::Error {
                        code: app_error_code(&error),
                    },
                )
                .await;
            }
        }
        // Call and signaling frames are dispatched by `handle_client_frame`.
        _ => {}
    }
}

/// Map internal application errors to stable, non-sensitive WebSocket codes.
fn app_error_code(error: &AppError) -> &'static str {
    match error {
        AppError::Validation(_) => "invalid_request",
        AppError::Conflict => "conflict",
        AppError::Unauthorized | AppError::Unauthenticated => "unauthorized",
        AppError::Forbidden => "forbidden",
        AppError::StateConflict(_) => "invalid_state",
        AppError::Internal => "internal_error",
    }
}

/// Serialize and send one typed application frame to the connected client.
async fn send_server_frame(
    socket: &mut WebSocket,
    frame: &impl Serialize,
) -> Result<(), axum::Error> {
    let serialized = serde_json::to_string(frame).expect("WebSocket frames are serializable");
    socket.send(Message::Text(serialized.into())).await
}

/// Close the socket when a required database check cannot be completed.
async fn close_internal_error(socket: &mut WebSocket) {
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code: 1011,
            reason: "internal server error".into(),
        })))
        .await;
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

#[cfg(test)]
mod tests {
    use super::{WsClientFrame, WsServerFrame};
    use rstest::rstest;
    use serde_json::json;
    use uuid::Uuid;

    #[rstest]
    fn parses_a_typing_command() {
        let conversation_id = Uuid::from_u128(17);
        let frame = serde_json::from_value::<WsClientFrame>(json!({
            "type": "typing",
            "conversation_id": conversation_id,
            "is_typing": true
        }))
        .expect("valid typing command");

        assert!(matches!(
            frame,
            WsClientFrame::Typing {
                conversation_id: actual_id,
                is_typing: true
            } if actual_id == conversation_id
        ));
    }

    #[rstest]
    fn serializes_a_typing_update_with_the_websocket_protocol_shape() {
        let conversation_id = Uuid::from_u128(17);
        let user_id = Uuid::from_u128(23);
        let frame = WsServerFrame::Typing {
            conversation_id,
            user_id,
            is_typing: false,
        };

        assert_eq!(
            serde_json::to_value(frame).expect("serializable typing event"),
            json!({
                "type": "typing",
                "conversation_id": conversation_id,
                "user_id": user_id,
                "is_typing": false
            })
        );
    }
}
