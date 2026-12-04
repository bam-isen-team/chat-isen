//! Call lifecycle use cases shared by the WebSocket gateway, HTTP handlers and the sweeper.
//!
//! Every transition is one conditional SQL statement (or one transaction), so
//! concurrent requests on several instances cannot accept a call twice, revive
//! a finished call or create two live calls for the same user. Events are
//! published only after the database commit.

use uuid::Uuid;

use crate::{
    auth::identity::AuthIdentity,
    error::AppError,
    messaging::{
        events::{CallChangedEvent, MessagingEvent, WebRtcSignalEvent},
        handlers::validate_identity,
    },
    state::AppState,
};

use super::{
    model::{CALL_COLUMNS, CallResponse, CallType, EndReason, call_from_row},
    signal::{SignalRejection, WebRtcSignal},
};

/// Seed mixed into advisory-lock keys so call locks do not collide with other features.
const CALL_LOCK_SEED: i64 = 0x6361_6c6c; // "call"

/// Stable, non-sensitive reasons a call command was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallError {
    /// Malformed command (wrong target, empty payload…).
    InvalidRequest,
    /// The access token behind the socket is no longer current.
    Unauthenticated,
    /// Unknown call or conversation, or the user is not one of its participants.
    Forbidden,
    /// The call is not in a state that allows this command.
    InvalidState,
    /// The caller or the callee already has a ringing or active call.
    Busy,
    /// Calls are only available in private two-member conversations.
    NotSupported,
    /// An SDP or ICE payload exceeds its size limit.
    PayloadTooLarge,
    /// Database failure, already logged.
    Internal,
}

impl CallError {
    /// Code sent in the WebSocket `error` frame.
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid_request",
            Self::Unauthenticated => "unauthorized",
            Self::Forbidden => "forbidden",
            Self::InvalidState => "invalid_state",
            Self::Busy => "busy",
            Self::NotSupported => "not_supported",
            Self::PayloadTooLarge => "payload_too_large",
            Self::Internal => "internal_error",
        }
    }
}

impl From<AppError> for CallError {
    fn from(error: AppError) -> Self {
        match error {
            AppError::Validation(_) => Self::InvalidRequest,
            AppError::Unauthorized | AppError::Unauthenticated => Self::Unauthenticated,
            AppError::Forbidden => Self::Forbidden,
            AppError::StateConflict(_) | AppError::Conflict => Self::InvalidState,
            AppError::Internal => Self::Internal,
        }
    }
}

impl From<SignalRejection> for CallError {
    fn from(rejection: SignalRejection) -> Self {
        match rejection {
            SignalRejection::Empty => Self::InvalidRequest,
            SignalRejection::TooLarge => Self::PayloadTooLarge,
        }
    }
}

/// Log a database failure without exposing details to the client.
fn db_error(error: impl std::fmt::Display, action: &str) -> CallError {
    tracing::error!(cause = %error, action, "call database operation failed");
    CallError::Internal
}

/// Ringing delay in seconds, as the SQL `make_interval` argument.
fn ring_timeout_secs(state: &AppState) -> f64 {
    state.config.calls.ring_timeout.as_secs_f64()
}

/// Publish a committed call transition to both participants on every instance.
pub(crate) fn publish_call(state: &AppState, call: CallResponse) {
    state
        .metrics
        .record_rtc_transition(call.call_type.as_db(), call.status.as_metric());
    let _ = state
        .messaging_events
        .publish(MessagingEvent::CallChanged(CallChangedEvent { call }));
}

