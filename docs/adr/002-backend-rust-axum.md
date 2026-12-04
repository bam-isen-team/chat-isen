# ADR-002: Backend Language and HTTP Framework — Rust and Axum

| | |
|---|---|
| **Status** | Accepted |
| **Date** | 2026-12-04 |
| **Deciders** | chat-isen team |
| **Scope** | Backend API, WebSocket gateway, background tasks, backend deployment |
| **Relates to** | ADR-001; `backend/Cargo.toml`; architecture diagram |

## Context

The backend serves authenticated HTTP APIs and long-lived WebSocket connections for chat, presence, and call signalling. It performs concurrent database and Redis I/O and runs background call-cleanup and connection-management tasks. The project needs predictable resource use, explicit handling of errors and shared state, and a stack that can support a small service without a large runtime platform.

The current implementation uses Rust 2024, Tokio, Axum 0.8, and `tokio-postgres`. This ADR records that choice and the alternatives considered; exact dependency versions remain managed in `Cargo.toml` and `Cargo.lock`.

## Decision

**We will implement the backend in Rust using Tokio and Axum.**

- Use Tokio for asynchronous I/O and task scheduling.
- Use Axum for HTTP routing, middleware integration, and its WebSocket upgrade support.
- Keep application behavior in feature modules (auth, messaging, calls) and share a bounded application state.
- Use typed request/response structures and explicit error mapping at the HTTP boundary.

## Consequences

**Positive**

- Rust's type system and ownership rules catch many invalid states and data races before deployment.
- Tokio and Axum handle many concurrent sockets without requiring one operating-system thread per connection.
- The chosen libraries provide direct support for the project's HTTP, WebSocket, and asynchronous PostgreSQL needs.
- A single compiled service is straightforward to package as a container.

**Negative / accepted risks**

- Rust has a steeper learning curve and slower initial development for contributors unfamiliar with its ownership model.
- Compilation and dependency upgrades can take longer than in interpreted or JIT-based stacks.
- Async Rust requires care around blocking work and task lifetimes; code review and focused tests remain important.

## Alternatives considered

**TypeScript on Node.js (for example NestJS or Fastify)** — rejected because:

- *Strengths*: one language across frontend and backend, a large ecosystem, quick iteration, and mature WebSocket support.
- *Reasons for rejection*: the team selected Rust for compile-time guarantees and a compact asynchronous service. Maintaining separate server and browser type systems is accepted.

**Go with `net/http` or a framework such as Gin** — rejected because:

- *Strengths*: simple deployment, approachable concurrency, fast builds, and good operational tooling.
- *Reasons for rejection*: Rust was selected for stronger compile-time modeling of ownership and errors; the project already uses Rust across backend modules.

**Python with FastAPI** — rejected because:

- *Strengths*: fast prototyping, readable APIs, and a broad library ecosystem.
- *Reasons for rejection*: the team preferred a compiled service and Rust's explicit concurrency model for the long-lived WebSocket workload.

**Actix Web or Rocket instead of Axum** — rejected because:

- *Strengths*: mature Rust web frameworks with capable routing and middleware.
- *Reasons for rejection*: Axum integrates directly with Tokio and Tower, provides the required WebSocket support, and offers a small composable API suited to the existing service.

## References

- `backend/Cargo.toml`, `backend/src/main.rs`, `backend/src/routes.rs`
- `backend/src/websocket.rs`, `backend/src/state.rs`
- `doc/diagram_text/architexture.md`
