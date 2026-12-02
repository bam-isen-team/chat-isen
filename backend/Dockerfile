# Build the API with the Rust toolchain, then ship only the executable.
FROM rust:1.88-alpine3.22 AS builder
WORKDIR /app

# Copy the manifest, lockfile, and source needed for a reproducible build.
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

# Development image: Compose bind-mounts the source and keeps Cargo caches in
# named volumes. Restart the backend service to rebuild after editing Rust.
FROM rust:1.88-alpine3.22 AS development
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --locked
CMD ["cargo", "run", "--locked"]

FROM alpine:3.22 AS runtime
RUN apk add --no-cache ca-certificates curl \
    && addgroup -S -g 10001 app \
    && adduser -S -D -H -u 10001 -G app app

COPY --from=builder /app/target/release/backend /usr/local/bin/backend
USER 10001:10001
EXPOSE 3000
ENTRYPOINT ["/usr/local/bin/backend"]
