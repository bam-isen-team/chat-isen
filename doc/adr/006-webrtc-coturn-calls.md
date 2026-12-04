# ADR-006: One-to-One Calls — WebRTC with Coturn

| | |
|---|---|
| **Status** | Accepted |
| **Date** | 2026-12-04 |
| **Deciders** | chat-isen team |
| **Scope** | Browser audio/video calls, call signalling, NAT traversal, and media relay |
| **Relates to** | ADR-005; `docs/deployment.md`; `backend/src/calls/` |

## Context

Chat ISEN supports one-to-one audio/video calls in browsers. Media should flow directly between participants when network conditions permit, while call setup, authorization, and lifecycle state remain under backend control. Users behind restrictive NATs or firewalls need a relay fallback. The current backend implements call lifecycle and WebRTC offer/answer/ICE signalling over authenticated WebSockets; the browser can obtain call-scoped STUN/TURN configuration from the API. Coturn is used locally and in the GCP design.

The current frontend includes call UI and signalling modules, but the deployment documentation notes that a production `RTCPeerConnection` client path is not yet complete. This ADR records the target architecture and does not claim that every media path is already implemented in the UI.

## Decision

**We will use browser WebRTC for one-to-one media, WebSockets for signalling, and Coturn for STUN/TURN traversal and relay.**

- Use WebRTC's peer connection APIs for audio/video media between two participants.
- Carry offer, answer, and ICE candidate messages over the authenticated WebSocket channel.
- Keep call membership, permissions, and lifecycle transitions in the backend and PostgreSQL.
- Issue temporary, call-scoped TURN credentials from the backend; keep the shared secret on the backend and Coturn only.
- Run Coturn as a separate service. Production TURN rules deny private, loopback, link-local, and other prohibited relay destinations.
- Use direct peer-to-peer media where possible and relay media through TURN when direct connectivity fails.

## Consequences

**Positive**

- WebRTC is built into modern browsers and encrypts media transport between peers.
- Direct peer connections avoid routing all media through the application server when network paths allow it.
- TURN provides a practical fallback for NAT and firewall restrictions.
- Separating signalling and media keeps the backend out of the media path during normal peer-to-peer calls.

**Negative / accepted risks**

- NAT traversal, ICE negotiation, device permissions, codec behavior, and network changes make calls more complex than chat.
- TURN relay traffic consumes bandwidth and has infrastructure cost; users on restricted networks may rely on it heavily.
- Peer-to-peer calls are limited to one-to-one in this design. Group calls would need an SFU or another media architecture.
- The call UI and signalling modules do not by themselves prove end-to-end media readiness; the browser peer-connection integration remains an implementation milestone.

## Alternatives considered

**Server-Sent Events or WebSockets for audio/video media** — rejected because:

- *Strengths*: would reuse existing backend connections and infrastructure.
- *Reasons for rejection*: these transports are suitable for signalling and events, not efficient real-time audio/video media transport with adaptive congestion and ICE support.

**Always relay media through the Rust backend** — rejected because:

- *Strengths*: central routing and simpler peer connectivity model.
- *Reasons for rejection*: it would make the application backend responsible for high-bandwidth media forwarding and scale media capacity together with API traffic.

**Use an SFU such as LiveKit or mediasoup from the start** — rejected because:

- *Strengths*: supports group calls, centralized forwarding, and more controlled media routing.
- *Reasons for rejection*: the current product scope is one-to-one calls. An SFU adds a media service and operational complexity before group calls are required. Revisit this decision if conferences become a product requirement.

**Omit TURN and rely on STUN/direct connectivity** — rejected because:

- *Strengths*: no relay bandwidth cost and simpler operations.
- *Reasons for rejection*: some NAT and firewall combinations cannot establish a direct peer path. TURN is required for a useful fallback.

## References

- `backend/src/calls/`, `backend/src/websocket.rs`
- `frontend/src/calls/`
- `docs/deployment.md` (Coturn configuration and ICE verification)
- `terraform/README.md` (separate TURN VM and firewall rules)
- `doc/diagram_text/architexture.md` (one-to-one WebRTC target)
