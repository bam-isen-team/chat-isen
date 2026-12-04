# ADR-005: Realtime Delivery — WebSockets and Redis Pub/Sub

| | |
|---|---|
| **Status** | Accepted |
| **Date** | 2026-12-04 |
| **Deciders** | chat-isen team |
| **Scope** | Chat events, receipts, presence, call signalling, and cross-instance fan-out |
| **Relates to** | ADR-001, ADR-004; `doc/backend/websocket-events.md` |

## Context

The browser needs server-to-client updates for new messages, delivery/read receipts, presence, call state, and WebRTC signalling. A request/response-only API would require frequent polling. The deployment design can run more than one backend instance, so an event produced on one instance must reach sockets connected to another. PostgreSQL holds the durable records; the cross-instance channel only needs to relay events to active connections.

The current implementation authenticates WebSockets with a short-lived, single-use ticket issued through the authenticated HTTP API, then sends typed event payloads over the socket. Redis Pub/Sub relays transient events between backend instances. The Redis connection is optional during rollout and reconnects in the background.

## Decision

**We will use WebSockets for bidirectional realtime client traffic and Redis Pub/Sub for transient cross-instance fan-out.**

- Keep the HTTP API for account and resource operations; use WebSockets for live events and client commands.
- Authenticate a socket with the one-use ticket flow documented in ADR-001, rather than putting bearer tokens in a URL.
- Persist durable state in PostgreSQL before broadcasting events.
- Use Redis Pub/Sub to relay events to other instances; do not treat Pub/Sub as a durable queue or source of truth.
- Retain reconnect and health reporting behavior so Redis availability is observable.

## Consequences

**Positive**

- A single full-duplex connection supports server-initiated events and client commands with low overhead.
- The client receives updates without repeatedly polling for messages or call state.
- Redis Pub/Sub is simple to operate for ephemeral fan-out and decouples connected clients from the instance that handled a write.
- Persist-before-publish keeps the database authoritative if a live event is missed.

**Negative / accepted risks**

- WebSockets introduce connection lifecycle, heartbeat, reconnect, and per-connection resource concerns.
- Redis Pub/Sub does not retain messages; disconnected instances or subscribers can miss events and must recover durable state from PostgreSQL.
- Redis outages reduce cross-instance realtime delivery even when a single backend instance remains available.
- Presence is partly ephemeral and must be reconciled after process failure or reconnect.

## Alternatives considered

**Server-Sent Events (SSE) plus HTTP commands** — rejected because:

- *Strengths*: simple server-to-client streaming over HTTP and broad browser support.
- *Reasons for rejection*: chat commands and call signalling are bidirectional; separate streaming and command transports would add connection and ordering complexity.

**Long polling** — rejected because:

- *Strengths*: works through most HTTP infrastructure and is easy to reason about.
- *Reasons for rejection*: repeated requests add latency and overhead for a continuously active chat client.

**Polling PostgreSQL from every backend instance** — rejected because:

- *Strengths*: avoids an additional messaging service and reads from the durable source.
- *Reasons for rejection*: frequent polling creates unnecessary database load and delays delivery. Redis provides a lightweight transient notification path.

**NATS, RabbitMQ, or a durable stream** — rejected for the current scope because:

- *Strengths*: richer delivery guarantees, consumer groups, or replay depending on the product.
- *Reasons for rejection*: the present requirement is best-effort fan-out of events whose durable state is already in PostgreSQL. A durable broker would add operating and delivery semantics not currently needed.

## References

- `doc/backend/websocket-events.md`
- `backend/src/websocket.rs`, `backend/src/redis_bus.rs`, `backend/src/messaging/events.rs`
- `backend/tests/websocket_flows.rs`
- `README.md` (cross-instance integration test)
