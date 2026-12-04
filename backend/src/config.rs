//! Environment-backed configuration for the backend process.

use axum::http::HeaderValue;
use std::{net::SocketAddr, time::Duration};

/// Default delay before an unanswered call becomes `missed`.
const DEFAULT_CALL_RING_TIMEOUT: Duration = Duration::from_secs(30);
/// Default delay a participant may stay without any connection before an active call ends.
const DEFAULT_CALL_DISCONNECT_GRACE: Duration = Duration::from_secs(10);
/// Default interval between two runs of the call expiry sweeper.
const DEFAULT_CALL_SWEEP_INTERVAL: Duration = Duration::from_secs(5);
/// Default validity of TURN REST credentials (coturn re-checks them on refresh).
const DEFAULT_TURN_CREDENTIAL_TTL: Duration = Duration::from_secs(4 * 60 * 60);

/// Timing rules of the call lifecycle.
#[derive(Clone, Copy, Debug)]
pub struct CallSettings {
    /// Delay before a `ringing` call expires as `missed`; enforced in SQL.
    pub ring_timeout: Duration,
    /// Time a participant may have no live connection before the call ends.
    pub disconnect_grace: Duration,
    /// Interval between sweeper runs (ringing expiry and disconnected participants).
    pub sweep_interval: Duration,
}

impl Default for CallSettings {
    fn default() -> Self {
        Self {
            ring_timeout: DEFAULT_CALL_RING_TIMEOUT,
            disconnect_grace: DEFAULT_CALL_DISCONNECT_GRACE,
            sweep_interval: DEFAULT_CALL_SWEEP_INTERVAL,
        }
    }
}

/// STUN/TURN servers handed to call participants.
///
/// The shared secret signs short-lived coturn REST credentials. It must never
/// be logged, serialized or sent to clients: this type deliberately has no
/// `Debug` implementation.
#[derive(Clone)]
pub struct TurnSettings {
    /// `stun:` URLs returned without credentials.
    pub(crate) stun_urls: Vec<String>,
    /// `turn:`/`turns:` URLs returned with temporary credentials.
    pub(crate) turn_urls: Vec<String>,
    /// Secret shared with coturn (`static-auth-secret`).
    pub(crate) shared_secret: Option<String>,
    /// Validity of each issued credential.
    pub(crate) credential_ttl: Duration,
}

impl TurnSettings {
    /// Build TURN settings, checking that TURN URLs come with a shared secret.
    ///
    /// # Errors
    /// Returns an error for a URL with an unexpected scheme, TURN URLs
    /// without a secret, or a zero credential lifetime.
    pub fn new(
        stun_urls: Vec<String>,
        turn_urls: Vec<String>,
        shared_secret: Option<String>,
        credential_ttl: Duration,
    ) -> Result<Self, std::io::Error> {
        let invalid = |message: &str| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, message.to_owned())
        };
        if stun_urls
            .iter()
            .any(|url| !url.starts_with("stun:") && !url.starts_with("stuns:"))
        {
            return Err(invalid("STUN_URLS entries must start with stun: or stuns:"));
        }
        if turn_urls
            .iter()
            .any(|url| !url.starts_with("turn:") && !url.starts_with("turns:"))
        {
            return Err(invalid("TURN_URLS entries must start with turn: or turns:"));
        }
        let shared_secret = shared_secret.filter(|secret| !secret.is_empty());
        if !turn_urls.is_empty() && shared_secret.is_none() {
            return Err(invalid("TURN_URLS requires TURN_SHARED_SECRET"));
        }
        if credential_ttl.is_zero() {
            return Err(invalid("TURN_CREDENTIAL_TTL_SECS must be positive"));
        }
        Ok(Self {
            stun_urls,
            turn_urls,
            shared_secret,
            credential_ttl,
        })
    }
}

impl Default for TurnSettings {
    /// No STUN/TURN server: clients only gather host candidates.
    fn default() -> Self {
        Self {
            stun_urls: Vec::new(),
            turn_urls: Vec::new(),
            shared_secret: None,
            credential_ttl: DEFAULT_TURN_CREDENTIAL_TTL,
        }
    }
}

/// Split a comma-separated environment value into trimmed, non-empty entries.
fn split_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Read an optional positive number of seconds from the environment.
fn env_seconds(name: &str) -> Result<Option<Duration>, Box<dyn std::error::Error>> {
    match std::env::var(name) {
        Ok(value) => {
            let seconds: u64 = value.trim().parse()?;
            if seconds == 0 {
                return Err(format!("{name} must be positive").into());
            }
            Ok(Some(Duration::from_secs(seconds)))
        }
        Err(_) => Ok(None),
    }
}

