# Backend Package Diagram

Package view of the Rust code structure and its compile-time dependencies.
Mermaid has no dedicated package-diagram syntax, so this uses a Mermaid class
diagram's namespaces as package boxes. The outer package is the Cargo package
`backend`; it contains a binary target (`src/main.rs`) and a library target
(`src/lib.rs`). Feature areas inside the library are Rust modules compiled
into that library crate, not separately deployed services. File nodes name
the Rust modules that form the dependency endpoints.

```mermaid
classDiagram
    direction LR

    namespace Backend {
        class CargoManifest["Cargo.toml"]

        namespace BinaryTarget {
            class Main["src/main.rs"]
        }

        namespace LibraryTarget {
            class LibraryRoot["src/lib.rs"]

            namespace Auth {
                class AuthHandlers["auth/handlers.rs"]
                class AuthIdentity["auth/identity.rs"]
                class AuthJwt["auth/jwt.rs"]
                class AuthPassword["auth/password.rs"]
                class AuthRateLimit["auth/rate_limit.rs"]
                class AuthTokens["auth/tokens.rs"]
            }

            namespace Calls {
                class CallsHandlers["calls/handlers.rs"]
                class CallsModel["calls/model.rs"]
                class CallsPresence["calls/presence.rs"]
                class CallsService["calls/service.rs"]
                class CallsSignal["calls/signal.rs"]
                class CallsSweeper["calls/sweeper.rs"]
                class CallsTurn["calls/turn.rs"]
            }

            namespace Messaging {
                class MessagingHandlers["messaging/handlers.rs"]
                class MessagingRole["messaging/member_role.rs"]
                class MessagingRepository["messaging/repository.rs"]
                class MessagingService["messaging/service.rs"]
                class MessagingEvents["messaging/events.rs"]
            }

            class Config["config.rs"]
            class Error["error.rs"]
            class Metrics["metrics.rs"]
            class RedisBus["redis_bus.rs"]
            class Routes["routes.rs"]
            class State["state.rs"]
            class Users["users.rs"]
            class WebSocket["websocket.rs"]
        }
    }

    namespace ExternalRustCrates {
        class Axum["axum"]
        class Tokio["tokio"]
        class DeadpoolPostgres["deadpool-postgres"]
        class TokioPostgres["tokio-postgres"]
        class RedisCrate["redis"]
        class Argon2["argon2"]
        class JsonWebToken["jsonwebtoken"]
        class Utoipa["utoipa"]
        class SwaggerUi["utoipa-swagger-ui"]
        class TowerHttp["tower-http"]
    }

    %% Cargo targets and application composition
    Main ..> LibraryRoot : imports backend crate
    Main ..> Tokio : runtime and tasks
    Main ..> DeadpoolPostgres : builds connection pool
    Main ..> TokioPostgres : PostgreSQL configuration
    Main ..> Routes : builds API routers
    Main ..> State : creates AppState
    Main ..> CallsSweeper : starts call cleanup

    %% HTTP routes call feature handlers
    Routes ..> AuthHandlers : authentication endpoints
    Routes ..> Users : user search
    Routes ..> MessagingHandlers : conversation and message endpoints
    Routes ..> CallsHandlers : call endpoints
    Routes ..> WebSocket : WebSocket routes
    Routes ..> Metrics : metrics router
    Routes ..> Axum
    Routes ..> Utoipa
    Routes ..> SwaggerUi
    Routes ..> TowerHttp

    %% Shared state and cross-feature dependencies
    State ..> Config
    State ..> Metrics
    State ..> RedisBus
    State ..> MessagingEvents : event bus
    State ..> CallsPresence : presence registry
    State ..> WebSocket : ticket and presence stores
    AuthHandlers ..> State
    AuthHandlers ..> Error
    Users ..> AuthIdentity : authenticated identity
    Users ..> MessagingHandlers : shared identity validation
    Users ..> State
    Users ..> Error
    MessagingHandlers ..> AuthIdentity
    MessagingHandlers ..> State
    MessagingHandlers ..> Error
    MessagingEvents ..> RedisBus : cross-instance events
    CallsService ..> AuthIdentity
    CallsService ..> State
    CallsService ..> MessagingEvents : shared event bus
    CallsService ..> Error
    WebSocket ..> AuthIdentity
    WebSocket ..> MessagingService
    WebSocket ..> CallsService
    WebSocket ..> State
    WebSocket ..> Axum

    %% Internal messaging dependencies
    MessagingHandlers ..> MessagingService : delegates send operation
    MessagingService ..> MessagingRepository : persists data
    MessagingService ..> MessagingEvents : publishes after commit

    %% Selected direct crate dependencies
    AuthPassword ..> Argon2 : password hashing
    AuthJwt ..> JsonWebToken : access tokens
    MessagingRepository ..> DeadpoolPostgres
    MessagingRepository ..> TokioPostgres
    RedisBus ..> RedisCrate
    RedisBus ..> Tokio
```

The namespaces represent package boundaries; arrows represent dependencies.
The diagram focuses on code packages. Browsers and runtime services such as
PostgreSQL, Redis, and Coturn belong in the deployment and sequence diagrams.

## Architecture choice: modular monolith

The backend is deployed as one service, while its code is divided into modules
by responsibility (`auth`, `users`, `messaging`, and `calls`). This keeps the
code organized without requiring separate infrastructure and deployment for
each feature area. The modules share the same process and `AppState`.
