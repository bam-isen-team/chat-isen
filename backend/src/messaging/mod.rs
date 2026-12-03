//! Conversation and message business module.
//!
//! This module follows the backend's feature layout: HTTP entry points live
//! in `handlers`, reusable business operations in `service`, persistence in
//! `repository`, and internal domain notifications in `events`.

/// Internal events published after a message is committed.
pub(crate) mod events;
/// HTTP handlers and request/response types for conversations and messages.
pub mod handlers;
/// Strongly typed participant role shared by API and database handling.
mod member_role;
/// PostgreSQL operations used by messaging business operations.
pub(crate) mod repository;
/// Business operations shared by HTTP and WebSocket entry points.
pub(crate) mod service;

pub(crate) use events::MessagingEventBus;
