//! Environment-backed configuration for the backend process.

use axum::http::HeaderValue;
use std::net::SocketAddr;

/// Runtime settings for PostgreSQL, Redis, token signing, HTTP binding, and CORS.
pub struct Config {
    /// PostgreSQL connection URL. Keep credentials out of logs and responses.
    pub(crate) database_url: String,
    /// Base64-encoded secret used to sign and verify access tokens.
    pub(crate) jwt_secret: String,
    /// Socket address where the HTTP listener accepts connections.
    pub(crate) bind_addr: SocketAddr,
    /// Optional Redis URL used by the cross-instance event bus.
    pub(crate) redis_url: Option<String>,
    /// Origins allowed by the HTTP CORS policy.
    pub(crate) cors_allowed_origins: Vec<HeaderValue>,
}

impl Config {
    /// Construct configuration from already parsed values.
    pub fn new(database_url: String, jwt_secret: String, bind_addr: SocketAddr) -> Self {
        Self {
            database_url,
            jwt_secret,
            bind_addr,
            redis_url: None,
            cors_allowed_origins: vec![HeaderValue::from_static("http://localhost:5173")],
        }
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

    /// Read database, token, bind, Redis, and optional CORS settings from the environment.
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

        if let Ok(redis_url) = std::env::var("REDIS_URL") {
            config = config.with_redis_url(redis_url)?;
        }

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
}

#[cfg(test)]
mod tests {
    use super::Config;
    use rstest::rstest;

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
}
