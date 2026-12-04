//! Shared resources made available to Axum request handlers.

use crate::calls::presence::PresenceRegistry;
use crate::config::Config;
use crate::messaging::MessagingEventBus;
use crate::metrics::AppMetrics;
use crate::redis_bus::RedisRuntime;
use crate::websocket::{PresenceStore, WsTicketStore};

/// Cloneable application state containing the database pool and runtime configuration.
#[derive(Clone)]
pub struct AppState {
    /// Connection pool shared by database-backed handlers.
    pub(crate) pool: deadpool_postgres::Pool,
    /// Immutable settings shared across the application.
    pub(crate) config: std::sync::Arc<Config>,
    /// Process-local HTTP, workflow and database telemetry.
    pub(crate) metrics: std::sync::Arc<AppMetrics>,
    /// Short-lived one-use tickets used to authenticate WebSocket connections.
    pub(crate) ws_tickets: std::sync::Arc<WsTicketStore>,
    /// Broadcast channel for messages committed by the messaging module.
    pub(crate) messaging_events: MessagingEventBus,
    /// Redis publisher lifecycle and connection health for cross-instance events.
    pub(crate) redis: RedisRuntime,
    /// Process-local authenticated WebSocket connection counts by user.
    pub(crate) presence: std::sync::Arc<PresenceStore>,
    /// Presence across instances (Redis), used to end calls of departed users.
    pub(crate) presence_registry: PresenceRegistry,
}

impl AppState {
    /// Create request state from a connection pool and shared configuration.
    pub fn new(pool: deadpool_postgres::Pool, config: std::sync::Arc<Config>) -> Self {
        let redis = RedisRuntime::new(config.redis_url.as_deref())
            .expect("REDIS_URL was validated while loading configuration");
        // One identity per process: tags Redis events (anti-echo) and presence fields.
        let instance_id = uuid::Uuid::new_v4();
        let messaging_events = MessagingEventBus::new(redis.clone(), instance_id);
        let presence = std::sync::Arc::new(PresenceStore::default());
        let presence_registry = PresenceRegistry::new(instance_id, presence.clone(), redis.clone());
        Self {
            pool,
            config,
            metrics: std::sync::Arc::new(AppMetrics::new()),
            ws_tickets: std::sync::Arc::new(WsTicketStore::default()),
            messaging_events,
            redis,
            presence,
            presence_registry,
        }
    }
}
