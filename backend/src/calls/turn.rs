//! Short-lived coturn REST credentials (`use-auth-secret`).
//!
//! coturn accepts `username = "<expiry unix time>:<user id>"` and
//! `credential = base64(HMAC-SHA1(shared secret, username))`. The secret stays
//! on the server; clients only receive credentials that expire.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use serde::Serialize;
use sha1::Sha1;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::config::TurnSettings;

/// One entry of `RTCConfiguration.iceServers`.
#[derive(Debug, Serialize, ToSchema, PartialEq, Eq)]
pub struct IceServer {
    /// `stun:`, `turn:` or `turns:` URLs.
    pub urls: Vec<String>,
    /// Temporary TURN username (`<expiry>:<user id>`); absent for STUN.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// Temporary TURN password; absent for STUN.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
}

/// ICE servers for one call participant.
#[derive(Debug, Serialize, ToSchema)]
pub struct IceServersResponse {
    /// Servers to pass to `new RTCPeerConnection({ iceServers })`.
    pub ice_servers: Vec<IceServer>,
    /// Seconds before the TURN credentials expire.
    pub ttl_seconds: u64,
}

/// Build the ICE server list for a participant at a given time.
pub(crate) fn ice_servers_for(
    settings: &TurnSettings,
    user_id: Uuid,
    now: SystemTime,
) -> IceServersResponse {
    let mut ice_servers = Vec::new();
    if !settings.stun_urls.is_empty() {
        ice_servers.push(IceServer {
            urls: settings.stun_urls.clone(),
            username: None,
            credential: None,
        });
    }
    if let (false, Some(secret)) = (settings.turn_urls.is_empty(), &settings.shared_secret) {
        let (username, credential) =
            turn_credentials(secret, user_id, now, settings.credential_ttl);
        ice_servers.push(IceServer {
            urls: settings.turn_urls.clone(),
            username: Some(username),
            credential: Some(credential),
        });
    }
    IceServersResponse {
        ice_servers,
        ttl_seconds: settings.credential_ttl.as_secs(),
    }
}

/// Sign a coturn REST username valid until `now + ttl`.
pub(crate) fn turn_credentials(
    secret: &str,
    user_id: Uuid,
    now: SystemTime,
    ttl: Duration,
) -> (String, String) {
    let expiry = now
        .checked_add(ttl)
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default();
    let username = format!("{expiry}:{user_id}");
    let mut mac =
        Hmac::<Sha1>::new_from_slice(secret.as_bytes()).expect("HMAC accepts keys of any length");
    mac.update(username.as_bytes());
    let credential = base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes());
    (username, credential)
}

#[cfg(test)]
mod tests {
    use super::{ice_servers_for, turn_credentials};
    use crate::config::TurnSettings;
    use rstest::rstest;
    use std::time::{Duration, UNIX_EPOCH};
    use uuid::Uuid;

    #[rstest]
    fn signs_credentials_like_coturn_rest_api() {
        let user = Uuid::from_u128(0x1234);
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);

        let (username, credential) =
            turn_credentials("north", user, now, Duration::from_secs(3_600));

        assert_eq!(username, format!("1700003600:{user}"));
        // Reference value: printf '1700003600:<user>' | openssl dgst -sha1 -hmac north -binary | base64
        assert_eq!(credential, "KJ1HheQPQz9Kj+CGS6I6YEbeYRI=");
    }

    #[rstest]
    fn returns_stun_without_and_turn_with_credentials() {
        let settings = TurnSettings::new(
            vec!["stun:turn.example:3478".to_owned()],
            vec!["turn:turn.example:3478?transport=udp".to_owned()],
            Some("secret".to_owned()),
            Duration::from_secs(60),
        )
        .expect("valid settings");

        let response = ice_servers_for(&settings, Uuid::from_u128(7), UNIX_EPOCH);

        assert_eq!(response.ttl_seconds, 60);
        assert_eq!(response.ice_servers.len(), 2);
        assert!(response.ice_servers[0].credential.is_none());
        assert!(
            response.ice_servers[1]
                .username
                .as_deref()
                .is_some_and(|u| u.starts_with("60:"))
        );
        let json = serde_json::to_string(&response).expect("serializable");
        assert!(!json.contains("\"secret\""));
    }

    #[rstest]
    fn returns_no_server_when_turn_is_not_configured() {
        let response = ice_servers_for(&TurnSettings::default(), Uuid::from_u128(7), UNIX_EPOCH);

        assert!(response.ice_servers.is_empty());
    }
}
