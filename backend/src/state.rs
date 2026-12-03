//! Shared resources made available to Axum request handlers.

use crate::config::Config;
use crate::messaging::MessagingEventBus;
use crate::redis_bus::RedisRuntime;
use crate::websocket::{PresenceStore, WsTicketStore};

/// Cloneable application state containing the database pool and runtime configuration.
#[derive(Clone)]
pub struct AppState {
    /// Connection pool shared by database-backed handlers.
    pub(crate) pool: deadpool_postgres::Pool,
    /// Immutable settings shared across the application.
    pub(crate) config: std::sync::Arc<Config>,
    /// Short-lived one-use tickets used to authenticate WebSocket connections.
    pub(crate) ws_tickets: std::sync::Arc<WsTicketStore>,
    /// Broadcast channel for messages committed by the messaging module.
    pub(crate) messaging_events: MessagingEventBus,
    /// Redis publisher lifecycle and connection health for cross-instance events.
    pub(crate) redis: RedisRuntime,
    /// Process-local authenticated WebSocket connection counts by user.
    pub(crate) presence: std::sync::Arc<PresenceStore>,
}

impl AppState {
    /// Create request state from a connection pool and shared configuration.
    pub fn new(pool: deadpool_postgres::Pool, config: std::sync::Arc<Config>) -> Self {
        let redis = RedisRuntime::new(config.redis_url.as_deref())
            .expect("REDIS_URL was validated while loading configuration");
        let messaging_events = MessagingEventBus::new(redis.clone());
        Self {
            pool,
            config,
            ws_tickets: std::sync::Arc::new(WsTicketStore::default()),
            messaging_events,
            redis,
            presence: std::sync::Arc::new(PresenceStore::default()),
        }
    }
}
