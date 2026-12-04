//! Backend library for the ChatISEN HTTP service.
//!
//! The backend binary assembles these modules into the Axum application and
//! starts the PostgreSQL-backed server.

/// Authentication endpoints, token handling, and password utilities.
pub mod auth;
/// 1-to-1 audio/video calls: lifecycle, signaling, history and TURN credentials.
pub mod calls;
/// Application configuration loaded from environment variables.
pub mod config;
/// Shared API error types and their HTTP response mapping.
pub mod error;
/// Conversation, participant, and message endpoints.
pub mod messaging;
/// Prometheus metrics and the private exposition endpoint.
pub mod metrics;
/// Redis connection lifecycle and availability state.
pub mod redis_bus;
/// HTTP route construction and health checks.
pub mod routes;
/// State shared by request handlers.
pub mod state;
/// Authenticated public user search endpoints.
pub mod users;
/// Authenticated WebSocket gateway and single-use connection tickets.
pub mod websocket;
