# Backend Package Diagram

Modules and dependencies found in `backend/src`.

```mermaid
flowchart TB
    subgraph Backend["backend — Rust / Axum"]
        Main["main.rs<br/>startup, configuration, background tasks"]
        Routes["routes.rs<br/>HTTP router, OpenAPI, Swagger"]
        State["state.rs<br/>shared AppState"]
        Config["config.rs<br/>runtime configuration"]
        Error["error.rs<br/>errors and HTTP responses"]
        Auth["auth<br/>JWTs, passwords, refresh tokens,<br/>rate limiting"]
        Users["users.rs<br/>profile search"]
        Messaging["messaging<br/>handlers, services, repository,<br/>events and roles"]
        Calls["calls<br/>lifecycle, signaling,<br/>presence, TURN, expiration"]
        WebSocket["websocket.rs<br/>tickets, WS connections,<br/>real-time frames"]
        Redis["redis_bus.rs<br/>Redis publishing and availability"]
        Metrics["metrics.rs<br/>Prometheus metrics"]
    end

    Postgres[("PostgreSQL<br/>users, refresh tokens,<br/>conversations, messages, calls")]
    RedisSvc[("Redis Pub/Sub<br/>cross-instance events and presence")]
    Turn["TURN service<br/>temporary ICE credentials"]
    ClientA["Browser A"]
    ClientB["Browser B"]

    Main --> Routes
    Main --> State
    Main --> Config
    Routes --> Auth
    Routes --> Users
    Routes --> Messaging
    Routes --> Calls
    Routes --> WebSocket
    Routes --> Metrics
    State --> Config
    State --> Redis
    State --> Messaging
    State --> Calls
    State --> WebSocket
    Auth --> Postgres
    Users --> Postgres
    Messaging --> Postgres
    Messaging --> Redis
    Calls --> Postgres
    Calls --> Turn
    Calls --> Redis
    WebSocket --> Auth
    WebSocket --> Messaging
    WebSocket --> Calls
    WebSocket --> Redis
    Redis --> RedisSvc
    ClientA -->|"HTTP / JSON"| Routes
    ClientA <-->|"WebSocket: chat, receipts, signaling"| WebSocket
    ClientA <-->|"peer-to-peer WebRTC media"| ClientB

    classDef external fill:#eef2ff,stroke:#6366f1,color:#1e293b
    class Postgres,RedisSvc,Turn,ClientA,ClientB external
```

## Architecture choice: modular monolith

Chat ISEN is a school project with a limited scope and limited time and
operational resources. We chose a modular monolith instead of microservices:
maintaining, deploying, and monitoring several independent services would add
cost and complexity that are not justified for this project.

The backend is therefore deployed as one service, while its code is divided
into modules by responsibility (`auth`, `users`, `messaging`, and `calls`).
This keeps the code organized without requiring separate infrastructure and
operations for each module.

`attachments` and `quality_metrics` are defined by the migrations but are not used by the current handlers. Active metrics are exposed to Prometheus through the private router.