/// Start ringing the other member of a private conversation.
///
/// The transaction locks both users (advisory locks taken in UUID order to
/// avoid deadlocks), expires their stale ringing calls, then refuses the
/// invitation when either user still has a live call in any conversation.
///
/// # Errors
/// `forbidden` for a non-member, `not_supported` outside a private two-member
/// conversation, `invalid_request` when the target is not the other member,
/// and `busy` when either user is already in a call.
pub(crate) async fn invite(
    state: &AppState,
    identity: AuthIdentity,
    conversation_id: Uuid,
    target_user_id: Uuid,
    call_type: CallType,
) -> Result<CallResponse, CallError> {
    validate_identity(state, identity).await?;
    let caller_id = identity.user_id;
    if target_user_id == caller_id {
        return Err(CallError::InvalidRequest);
    }

    let mut client = state
        .pool
        .get()
        .await
        .map_err(|error| db_error(error, "checking out a database connection"))?;
    let _db_timer = state.metrics.time_db_operation("call_invite");
    let transaction = client
        .transaction()
        .await
        .map_err(|error| db_error(error, "starting a call transaction"))?;

    let row = transaction
        .query_opt(
            "SELECT c.kind::text AS kind, array_agg(p.user_id) AS member_ids \
             FROM conversations c \
             JOIN conversation_participants p ON p.conversation_id = c.id \
             WHERE c.id = $1 \
             GROUP BY c.kind",
            &[&conversation_id],
        )
        .await
        .map_err(|error| db_error(error, "loading call conversation"))?
        .ok_or(CallError::Forbidden)?;
    let kind: String = row.get("kind");
    let member_ids: Vec<Uuid> = row.get("member_ids");
    if !member_ids.contains(&caller_id) {
        return Err(CallError::Forbidden);
    }
    if kind != "private" || member_ids.len() != 2 {
        return Err(CallError::NotSupported);
    }
    if !member_ids.contains(&target_user_id) {
        return Err(CallError::InvalidRequest);
    }

    let mut locked = [caller_id, target_user_id];
    locked.sort();
    for user_id in locked {
        transaction
            .execute(
                "SELECT pg_advisory_xact_lock(hashtextextended($1::text, $2))",
                &[&user_id.to_string(), &CALL_LOCK_SEED],
            )
            .await
            .map_err(|error| db_error(error, "locking call participants"))?;
    }

    // The database owns ringing expiry: a call past its delay must not keep
    // the users busy just because the sweeper has not run yet.
    let expired = transaction
        .query(
            &format!(
                "UPDATE calls SET status = 'missed', end_reason = 'timeout', ended_at = now() \
                 WHERE status = 'ringing' \
                   AND started_at <= now() - make_interval(secs => $2) \
                   AND (caller_id = ANY($1) OR callee_id = ANY($1)) \
                 RETURNING {CALL_COLUMNS}"
            ),
            &[&locked.as_slice(), &ring_timeout_secs(state)],
        )
        .await
        .map_err(|error| db_error(error, "expiring stale ringing calls"))?;

    let busy = transaction
        .query_opt(
            "SELECT 1 FROM calls \
             WHERE status IN ('ringing', 'active') \
               AND (caller_id = ANY($1) OR callee_id = ANY($1)) \
             LIMIT 1",
            &[&locked.as_slice()],
        )
        .await
        .map_err(|error| db_error(error, "checking live calls"))?;
    if busy.is_some() {
        transaction
            .commit()
            .await
            .map_err(|error| db_error(error, "committing call expiry"))?;
        publish_rows(state, &expired);
        return Err(CallError::Busy);
    }

    let row = transaction
        .query_one(
            &format!(
                "INSERT INTO calls (conversation_id, caller_id, callee_id, call_type, status) \
                 VALUES ($1, $2, $3, $4::text::call_type, 'ringing') \
                 RETURNING {CALL_COLUMNS}"
            ),
            &[
                &conversation_id,
                &caller_id,
                &target_user_id,
                &call_type.as_db(),
            ],
        )
        .await
        .map_err(|error| {
            if error.code() == Some(&tokio_postgres::error::SqlState::UNIQUE_VIOLATION) {
                CallError::Busy
            } else {
                db_error(error, "creating a call")
            }
        })?;
    let call = call_from_row(&row)?;
    transaction
        .commit()
        .await
        .map_err(|error| db_error(error, "committing a new call"))?;

    publish_rows(state, &expired);
    publish_call(state, call.clone());
    Ok(call)
}

