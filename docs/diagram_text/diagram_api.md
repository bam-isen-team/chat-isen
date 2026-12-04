# Backend API Diagram

Routes registered in `routes.rs` and events defined by the WebSocket gateway. Profile, search, conversation, participant, and call routes require a bearer JWT. Registration and login are public; refresh and logout use the HttpOnly `refresh_token` cookie.

```mermaid
flowchart LR
    Client["Web client"]

    subgraph HTTP["HTTP API — Axum"]
        Health["GET /health<br/>GET /health/redis"]
        AuthPublic["POST /auth/register<br/>POST /auth/login<br/>POST /auth/refresh<br/>POST /auth/logout<br/>refresh/logout: HttpOnly cookie"]
        AuthUser["GET /auth/me<br/>PATCH /auth/me<br/>POST /auth/ws-ticket"]
        Users["GET /users/search?q=&limit="]
        Conversations["POST /conversations/direct<br/>POST /conversations/groups<br/>GET /conversations<br/>GET /conversations/{id}<br/>PATCH /conversations/{id}<br/>DELETE /conversations/{id}<br/>POST /conversations/{id}/leave"]
        Messages["GET /conversations/{id}/messages<br/>POST /conversations/{id}/messages<br/>GET /conversations/{id}/messages/since"]
        Participants["POST /conversations/{id}/participants<br/>DELETE /conversations/{id}/participants/{user_id}<br/>PATCH /conversations/{id}/participants/{user_id}"]
        Calls["GET /conversations/{id}/calls<br/>GET /calls/{call_id}/ice-servers"]
        Docs["GET /docs<br/>GET /api-docs/openapi.json"]
    end

    subgraph WS["WebSocket — GET /ws"]
        Ticket["1. POST /auth/ws-ticket<br/>returns a single-use ticket"]
        Handshake["2. GET /ws<br/>3. first frame: {type: auth, ticket}"]
        ClientEvents["Client → server<br/>message:send, conversation:subscribe,<br/>typing, message:delivered, message:read"]
        CallEventsIn["Client → server<br/>call:invite / accept / reject / hangup<br/>webrtc:offer / answer / ice-candidate"]
        ServerEvents["Server → client<br/>message:new / sent / delivered / read, typing,<br/>conversation:*, conversations:subscribed,<br/>presence:*, error"]
        CallEventsOut["Server → client<br/>call:ringing / invite / accept / reject /<br/>hangup / missed, webrtc:offer / answer /<br/>ice-candidate, error (call)"]
        Handshake --> ClientEvents
        Handshake --> CallEventsIn
        ClientEvents --> ServerEvents
        CallEventsIn --> CallEventsOut
    end

    subgraph Private["Private route, separate listener"]
        Metrics["GET /metrics<br/>Prometheus format"]
    end

    Client --> Health
    Client --> AuthPublic
    Client --> AuthUser
    Client --> Users
    Client --> Conversations
    Client --> Messages
    Client --> Participants
    Client --> Calls
    Client --> Docs
    Client --> Ticket
    Ticket --> Handshake
    Client <-->|"WSS / frames JSON"| Handshake

    classDef public fill:#dcfce7,stroke:#22c55e,color:#1e293b
    classDef protected fill:#dbeafe,stroke:#3b82f6,color:#1e293b
    classDef realtime fill:#ffedd5,stroke:#f97316,color:#1e293b
    class Health,AuthPublic,Docs public
    class AuthUser,Users,Conversations,Messages,Participants,Calls protected
    class Ticket,Handshake,ClientEvents,CallEventsIn,ServerEvents,CallEventsOut realtime
```

Conversation and call endpoints also check membership or the admin role, depending on the operation. The public router does not expose `/metrics`; that path is served on a separate private listener. Media flows directly between browsers over WebRTC; the backend relays signaling only.
