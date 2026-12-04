//! Call vocabulary shared by the database, the HTTP API and WebSocket frames.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::error::AppError;

/// Media requested for a call.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum CallType {
    /// Microphone only.
    Audio,
    /// Microphone and camera.
    Video,
}

/// Lifecycle state of a call.
///
/// `ringing` → `active` → `ended`, or `ringing` → `declined` / `missed` / `ended`.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum CallStatus {
    /// The invitation is waiting for an answer.
    Ringing,
    /// The callee accepted; media flows between the browsers.
    Active,
    /// The callee refused the invitation.
    Declined,
    /// Nobody answered before the ringing delay elapsed.
    Missed,
    /// The call finished after a hang-up, a failure or a disconnection.
    Ended,
}

/// Why a call finished.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum EndReason {
    /// A participant hung up, or the caller cancelled while ringing.
    Hangup,
    /// The callee refused the invitation.
    Declined,
    /// Nobody answered in time.
    Timeout,
    /// A participant kept no connection beyond the grace delay.
    Disconnected,
    /// A client reported that the media connection failed.
    Failed,
}

impl CallType {
    /// PostgreSQL `call_type` label.
    pub(crate) fn as_db(self) -> &'static str {
        match self {
            Self::Audio => "audio",
            Self::Video => "video",
        }
    }

    fn from_db(label: &str) -> Option<Self> {
        match label {
            "audio" => Some(Self::Audio),
            "video" => Some(Self::Video),
            _ => None,
        }
    }
}

impl CallStatus {
    /// Stable metric label for a committed lifecycle transition.
    pub(crate) fn as_metric(self) -> &'static str {
        match self {
            Self::Ringing => "ringing",
            Self::Active => "active",
            Self::Declined => "declined",
            Self::Missed => "missed",
            Self::Ended => "ended",
        }
    }

    fn from_db(label: &str) -> Option<Self> {
        match label {
            "ringing" => Some(Self::Ringing),
            "active" => Some(Self::Active),
            "declined" => Some(Self::Declined),
            "missed" => Some(Self::Missed),
            "ended" => Some(Self::Ended),
            _ => None,
        }
    }

    /// Whether the call still accepts signaling.
    pub(crate) fn is_live(self) -> bool {
        matches!(self, Self::Ringing | Self::Active)
    }
}