/// Accept a ringing call; only the callee can, and only before it expires.
///
/// # Errors
/// `forbidden` for a non-participant, `invalid_state` otherwise.
pub(crate) async fn accept(
    state: &AppState,
    identity: AuthIdentity,
    call_id: Uuid,
) -> Result<CallResponse, CallError> {
    validate_identity(state, identity).await?;
    let updated = execute_transition(
        state,
        &format!(
            "UPDATE calls SET status = 'active', answered_at = now() \
             WHERE id = $1 AND callee_id = $2 AND status = 'ringing' \
               AND started_at > now() - make_interval(secs => $3) \
             RETURNING {CALL_COLUMNS}"
        ),
        &[&call_id, &identity.user_id, &ring_timeout_secs(state)],
    )
    .await?;
    finish_transition(state, identity.user_id, call_id, updated).await
}

/// Decline a ringing call; only the callee can.
///
/// # Errors
/// `forbidden` for a non-participant, `invalid_state` otherwise.
pub(crate) async fn reject(
    state: &AppState,
    identity: AuthIdentity,
    call_id: Uuid,
) -> Result<CallResponse, CallError> {
    validate_identity(state, identity).await?;
    let updated = execute_transition(
        state,
        &format!(
            "UPDATE calls SET status = 'declined', end_reason = 'declined', ended_at = now() \
             WHERE id = $1 AND callee_id = $2 AND status = 'ringing' \
               AND started_at > now() - make_interval(secs => $3) \
             RETURNING {CALL_COLUMNS}"
        ),
        &[&call_id, &identity.user_id, &ring_timeout_secs(state)],
    )
    .await?;
    finish_transition(state, identity.user_id, call_id, updated).await
}

/// Hang up a live call.
///
/// While ringing, the caller cancels the call (`ended`/`hangup`) and the callee
/// declines it. An active call ends with `hangup`, or `failed` when the client
/// reports a media failure.
///
/// # Errors
/// `forbidden` for a non-participant, `invalid_state` for a finished call,
/// `invalid_request` for a reason other than `hangup` or `failed`.
pub(crate) async fn hangup(
    state: &AppState,
    identity: AuthIdentity,
    call_id: Uuid,
    reason: EndReason,
) -> Result<CallResponse, CallError> {
    if !matches!(reason, EndReason::Hangup | EndReason::Failed) {
        return Err(CallError::InvalidRequest);
    }
    validate_identity(state, identity).await?;
    let updated = execute_transition(
        state,
        &format!(
            "UPDATE calls SET \
                 status = CASE WHEN status = 'ringing' AND callee_id = $2 \
                               THEN 'declined' ELSE 'ended' END::call_status, \
                 end_reason = CASE WHEN status = 'ringing' AND callee_id = $2 THEN 'declined' \
                                   WHEN status = 'ringing' THEN 'hangup' \
                                   ELSE $3::text END::call_end_reason, \
                 ended_at = now() \
             WHERE id = $1 AND (caller_id = $2 OR callee_id = $2) \
               AND (status = 'active' \
                    OR (status = 'ringing' AND started_at > now() - make_interval(secs => $4))) \
             RETURNING {CALL_COLUMNS}"
        ),
        &[
            &call_id,
            &identity.user_id,
            &reason.as_db(),
            &ring_timeout_secs(state),
        ],
    )
    .await?;
    finish_transition(state, identity.user_id, call_id, updated).await
}

