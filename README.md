# Chat ISEN

Chat ISEN is a chat application with a Rust/Axum backend, PostgreSQL database,
and Preact frontend.

## Backend development with Docker

Requirements: Docker with the Compose plugin on Linux. The local Coturn
service uses host networking and binds only to loopback.

1. If you do not already have a `.env` file, create one from the example and
   adjust values if needed:

   ```sh
   cp .env.example .env
   ```

2. Generate a development-only shared secret and put it in `.env` as
   `TURN_SHARED_SECRET` (it must be the same value used by the backend and
   local Coturn):

   ```sh
   openssl rand -base64 48
   ```

3. Build and start the backend, PostgreSQL, Redis Pub/Sub, and local Coturn:

   ```sh
   docker compose up --build
   ```

   The API is available at <http://localhost:3000>, its database-backed health
   endpoint is <http://localhost:3000/health>, Redis health is at
   <http://localhost:3000/health/redis>, and Swagger UI is at
   <http://localhost:3000/docs>. PostgreSQL is exposed on port 5432 by default.
   Set `BACKEND_PORT` or `POSTGRES_PORT` in `.env` if those ports are already
   in use. The backend source directory is mounted into the development
   container; restart it with `docker compose restart backend` after editing
   Rust code to rebuild and load the changes.

4. Stop the services while keeping the database data:

   ```sh
   docker compose down
   ```

5. Reset the local database and apply all migrations from scratch:

   ```sh
   docker compose down -v
   docker compose up --build
   ```

   Removing the `db_data` volume permanently deletes the local database. The
   PostgreSQL image applies the numbered `*.up.sql` migrations only when the
   data volume is empty. If you keep an existing volume, apply newly added
   migrations manually as described in [db/migrations/README.md](db/migrations/README.md).

The checked-in `.env.example` contains local development credentials only.
Keep real `.env` values private and replace the sample JWT signing secret for
any shared environment.

See [docs/deployment.md](docs/deployment.md) for local STUN/TURN setup,
authenticated ICE configuration, and the GCP deployment and verification
steps.

## Cross-instance WebSocket integration test

The Redis WebSocket integration test starts two backend servers against a
dedicated PostgreSQL database whose name ends in `_test` and a dedicated Redis
instance. Apply migrations 001 through 003 before running it:

```sh
TEST_DATABASE_URL="postgres://<test-user>:<test-password>@localhost:5432/chatisen_test" \
TEST_REDIS_URL="redis://localhost:6379/" \
cargo test --manifest-path backend/Cargo.toml --test websocket_flows \
  redis_relays_messages_and_receipts_between_websocket_instances_once \
  -- --ignored --exact
```