impl EndReason {
    /// PostgreSQL `call_end_reason` label.
    pub(crate) fn as_db(self) -> &'static str {
        match self {
            Self::Hangup => "hangup",
            Self::Declined => "declined",
            Self::Timeout => "timeout",
            Self::Disconnected => "disconnected",
            Self::Failed => "failed",
        }
    }

    fn from_db(label: &str) -> Option<Self> {
        match label {
            "hangup" => Some(Self::Hangup),
            "declined" => Some(Self::Declined),
            "timeout" => Some(Self::Timeout),
            "disconnected" => Some(Self::Disconnected),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// Call metadata exposed to participants. SDP and ICE data are never stored.
#[derive(Clone, Debug, Deserialize, Serialize, ToSchema)]
pub struct CallResponse {
    /// Call UUID referenced by every call and WebRTC frame.
    pub id: Uuid,
    /// Private conversation the call belongs to (null if it was deleted).
    pub conversation_id: Option<Uuid>,
    /// User who started the call (null if the account was deleted).
    pub caller_id: Option<Uuid>,
    /// User who was invited (null if the account was deleted).
    pub callee_id: Option<Uuid>,
    /// Requested media.
    pub call_type: CallType,
    /// Current lifecycle state.
    pub status: CallStatus,
    /// RFC 3339 time when ringing started.
    pub started_at: String,
    /// RFC 3339 time when the callee accepted.
    pub answered_at: Option<String>,
    /// RFC 3339 time when the call finished.
    pub ended_at: Option<String>,
    /// Why the call finished.
    pub end_reason: Option<EndReason>,
}

impl CallResponse {
    /// Return the other participant of a 1-to-1 call.
    pub(crate) fn peer_of(&self, user_id: Uuid) -> Option<Uuid> {
        if self.caller_id == Some(user_id) {
            self.callee_id
        } else if self.callee_id == Some(user_id) {
            self.caller_id
        } else {
            None
        }
    }

    /// Whether the user is the caller or the callee.
    pub(crate) fn has_participant(&self, user_id: Uuid) -> bool {
        self.caller_id == Some(user_id) || self.callee_id == Some(user_id)
    }

    /// Users who receive lifecycle events for this call.
    pub(crate) fn participant_ids(&self) -> Vec<Uuid> {
        self.caller_id.into_iter().chain(self.callee_id).collect()
    }
}

/// Column list selected or returned for a call; enums are read as text.
pub(crate) const CALL_COLUMNS: &str = "id, conversation_id, caller_id, callee_id, \
     call_type::text AS call_type, status::text AS status, \
     started_at, answered_at, ended_at, end_reason::text AS end_reason";

/// Map a row selected with [`CALL_COLUMNS`] to its API representation.
pub(crate) fn call_from_row(row: &tokio_postgres::Row) -> Result<CallResponse, AppError> {
    let unknown = |column: &str, value: &str| {
        tracing::error!(column, value, "database returned an unknown call label");
        AppError::Internal
    };
    let call_type: String = row.get("call_type");
    let status: String = row.get("status");
    let end_reason: Option<String> = row.get("end_reason");
    let started_at: DateTime<Utc> = row.get("started_at");
    let answered_at: Option<DateTime<Utc>> = row.get("answered_at");
    let ended_at: Option<DateTime<Utc>> = row.get("ended_at");
    Ok(CallResponse {
        id: row.get("id"),
        conversation_id: row.get("conversation_id"),
        caller_id: row.get("caller_id"),
        callee_id: row.get("callee_id"),
        call_type: CallType::from_db(&call_type).ok_or_else(|| unknown("call_type", &call_type))?,
        status: CallStatus::from_db(&status).ok_or_else(|| unknown("status", &status))?,
        started_at: started_at.to_rfc3339(),
        answered_at: answered_at.map(|value| value.to_rfc3339()),
        ended_at: ended_at.map(|value| value.to_rfc3339()),
        end_reason: end_reason
            .map(|value| EndReason::from_db(&value).ok_or_else(|| unknown("end_reason", &value)))
            .transpose()?,
    })
}

#[cfg(test)]
mod tests {
    use super::{CallResponse, CallStatus, CallType, EndReason};
    use rstest::rstest;
    use serde_json::json;
    use uuid::Uuid;

    fn call(caller: u128, callee: u128) -> CallResponse {
        CallResponse {
            id: Uuid::from_u128(1),
            conversation_id: Some(Uuid::from_u128(2)),
            caller_id: Some(Uuid::from_u128(caller)),
            callee_id: Some(Uuid::from_u128(callee)),
            call_type: CallType::Audio,
            status: CallStatus::Ringing,
            started_at: "2026-12-03T14:00:00+00:00".to_owned(),
            answered_at: None,
            ended_at: None,
            end_reason: None,
        }
    }

    #[rstest]
    #[case(CallType::Audio, "audio")]
    #[case(CallType::Video, "video")]
    fn call_types_match_database_and_json_labels(#[case] value: CallType, #[case] label: &str) {
        assert_eq!(value.as_db(), label);
        assert_eq!(CallType::from_db(label), Some(value));
        assert_eq!(
            serde_json::to_value(value).expect("serializable"),
            json!(label)
        );
    }

    #[rstest]
    #[case(EndReason::Hangup, "hangup")]
    #[case(EndReason::Declined, "declined")]
    #[case(EndReason::Timeout, "timeout")]
    #[case(EndReason::Disconnected, "disconnected")]
    #[case(EndReason::Failed, "failed")]
    fn end_reasons_match_database_labels(#[case] value: EndReason, #[case] label: &str) {
        assert_eq!(value.as_db(), label);
        assert_eq!(EndReason::from_db(label), Some(value));
    }

    #[rstest]
    #[case(CallStatus::Ringing, true)]
    #[case(CallStatus::Active, true)]
    #[case(CallStatus::Declined, false)]
    #[case(CallStatus::Missed, false)]
    #[case(CallStatus::Ended, false)]
    fn only_ringing_and_active_calls_are_live(#[case] status: CallStatus, #[case] live: bool) {
        assert_eq!(status.is_live(), live);
    }

    #[rstest]
    fn finds_the_peer_of_each_participant_only() {
        let call = call(10, 20);

        assert_eq!(call.peer_of(Uuid::from_u128(10)), Some(Uuid::from_u128(20)));
        assert_eq!(call.peer_of(Uuid::from_u128(20)), Some(Uuid::from_u128(10)));
        assert_eq!(call.peer_of(Uuid::from_u128(30)), None);
        assert!(!call.has_participant(Uuid::from_u128(30)));
        assert_eq!(call.participant_ids().len(), 2);
    }
}
