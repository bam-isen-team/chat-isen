# ADR-004: Durable Application Storage — PostgreSQL

| | |
|---|---|
| **Status** | Accepted |
| **Date** | 2026-12-04 |
| **Deciders** | chat-isen team |
| **Scope** | Users, refresh tokens, conversations, messages, receipts, and call records |
| **Relates to** | ADR-001; `db/migrations/`; `backend/src/messaging/repository.rs` |

## Context

The application stores related entities with access-control rules: users belong to conversations, members have roles, messages have receipts, and calls have participants and lifecycle states. Chat history and account data must remain durable across backend restarts. The backend is written in Rust and currently accesses SQL through `tokio-postgres` with a connection pool. Schema changes are tracked as numbered up/down SQL migrations.

## Decision

**We will use PostgreSQL as the system of record for durable application data.**

- Represent relational entities and integrity constraints in PostgreSQL tables, foreign keys, unique constraints, and indexes.
- Keep schema changes in ordered SQL migration pairs under `db/migrations/`.
- Use `tokio-postgres` and `deadpool-postgres` from the backend.
- Use PostgreSQL locally in Docker and Cloud SQL for the documented GCP deployment.
- Keep transient cross-instance event fan-out in Redis; durable chat and call state remains in PostgreSQL.

## Consequences

**Positive**

- Transactions and relational constraints suit membership, authorization, receipts, and lifecycle changes that span related records.
- SQL supports clear integrity rules and flexible queries for conversation history and participant checks.
- PostgreSQL is available locally and as a managed GCP service, keeping development and deployment behavior close.
- The migration files make schema evolution reviewable and reversible when the down migration is safe to apply.

**Negative / accepted risks**

- The backend depends on a database connection for durable operations, and database availability affects message and account workflows.
- SQL schema changes require migration discipline; the current Docker bootstrap applies migrations only to an empty volume, while existing databases need migrations applied explicitly.
- PostgreSQL operations require backups, monitoring, connection-pool sizing, and managed-service configuration.
- Relational model changes may require migrations and coordinated backend rollout.

## Alternatives considered

**MongoDB or another document database** — rejected because:

- *Strengths*: flexible document shapes and convenient storage of nested records.
- *Reasons for rejection*: conversations, memberships, roles, receipts, and calls have relationships and integrity rules that fit the relational model. No current feature requires schema-free storage.

**MySQL** — rejected because:

- *Strengths*: mature relational database, broad hosting support, and a familiar SQL model.
- *Reasons for rejection*: PostgreSQL was selected for this project and is supported by both the local image and chosen Cloud SQL deployment; no MySQL-specific advantage is required.

**SQLite** — rejected for shared environments because:

- *Strengths*: very simple local setup and no separate database service.
- *Reasons for rejection*: a server database is needed for concurrent backend instances and managed production operations. SQLite would make local behavior differ from the intended deployment.

**Persisting messages in Redis** — rejected because:

- *Strengths*: low-latency in-memory access and built-in publish/subscribe.
- *Reasons for rejection*: Redis Pub/Sub is transient and does not provide the durable history and transactional integrity required for chat. Redis is used only for cross-instance event delivery.

## References

- `db/migrations/README.md`, `db/migrations/001_schema.up.sql`
- `backend/src/state.rs`, `backend/src/messaging/repository.rs`
- `terraform/README.md` (Cloud SQL)
