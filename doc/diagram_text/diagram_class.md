# Backend Class Diagram

Model inferred from the current Rust handlers and PostgreSQL migrations.

```mermaid
classDiagram
    direction LR

    class User {
        +Uuid id
        +String username
        +String email
        +String password_hash
        +String display_name
        +String avatar_url
        +int token_version
        +DateTime created_at
        +DateTime updated_at
    }

    class RefreshToken {
        +Uuid id
        +Uuid user_id
        +Bytes token_hash
        +Uuid family
        +DateTime created_at
        +DateTime expires_at
        +DateTime revoked_at
        +Uuid replaced_by
    }

    class Conversation {
        +Uuid id
        +ConversationKind kind
        +String name
        +String direct_pair_key
        +Uuid created_by
        +DateTime created_at
        +DateTime updated_at
    }

    class ConversationParticipant {
        +Uuid conversation_id
        +Uuid user_id
        +MemberRole role
        +DateTime joined_at
        +Uuid last_read_message_id
        +DateTime last_read_at
        +Uuid last_delivered_message_id
        +DateTime last_delivered_at
    }

    class Message {
        +Uuid id
        +Uuid conversation_id
        +Uuid sender_id
        +String content
        +Uuid client_message_id
        +DateTime created_at
        +DateTime updated_at
    }

    class Call {
        +Uuid id
        +Uuid conversation_id
        +Uuid caller_id
        +Uuid callee_id
        +CallType call_type
        +CallStatus status
        +DateTime started_at
        +DateTime answered_at
        +DateTime ended_at
        +EndReason end_reason
    }

    class ConversationKind {
        <<enumeration>>
        private
        group
    }

    class MemberRole {
        <<enumeration>>
        member
        admin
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

    User "1" --> "0..*" RefreshToken : owns
    User "1" --> "0..*" ConversationParticipant : participates
    Conversation "1" *-- "0..*" ConversationParticipant : members
    Conversation "1" *-- "0..*" Message : contains
    User "0..*" <-- "0..1" Message : sender
    Conversation "0..*" <-- "0..1" Call : calls
    User "0..*" <-- "0..1" Call : caller
    User "0..*" <-- "0..1" Call : callee
    Message "0..*" <-- "0..1" ConversationParticipant : read / delivery cursor
    Conversation ..> ConversationKind : kind
    ConversationParticipant ..> MemberRole : role
    Call ..> CallType : call_type
    Call ..> CallStatus : status
    Call ..> EndReason : end_reason

    note for RefreshToken "The access JWT is not persisted. Only the refresh token hash is stored; the raw token is sent in an HttpOnly cookie."
    note for Call "SDP and ICE candidates are sent over WebSocket and are not stored in the database. The quality_metrics table exists in the initial migration, but the current backend does not write call metrics to it."
    note for Message "The attachments table exists in the initial migration, but no current backend handler uses it."
```
