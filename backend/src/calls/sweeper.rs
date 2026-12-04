//! Background task that finishes calls nobody will finish explicitly.
//!
//! Every instance runs it. Each transition is a conditional `UPDATE`, so only
//! one instance wins and publishes the event, after its commit. Because the
//! state lives in PostgreSQL, the sweeper also recovers calls left behind by a
//! restart or a crashed instance:
//!
//! * `ringing` calls past the ringing delay become `missed`;
//! * a live call ends as `disconnected` when a participant has no connection
//!   on any live instance for the whole grace delay (for a ringing call, only
//!   the caller is checked: an absent callee simply lets it time out). When
//!   presence is unknown (Redis unreachable), nothing is ended.

use std::collections::{HashMap, HashSet};

use tokio::time::Instant;
use uuid::Uuid;

use crate::state::AppState;

use super::{
    model::{CallResponse, CallStatus},
    presence::UserPresence,
    service,
};

/// Start the sweeper for the lifetime of the process.
pub fn spawn_call_sweeper(state: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut offline_since: HashMap<(Uuid, Uuid), Instant> = HashMap::new();
        let mut ticker = tokio::time::interval(state.config.calls.sweep_interval);
        loop {
            ticker.tick().await;
            sweep_once(&state, &mut offline_since).await;
        }
    })
}

/// Run one sweep; `offline_since` remembers when each (call, user) pair was first seen offline.
async fn sweep_once(state: &AppState, offline_since: &mut HashMap<(Uuid, Uuid), Instant>) {
    if let Ok(expired) = service::expire_ringing_calls(state).await {
        for call in expired {
            service::publish_call(state, call);
        }
    }

    let Ok(live_calls) = service::list_live_calls(state).await else {
        return;
    };
    let now = Instant::now();
    let mut watched = HashSet::new();
    for call in live_calls {
        for user_id in watched_participants(&call) {
            watched.insert((call.id, user_id));
            match state.presence_registry.presence_of(user_id).await {
                UserPresence::Offline => {
                    let since = *offline_since.entry((call.id, user_id)).or_insert(now);
                    if now.duration_since(since) >= state.config.calls.disconnect_grace
                        && let Ok(Some(ended)) =
                            service::end_disconnected_call(state, call.id).await
                    {
                        service::publish_call(state, ended);
                    }
                }
                UserPresence::Online | UserPresence::Unknown => {
                    offline_since.remove(&(call.id, user_id));
                }
            }
        }
    }
    offline_since.retain(|key, _| watched.contains(key));
}

/// Participants whose absence ends the call.
fn watched_participants(call: &CallResponse) -> Vec<Uuid> {
    match call.status {
        CallStatus::Active => call.participant_ids(),
        CallStatus::Ringing => call.caller_id.into_iter().collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::watched_participants;
    use crate::calls::model::{CallResponse, CallStatus, CallType};
    use rstest::rstest;
    use uuid::Uuid;

    fn call(status: CallStatus) -> CallResponse {
        CallResponse {
            id: Uuid::from_u128(1),
            conversation_id: Some(Uuid::from_u128(2)),
            caller_id: Some(Uuid::from_u128(10)),
            callee_id: Some(Uuid::from_u128(20)),
            call_type: CallType::Video,
            status,
            started_at: "2026-12-03T14:00:00+00:00".to_owned(),
            answered_at: None,
            ended_at: None,
            end_reason: None,
        }
    }

    #[rstest]
    #[case(CallStatus::Active, vec![10, 20])]
    #[case(CallStatus::Ringing, vec![10])]
    #[case(CallStatus::Ended, vec![])]
    fn watches_both_peers_of_active_calls_and_only_the_ringing_caller(
        #[case] status: CallStatus,
        #[case] expected: Vec<u128>,
    ) {
        let expected: Vec<Uuid> = expected.into_iter().map(Uuid::from_u128).collect();

        assert_eq!(watched_participants(&call(status)), expected);
    }
}