/// Runtime settings for PostgreSQL, Redis, token signing, HTTP binding, and CORS.
pub struct Config {
    /// PostgreSQL connection URL. Keep credentials out of logs and responses.
    pub(crate) database_url: String,
    /// Base64-encoded secret used to sign and verify access tokens.
    pub(crate) jwt_secret: String,
    /// Socket address where the HTTP listener accepts connections.
    pub(crate) bind_addr: SocketAddr,
    /// Loopback-only socket address used by the Prometheus metrics listener.
    pub(crate) metrics_bind_addr: SocketAddr,
    /// Optional Redis URL used by the cross-instance event bus.
    pub(crate) redis_url: Option<String>,
    /// Origins allowed by the HTTP CORS policy.
    pub(crate) cors_allowed_origins: Vec<HeaderValue>,
    /// Ringing, disconnection and sweeper delays for 1-to-1 calls.
    pub(crate) calls: CallSettings,
    /// STUN/TURN servers and the secret used to sign TURN credentials.
    pub(crate) turn: TurnSettings,
}

impl Config {
    /// Construct configuration from already parsed values.
    pub fn new(database_url: String, jwt_secret: String, bind_addr: SocketAddr) -> Self {
        Self {
            database_url,
            jwt_secret,
            bind_addr,
            metrics_bind_addr: "127.0.0.1:9090"
                .parse()
                .expect("static metrics bind address is valid"),
            redis_url: None,
            cors_allowed_origins: vec![HeaderValue::from_static("http://localhost:5173")],
            calls: CallSettings::default(),
            turn: TurnSettings::default(),
        }
    }

    /// Replace the call lifecycle delays (tests use short values).
    pub fn with_call_settings(mut self, calls: CallSettings) -> Self {
        self.calls = calls;
        self
    }

    /// Configure the STUN/TURN servers returned to call participants.
    pub fn with_turn(mut self, turn: TurnSettings) -> Self {
        self.turn = turn;
        self
    }

    /// Configure Redis after validating the URL without opening a connection.
    ///
    /// # Errors
    /// Returns an error when the value is not a valid Redis connection URL.
    pub fn with_redis_url(mut self, redis_url: String) -> Result<Self, redis::RedisError> {
        redis::Client::open(redis_url.as_str())?;
        self.redis_url = Some(redis_url);
        Ok(self)
    }

