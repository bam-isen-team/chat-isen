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

## Interfaces by module

The endpoints below are registered in `backend/src/routes.rs`. Protected
endpoints require `Authorization: Bearer <access-token>` unless noted.

| Module | REST interface | Access and purpose |
|---|---|---|
| Auth | `POST /auth/register`, `POST /auth/login`, `POST /auth/refresh`, `POST /auth/logout`, `GET /auth/me`, `PATCH /auth/me` | Register/login are public. Refresh and logout use the HttpOnly `refresh_token` cookie. Profile routes require a bearer token. |
| Auth / WebSocket gateway | `POST /auth/ws-ticket` | Bearer token required; issues a short-lived, single-use WebSocket ticket. |
| Users | `GET /users/search?q=&limit=` | Bearer token required; searches public user profiles. |
| Messaging | `POST /conversations/direct`, `POST /conversations/groups`, `GET /conversations`, `GET /conversations/{id}`, `PATCH /conversations/{id}`, `DELETE /conversations/{id}`, `POST /conversations/{id}/leave` | Bearer token required; conversation membership and admin role are checked where relevant. |
| Messaging | `GET /conversations/{id}/messages`, `POST /conversations/{id}/messages`, `GET /conversations/{id}/messages/since` | Bearer token required; history, send and catch-up. |
| Messaging | `POST /conversations/{id}/participants`, `DELETE /conversations/{id}/participants/{user_id}`, `PATCH /conversations/{id}/participants/{user_id}` | Bearer token required; member and role management. |
| Calls | `GET /conversations/{id}/calls`, `GET /calls/{call_id}/ice-servers` | Bearer token required; call history and temporary ICE/TURN configuration for call participants. |
| System | `GET /health`, `GET /health/redis` | Health endpoints. |

`GET /docs` serves Swagger UI and `GET /api-docs/openapi.json` serves the
generated REST contract. The source annotations live with the handlers and
DTOs and are assembled in `backend/src/routes.rs`. The checked-in backend uses
Utoipa 6, whose generated document is OpenAPI **3.1.0**. OpenAPI 3.1.0 is
accepted for this project.

### REST DTO class diagram

This diagram summarizes the request and response types used by the modules.
It is a view of API DTOs, not the persistence/domain class diagram in
`diagram_class.md`.

```mermaid
classDiagram
    direction LR

    class RegisterRequest {
        username
        email
        password
    }
    class LoginRequest {
        email
        password
    }
    class UpdateProfileRequest {
        display_name
    }
    class AuthResponse {
        access_token
    }
    class UserResponse {
        id
        username
        email
        display_name
    }
    class WsTicketResponse {
        ticket
        expires_in_seconds
    }
    AuthResponse *-- UserResponse

    class UserSearchResult {
        id
        username
        display_name
    }

    class CreateDirectRequest {
        user_id
    }
    class CreateGroupRequest {
        name
        participant_ids
    }
    class ConversationResponse {
        id
        kind
        name
        created_by
        created_at
        updated_at
        role
    }
    class ConversationParticipantResponse {
        user_id
        username
        display_name
        role
    }
    class AddParticipantRequest {
        user_id
    }
    class RenameGroupRequest {
        name
    }
    class ChangeParticipantRoleRequest {
        role
    }
    class SendMessageRequest {
        content
        client_message_id
    }
    class MessageResponse {
        id
        conversation_id
        sender_id
        content
        client_message_id
        created_at
        updated_at
    }
    class MessagesPage {
        messages
        has_more
        next_before_created_at
        next_before_id
    }
    class MessagesSincePage {
        messages
        has_more
        next_after_created_at
        next_after_id
    }
    class MemberRole {
        <<enumeration>>
        member
        admin
    }
    ConversationResponse *-- "0..*" ConversationParticipantResponse
    ConversationResponse ..> MemberRole
    ConversationParticipantResponse ..> MemberRole
    MessagesPage *-- "0..*" MessageResponse
    MessagesSincePage *-- "0..*" MessageResponse

    class CallsPage {
        calls
        has_more
        next_before_started_at
        next_before_id
    }
    class CallResponse {
        id
        conversation_id
        caller_id
        callee_id
        call_type
        status
        started_at
        answered_at
        ended_at
        end_reason
    }
    class CallType {
        <<enumeration>>
        audio
        video
    }
    class CallStatus {
        <<enumeration>>
        ringing
        active
        declined
        missed
        ended
    }
    class EndReason {
        <<enumeration>>
        hangup
        declined
        timeout
        disconnected
        failed
    }
    class IceServersResponse {
        ice_servers
        ttl_seconds
    }
    class IceServer {
        urls
        username
        credential
    }
    CallsPage *-- "0..*" CallResponse
    CallResponse ..> CallType
    CallResponse ..> CallStatus
    CallResponse ..> EndReason
    IceServersResponse *-- "1..*" IceServer

    class ErrorResponse {
        error
    }
```

### WebSocket data and topics

