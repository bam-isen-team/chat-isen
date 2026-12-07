# MCD — Chat ISEN

Conceptual relational model derived from the final schema after migrations
`001_schema`, `002_messaging_model`, `003_message_receipts`,
`004_client_message_id`, and `004_call_lifecycle`.

```mermaid
erDiagram
    USERS {
        uuid id PK
        varchar username UK
        varchar email UK
        text password_hash
        varchar display_name
        text avatar_url
        presence_status presence_status
        int token_version
        timestamptz created_at
        timestamptz updated_at
    }

    REFRESH_TOKENS {
        uuid id PK
        uuid user_id FK
        bytea token_hash UK
        uuid family
        timestamptz created_at
        timestamptz expires_at
        timestamptz revoked_at
        uuid replaced_by FK
        text user_agent
        inet ip_address
    }

    CONVERSATIONS {
        uuid id PK
        conversation_kind kind
        varchar name
        text direct_pair_key UK
        uuid created_by FK
        timestamptz created_at
        timestamptz updated_at
    }

    CONVERSATION_PARTICIPANTS {
        uuid conversation_id PK, FK
        uuid user_id PK, FK
        member_role role
        timestamptz joined_at
        uuid last_read_message_id FK
        timestamptz last_read_at
        uuid last_delivered_message_id FK
        timestamptz last_delivered_at
    }

    MESSAGES {
        uuid id PK
        uuid conversation_id FK
        uuid sender_id FK
        text content
        uuid client_message_id
        timestamptz created_at
        timestamptz updated_at
    }

    CALLS {
        uuid id PK
        uuid conversation_id FK
        uuid caller_id FK
        uuid callee_id FK
        call_type call_type
        call_status status
        timestamptz started_at
        timestamptz answered_at
        timestamptz ended_at
        call_end_reason end_reason
    }

    ATTACHMENTS {
        uuid id PK
        uuid message_id FK
        varchar file_name
        bigint size_bytes
        varchar mime_type
        text storage_key UK
        bytea checksum_sha256
        timestamptz created_at
    }

    QUALITY_METRICS {
        bigint id PK
        uuid call_id FK
        uuid user_id FK
        timestamptz measured_at
        real latency_ms
        real packet_loss
        real jitter_ms
    }

    USERS ||--o{ REFRESH_TOKENS : owns
    REFRESH_TOKENS ||--o{ REFRESH_TOKENS : successor_of
    USERS o|--o{ CONVERSATIONS : creates
    CONVERSATIONS ||--o{ CONVERSATION_PARTICIPANTS : has
    USERS ||--o{ CONVERSATION_PARTICIPANTS : joins
    CONVERSATIONS ||--o{ MESSAGES : contains
    USERS o|--o{ MESSAGES : sends
    CONVERSATIONS o|--o{ CALLS : contains
    USERS o|--o{ CALLS : caller
    USERS o|--o{ CALLS : callee
    MESSAGES ||--o{ ATTACHMENTS : has
    CALLS ||--o{ QUALITY_METRICS : measures
    USERS o|--o{ QUALITY_METRICS : measured_for
    MESSAGES o|--o{ CONVERSATION_PARTICIPANTS : read_marker
    MESSAGES o|--o{ CONVERSATION_PARTICIPANTS : delivered_marker
```

## Model constraints and scope

- `CONVERSATION_PARTICIPANTS` has the composite primary key
  `(conversation_id, user_id)`. A participant's read and delivery marker must
  point to a message in that same conversation; the database enforces this
  with composite foreign keys.
- Message retry de-duplication uses a partial unique index on
  `(conversation_id, sender_id, client_message_id)` when
  `client_message_id` is not null. A private conversation is also unique by
  `direct_pair_key`.
- One active or ringing call per conversation is enforced by a partial unique
  index. Call status, timestamps, and end reason have consistency checks.
- `presence_status`, `conversation_kind`, `member_role`, `call_type`,
  `call_status`, and `call_end_reason` are PostgreSQL enums. Current values:
  `online|away|offline`; `private|group`; `member|admin`; `audio|video`;
  `ringing|active|declined|missed|ended`; and
  `hangup|declined|timeout|disconnected|failed` respectively.
- `ATTACHMENTS` and `QUALITY_METRICS` exist in the SQL schema, but current
  backend handlers do not write to them. SDP and ICE candidates are not
  persisted in the database.
- `users.email` is case-insensitively unique through an index on `lower(email)`.
  The username, token hash, conversation direct-pair key, attachment storage
  key, and the message retry key also have unique constraints/indexes as noted.
