# Architecture Decision Records

This directory records the significant architecture and technology choices for
Chat ISEN. Each ADR covers one decision. Accepted decisions are changed by
writing a new ADR that supersedes the earlier one.

| ADR | Decision | Status |
|---|---|---|
| [ADR-001](001-auth-strategy.md) | Authentication with short-lived JWT access tokens and rotating refresh tokens | Accepted |
| [ADR-002](002-backend-rust-axum.md) | Backend language and framework: Rust, Tokio, and Axum | Accepted |
| [ADR-003](003-frontend-preact-vite-typescript.md) | Web client: Preact, TypeScript, and Vite | Accepted |
| [ADR-004](004-postgresql-persistence.md) | Durable application storage: PostgreSQL | Accepted |
| [ADR-005](005-realtime-websocket-redis.md) | Realtime delivery: WebSockets and Redis Pub/Sub | Accepted |
| [ADR-006](006-webrtc-coturn-calls.md) | One-to-one calls: WebRTC with Coturn | Accepted |
| [ADR-007](007-gcp-terraform-containers.md) | Deployment: GCP, Terraform, containers, and Firebase Hosting | Accepted |

Use [the template](000-adr-template.md) for future decisions.
