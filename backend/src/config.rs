//! Environment-backed configuration for the backend process.

use axum::http::HeaderValue;
use std::net::SocketAddr;

/// Runtime settings for PostgreSQL, token signing, HTTP binding, and CORS.
pub struct Config {
    /// PostgreSQL connection URL. Keep credentials out of logs and responses.
    pub(crate) database_url: String,
    /// Base64-encoded secret used to sign and verify access tokens.
    pub(crate) jwt_secret: String,
    /// Socket address where the HTTP listener accepts connections.
    pub(crate) bind_addr: SocketAddr,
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
            cors_allowed_origins: vec![HeaderValue::from_static("http://localhost:5173")],
        }
    }

    /// Read database, token, bind, and optional CORS settings from the environment.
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