    /// Read database, token, bind, Redis, call, TURN, metrics and optional CORS settings from the environment.
    ///
    /// Optional metrics variable: `METRICS_BIND_ADDR` (default
    /// `127.0.0.1:9090`; keep it private to the host).
    /// Optional call variables: `CALL_RING_TIMEOUT_SECS` (default 30),
    /// `STUN_URLS` and `TURN_URLS` (comma-separated), `TURN_SHARED_SECRET`
    /// (required with `TURN_URLS`) and `TURN_CREDENTIAL_TTL_SECS` (default 14400).
    ///
    /// # Errors
    /// `CORS_ALLOWED_ORIGINS` is a comma-separated list. When it is absent,
    /// only the local Vite origin is allowed. Returns an error if a required
    /// variable is absent or any configured value is invalid.
    pub fn from_env() -> Result<Self, Box<dyn std::error::Error>> {
        let mut config = Self::new(
            std::env::var("DATABASE_URL")?,
            std::env::var("JWT_SECRET")?,
            std::env::var("BACKEND_BIND_ADDR")?.parse()?,
        );

        if let Ok(address) = std::env::var("METRICS_BIND_ADDR") {
            config.metrics_bind_addr = address.parse()?;
        }

        if let Ok(redis_url) = std::env::var("REDIS_URL") {
            config = config.with_redis_url(redis_url)?;
        }

        if let Some(ring_timeout) = env_seconds("CALL_RING_TIMEOUT_SECS")? {
            config.calls.ring_timeout = ring_timeout;
        }
        let turn_urls = std::env::var("TURN_URLS")
            .map(|value| split_list(&value))
            .unwrap_or_default();
        let stun_urls = std::env::var("STUN_URLS")
            .map(|value| split_list(&value))
            .unwrap_or_default();
        config.turn = TurnSettings::new(
            stun_urls,
            turn_urls,
            std::env::var("TURN_SHARED_SECRET").ok(),
            env_seconds("TURN_CREDENTIAL_TTL_SECS")?.unwrap_or(DEFAULT_TURN_CREDENTIAL_TTL),
        )?;

        if let Ok(origins) = std::env::var("CORS_ALLOWED_ORIGINS") {
            let parsed = origins
                .split(',')
                .map(|origin| {
                    let origin = origin.trim();
                    if origin.is_empty() {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "CORS_ALLOWED_ORIGINS must not contain empty entries",
                        ));
                    }
                    HeaderValue::try_from(origin).map_err(std::io::Error::other)
                })
                .collect::<Result<Vec<_>, _>>()?;
            if parsed.is_empty() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "CORS_ALLOWED_ORIGINS must contain at least one origin",
                )
                .into());
            }
            config.cors_allowed_origins = parsed;
        }

        Ok(config)
    }

    /// Parse the configured database URL into a PostgreSQL connection configuration.
    ///
    /// # Errors
    /// Returns the PostgreSQL parser error when the URL is malformed.
    pub fn database_config(&self) -> Result<tokio_postgres::Config, tokio_postgres::Error> {
        self.database_url.parse()
    }

    /// Return the address used by the HTTP listener.
    pub fn bind_addr(&self) -> SocketAddr {
        self.bind_addr
    }

    /// Return the address used by the private Prometheus listener.
    pub fn metrics_bind_addr(&self) -> SocketAddr {
        self.metrics_bind_addr
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, TurnSettings, split_list};
    use rstest::rstest;
    use std::time::Duration;

    fn test_config() -> Config {
        Config::new(
            "postgres://test:test@localhost:5432/chatisen_test".to_owned(),
            "test-secret".to_owned(),
            "127.0.0.1:3000".parse().expect("valid bind address"),
        )
    }

    #[rstest]
    fn redis_url_is_optional_for_existing_configurations() {
        let config = test_config();

        assert!(config.redis_url.is_none());
    }

    #[rstest]
    fn metrics_listener_defaults_to_loopback() {
        assert_eq!(
            test_config().metrics_bind_addr(),
            "127.0.0.1:9090".parse().expect("valid loopback address")
        );
    }

    #[rstest]
    fn accepts_a_valid_redis_url() {
        let config = test_config()
            .with_redis_url("redis://localhost:6379/".to_owned())
            .expect("valid Redis URL");

        assert_eq!(config.redis_url.as_deref(), Some("redis://localhost:6379/"));
    }

    #[rstest]
    #[case("")]
    #[case("http://localhost:6379/")]
    #[case("not a redis url")]
    fn rejects_an_invalid_redis_url(#[case] redis_url: &str) {
        let result = test_config().with_redis_url(redis_url.to_owned());

        assert!(result.is_err());
    }

    #[rstest]
    fn calls_ring_for_thirty_seconds_by_default() {
        assert_eq!(test_config().calls.ring_timeout, Duration::from_secs(30));
    }

    #[rstest]
    fn splits_comma_separated_urls_and_drops_blanks() {
        assert_eq!(
            split_list(" turn:a:3478 , ,turn:a:3478?transport=tcp"),
            vec![
                "turn:a:3478".to_owned(),
                "turn:a:3478?transport=tcp".to_owned()
            ]
        );
    }

    #[rstest]
    #[case(vec![], vec!["turn:t.example:3478"], None)]
    #[case(vec![], vec!["turn:t.example:3478"], Some(""))]
    #[case(vec!["http://t.example"], vec![], None)]
    #[case(vec![], vec!["stun:t.example:3478"], Some("secret"))]
    fn rejects_inconsistent_turn_settings(
        #[case] stun: Vec<&str>,
        #[case] turn: Vec<&str>,
        #[case] secret: Option<&str>,
    ) {
        let owned = |urls: Vec<&str>| urls.into_iter().map(str::to_owned).collect();
        let result = TurnSettings::new(
            owned(stun),
            owned(turn),
            secret.map(str::to_owned),
            Duration::from_secs(60),
        );

        assert!(result.is_err());
    }

    #[rstest]
    fn accepts_turn_urls_with_a_secret() {
        let settings = TurnSettings::new(
            vec!["stun:t.example:3478".to_owned()],
            vec!["turn:t.example:3478?transport=udp".to_owned()],
            Some("shared".to_owned()),
            Duration::from_secs(60),
        )
        .expect("consistent TURN settings");

        assert_eq!(settings.turn_urls.len(), 1);
    }
}