/// Relay an SDP or ICE message to the other participant of a live call.
///
/// The recipient is derived from the stored call: a client can never address
/// another user. Payloads are validated in memory and never persisted.
///
/// # Errors
/// `payload_too_large`/`invalid_request` for an invalid payload, `forbidden`
/// for a non-participant, `invalid_state` for a finished or expired call.
pub(crate) async fn relay_signal(
    state: &AppState,
    identity: AuthIdentity,
    call_id: Uuid,
    signal: WebRtcSignal,
) -> Result<(), CallError> {
    signal.validate()?;
    validate_identity(state, identity).await?;
    let call = load_live_call(state, identity.user_id, call_id).await?;
    let to_user_id = call
        .peer_of(identity.user_id)
        .ok_or(CallError::InvalidState)?;
    let _ = state
        .messaging_events
        .publish(MessagingEvent::WebRtcSignal(WebRtcSignalEvent {
            call_id,
            from_user_id: identity.user_id,
            to_user_id,
            signal,
        }));
    Ok(())
}

/// Return a call the user participates in, if it is ringing (not expired) or active.
///
/// # Errors
/// `forbidden` for an unknown call or a non-participant, `invalid_state` for a
/// finished or expired call.
pub(crate) async fn load_live_call(
    state: &AppState,
    user_id: Uuid,
    call_id: Uuid,
) -> Result<CallResponse, CallError> {
    let client = state
        .pool
        .get()
        .await
        .map_err(|error| db_error(error, "checking out a database connection"))?;
    let row = client
        .query_opt(
            &format!(
                "SELECT {CALL_COLUMNS}, \
                     (status = 'ringing' AND started_at <= now() - make_interval(secs => $2)) \
                         AS ring_expired \
                 FROM calls WHERE id = $1"
            ),
            &[&call_id, &ring_timeout_secs(state)],
        )
        .await
        .map_err(|error| db_error(error, "loading a call"))?
        .ok_or(CallError::Forbidden)?;
    let call = call_from_row(&row)?;
    if !call.has_participant(user_id) {
        return Err(CallError::Forbidden);
    }
    let ring_expired: bool = row.get("ring_expired");
    if !call.status.is_live() || ring_expired {
        return Err(CallError::InvalidState);
    }
    Ok(call)
}

/// Mark ringing calls past the delay as `missed`; safe on every instance at once.
///
/// # Errors
/// Returns `internal_error` on database failure.
pub(crate) async fn expire_ringing_calls(state: &AppState) -> Result<Vec<CallResponse>, CallError> {
    let client = state
        .pool
        .get()
        .await
        .map_err(|error| db_error(error, "checking out a database connection"))?;
    let rows = client
        .query(
            &format!(
                "UPDATE calls SET status = 'missed', end_reason = 'timeout', ended_at = now() \
                 WHERE status = 'ringing' AND started_at <= now() - make_interval(secs => $1) \
                 RETURNING {CALL_COLUMNS}"
            ),
            &[&ring_timeout_secs(state)],
        )
        .await
        .map_err(|error| db_error(error, "expiring ringing calls"))?;
    rows.iter()
        .map(|row| call_from_row(row).map_err(CallError::from))
        .collect()
}

/// Every ringing or active call, for the disconnection sweeper.
///
/// # Errors
/// Returns `internal_error` on database failure.
pub(crate) async fn list_live_calls(state: &AppState) -> Result<Vec<CallResponse>, CallError> {
    let client = state
        .pool
        .get()
        .await
        .map_err(|error| db_error(error, "checking out a database connection"))?;
    let rows = client
        .query(
            &format!("SELECT {CALL_COLUMNS} FROM calls WHERE status IN ('ringing', 'active')"),
            &[],
        )
        .await
        .map_err(|error| db_error(error, "listing live calls"))?;
    rows.iter()
        .map(|row| call_from_row(row).map_err(CallError::from))
        .collect()
}

