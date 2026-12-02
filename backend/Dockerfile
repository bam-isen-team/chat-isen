# Build the API with the Rust toolchain, then ship only the executable.
FROM rust:1.89-bookworm AS builder
WORKDIR /app

# Copy the manifest, lockfile, and source needed for a reproducible build.
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

# Development image: Compose bind-mounts the source and keeps Cargo caches in
# named volumes. Restart the backend service to rebuild after editing Rust.
FROM rust:1.89-bookworm AS development
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --locked
CMD ["cargo", "run", "--locked"]

FROM gcr.io/distroless/cc-debian13:nonroot AS runtime
COPY --from=builder /app/target/release/backend /backend
EXPOSE 3000
ENTRYPOINT ["/backend"]
