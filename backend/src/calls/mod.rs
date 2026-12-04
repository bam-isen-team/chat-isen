//! 1-to-1 audio/video calls: lifecycle, WebRTC signaling relay, history and TURN credentials.
//!
//! The backend never carries media. It stores call metadata, authorizes and
//! relays signaling between the two participants (through Redis when several
//! instances run), and signs temporary TURN credentials. Browsers exchange
//! media directly, or through the TURN server when NAT prevents it.

/// HTTP endpoints: call history and ICE servers.
pub mod handlers;
/// Call types, statuses, end reasons and API representation.
pub mod model;
/// Cross-instance presence used to detect departed participants.
pub(crate) mod presence;
/// Lifecycle transitions and signaling relay.
pub(crate) mod service;
/// SDP/ICE payloads, their limits and log redaction.
pub(crate) mod signal;
/// Background expiry of ringing calls and disconnected participants.
pub mod sweeper;
/// coturn REST credentials.
pub mod turn;

pub use sweeper::spawn_call_sweeper;