/// End a live call because a participant disappeared. Returns `None` when
/// another instance (or a participant) already finished it.
///
/// # Errors
/// Returns `internal_error` on database failure.
pub(crate) async fn end_disconnected_call(
    state: &AppState,
    call_id: Uuid,
) -> Result<Option<CallResponse>, CallError> {
    let client = state
        .pool
        .get()
        .await
        .map_err(|error| db_error(error, "checking out a database connection"))?;
    let _db_timer = state.metrics.time_db_operation("call_transition");
    client
        .query_opt(
            &format!(
                "UPDATE calls SET status = 'ended', end_reason = 'disconnected', ended_at = now() \
                 WHERE id = $1 AND status IN ('ringing', 'active') \
                 RETURNING {CALL_COLUMNS}"
            ),
            &[&call_id],
        )
        .await
        .map_err(|error| db_error(error, "ending a disconnected call"))?
        .as_ref()
        .map(call_from_row)
        .transpose()
        .map_err(Into::into)
}

/// Run one conditional transition and return the updated call, if any.
async fn execute_transition(
    state: &AppState,
    statement: &str,
    params: &[&(dyn tokio_postgres::types::ToSql + Sync)],
) -> Result<Option<CallResponse>, CallError> {
    let client = state
        .pool
        .get()
        .await
        .map_err(|error| db_error(error, "checking out a database connection"))?;
    client
        .query_opt(statement, params)
        .await
        .map_err(|error| db_error(error, "updating a call"))?
        .as_ref()
        .map(call_from_row)
        .transpose()
        .map_err(Into::into)
}

/// Publish a successful transition, or explain why the conditional update matched nothing.
async fn finish_transition(
    state: &AppState,
    user_id: Uuid,
    call_id: Uuid,
    updated: Option<CallResponse>,
) -> Result<CallResponse, CallError> {
    if let Some(call) = updated {
        publish_call(state, call.clone());
        return Ok(call);
    }
    match load_live_call(state, user_id, call_id).await {
        // Live and visible, but the command does not apply (e.g. the caller
        // trying to accept their own call).
        Ok(_) => Err(CallError::InvalidState),
        Err(CallError::InvalidState) => {
            // An expired ringing call answers `invalid_state`; let the sweeper
            // publish `call:missed` right away instead of on its next tick.
            if let Ok(expired) = expire_ringing_calls(state).await {
                for call in expired {
                    publish_call(state, call);
                }
            }
            Err(CallError::InvalidState)
        }
        Err(error) => Err(error),
    }
}

/// Publish calls returned by an `UPDATE … RETURNING` statement.
fn publish_rows(state: &AppState, rows: &[tokio_postgres::Row]) {
    for row in rows {
        if let Ok(call) = call_from_row(row) {
            publish_call(state, call);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::CallError;
    use crate::{calls::signal::SignalRejection, error::AppError};
    use rstest::rstest;

    #[rstest]
    #[case(CallError::InvalidRequest, "invalid_request")]
    #[case(CallError::Unauthenticated, "unauthorized")]
    #[case(CallError::Forbidden, "forbidden")]
    #[case(CallError::InvalidState, "invalid_state")]
    #[case(CallError::Busy, "busy")]
    #[case(CallError::NotSupported, "not_supported")]
    #[case(CallError::PayloadTooLarge, "payload_too_large")]
    #[case(CallError::Internal, "internal_error")]
    fn exposes_stable_error_codes(#[case] error: CallError, #[case] code: &str) {
        assert_eq!(error.code(), code);
    }

    #[rstest]
    #[case(AppError::Forbidden, CallError::Forbidden)]
    #[case(AppError::Unauthenticated, CallError::Unauthenticated)]
    #[case(AppError::Internal, CallError::Internal)]
    fn maps_shared_application_errors(#[case] error: AppError, #[case] expected: CallError) {
        assert_eq!(CallError::from(error), expected);
    }

    #[rstest]
    #[case(SignalRejection::Empty, CallError::InvalidRequest)]
    #[case(SignalRejection::TooLarge, CallError::PayloadTooLarge)]
    fn maps_signal_rejections(#[case] rejection: SignalRejection, #[case] expected: CallError) {
        assert_eq!(CallError::from(rejection), expected);
    }
}