The socket is `GET /ws`. The client first sends an `AuthFrame` with the
single-use ticket from `POST /auth/ws-ticket`; after `connection:ready`, the
following typed frames are available. `message:new`, conversation events,
receipts, typing, call lifecycle, and WebRTC signaling are delivered only to
authorized participants. SDP and ICE data are relayed and are not persisted.

```mermaid
classDiagram
    direction LR

    class AuthFrame {
        type: auth
        ticket
    }
    class ReadyFrame {
        type connection_ready
    }

    class MessageSendFrame {
        conversation_id
        content
        client_message_id optional
    }
    class ConversationSubscribeFrame {
        conversation_id
    }
    class TypingFrame {
        conversation_id
        is_typing
    }
    class ReceiptFrame {
        conversation_id
        message_id
    }
    class CallInviteFrame {
        conversation_id
        target_user_id
        call_type
    }
    class CallActionFrame {
        call_id
    }
    class CallHangupFrame {
        call_id
        reason optional
    }
    class WebRtcDescriptionFrame {
        call_id
        sdp
    }
    class IceCandidateFrame {
        call_id
        candidate
        sdp_mid optional
        sdp_mline_index optional
    }

    class MessageTopic {
        <<topic>>
        message:send
        message:new
        message:sent
    }
    class ReceiptTopics {
        <<topic>>
        message:delivered
        message:read
    }
    class ConversationTopics {
        <<topic>>
        conversation:subscribe
        conversations:subscribed
        conversation:subscribed
        conversation:created
        conversation:updated
        conversation:removed
    }
    class PresenceTopics {
        <<topic>>
        presence:snapshot
        presence:update
    }
    class TypingTopic {
        <<topic>>
        typing
    }
    class CallTopics {
        <<topic>>
        call:invite
        call:accept
        call:reject
        call:hangup
        call:ringing
        call:missed
    }
    class WebRtcTopics {
        <<topic>>
        webrtc:offer
        webrtc:answer
        webrtc:ice-candidate
    }
    class ErrorTopic {
        <<topic>>
        error
    }

    class MessageResponse {
        id
        conversation_id
        sender_id
        content
        created_at
        updated_at
    }
    class ConversationResponse {
        id
        kind
        name
        role
        participants
    }
    class ReceiptUpdate {
        conversation_id
        message_id
        message_created_at
        user_id
        received_at
    }
    class CallResponse {
        id
        caller_id
        callee_id
        call_type
        status
        end_reason
    }
    class WebRtcPayload {
        call_id
        from_user_id
        sdp or candidate
    }
    class ErrorPayload {
        code
        call_id optional
    }

    MessageSendFrame --> MessageTopic : client command
    MessageTopic --> MessageResponse : server payload
    ReceiptFrame --> ReceiptTopics : client command
    ReceiptTopics --> ReceiptUpdate : server payload
    ConversationSubscribeFrame --> ConversationTopics : client command
    ConversationTopics --> ConversationResponse : created / updated payload
    TypingFrame --> TypingTopic : client command
    CallInviteFrame --> CallTopics : client command
    CallActionFrame --> CallTopics : accept / reject command
    CallHangupFrame --> CallTopics : client command
    CallTopics --> CallResponse : server payload
    WebRtcDescriptionFrame --> WebRtcTopics : client command
    IceCandidateFrame --> WebRtcTopics : client command
    WebRtcTopics --> WebRtcPayload : server payload
    ErrorTopic --> ErrorPayload : server payload
```

### Interfaces between backend modules

Modules communicate through Rust functions and shared typed state inside the
same backend process; they do not expose separate network APIs to each other.

| Caller | In-process interface | Provider / effect |
|---|---|---|
| HTTP router | Handler functions from `auth`, `users`, `messaging`, `calls`, and `websocket` | Routes requests to feature modules; `AppState` is injected into handlers. |
| Protected feature handlers | `AuthIdentity` extractor and `validate_identity` | `auth::identity` validates the bearer JWT; handlers apply account/token-version and resource authorization checks. |
| Auth and user handlers | `messaging::handlers::validate_identity` | Existing shared identity/token-version validation helper. This is a direct code dependency within the monolith. |
| Messaging and calls | `MessagingEventBus::publish(MessagingEvent)` | Typed events are sent locally to WebSocket connections and, when configured, relayed via Redis Pub/Sub. |
| WebSocket gateway | `MessagingEventBus::subscribe()` | Receives committed message, receipt, conversation, presence, typing, call, and signaling events and serializes client frames. |
| Calls module | `CallResponse`, `CallType`, `CallStatus`, `EndReason`; TURN settings and `ice_servers_for` | Shares call state with REST/WebSocket handlers and builds temporary ICE server credentials. |
| Feature modules | `AppState.pool`, `AppState.config`, event bus and runtime handles | Shared database pool, configuration, metrics, and runtime dependencies. |

The optional hexagonal decomposition remains an additional design view; the
current implementation and this package diagram describe the existing module
boundaries rather than separate ports-and-adapters layers.
