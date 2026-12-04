# WebSocket gateway protocol

The gateway is available at `GET /ws`. WebSocket connections use the same
short-lived JWT access tokens as the HTTP API, but the JWT is never placed in a
URL or sent in a WebSocket handshake header. Clients request a one-use ticket
over the authenticated HTTP API instead.

## Authentication

1. Send `POST /auth/ws-ticket` with `Authorization: Bearer <access-token>`.
2. The response is `201 Created` with a ticket that expires after 30 seconds.
   Tickets are stored by digest, can be used once, and are not written to logs.
3. Open `GET /ws` and make this the first WebSocket text frame:

   ```json
   { "type": "auth", "ticket": "<single-use-ticket>" }
   ```

4. On success, the server sends:

   ```json
   { "type": "connection:ready" }
   ```

   The ticket is consumed and the user's current token version is checked
   again. A missing, invalid, expired, or already-used ticket receives an
   `error` frame with code `unauthorized`, followed by WebSocket close code
   `4401`. The client must send the first frame within 10 seconds.

## Conversation rooms

After authentication, the server restores every conversation room the user is
currently authorized to join and sends:

```json
{
  "type": "conversations:subscribed",
  "conversation_ids": ["<uuid>"],
  "receipt_markers": [
    {
      "conversation_id": "<uuid>",
      "user_id": "<uuid>",
      "delivered": {
        "message_id": "<uuid>",
        "message_created_at": "<RFC-3339 timestamp>"
      },
      "read": null
    }
  ]
}
```

The receipt marker snapshot contains the durable delivery and read position of
each participant in the restored conversations. Clients use it to reconcile
message states after reconnecting.

Immediately after that frame, the server sends the online users who share at
least one conversation with this account. The list excludes users who are
offline and does not include users from unrelated conversations:

```json
{ "type": "presence:snapshot", "online_user_ids": ["8e25f37a-782b-4fa2-9b57-37c3a45e8171"] }
```

When a user's first authenticated socket opens, or their last socket closes
(including heartbeat timeout), connected users who share a conversation
receive a presence update. Multiple tabs count as separate connections, so
closing one tab does not mark the user offline while another remains open:

```json
{ "type": "presence:update", "user_id": "8e25f37a-782b-4fa2-9b57-37c3a45e8171", "status": "online" }
```

The connection counter is in memory. Presence snapshots and online/offline
updates therefore cover sockets connected to the same backend instance only.
Redis relays messaging events across instances when configured, but presence
remains local because each instance only knows its own connection count.

Clients can join another room while connected with:

```json
{ "type": "conversation:subscribe", "conversation_id": "<uuid>" }
```

The server checks current membership before confirming the subscription:

```json
{ "type": "conversation:subscribed", "conversation_id": "<uuid>" }
```

## Redis and cross-instance delivery

Set `REDIS_URL` on each backend instance to relay realtime events between
instances. Each instance uses separate Redis publisher and Pub/Sub subscriber
connections and subscribes to the shared `chat-isen:events` channel. The relay
covers new messages, delivery and read receipts, conversation creation,
updates and removals, and typing updates. Events include their originating
instance ID so that an instance ignores its own Redis echo. Each receiving
instance checks the event's authorized recipients; message, receipt and typing
events also require the local socket to be subscribed to the conversation.

Redis is optional. When `REDIS_URL` is unset, realtime delivery is limited to
the local instance. A Redis connection or subscription failure does not stop
the HTTP or WebSocket service; background tasks retry the connection. The
`GET /health/redis` endpoint returns `200` only when both Redis connections are
available and returns `503` when Redis is disabled, connecting or unavailable.

Redis Pub/Sub is best-effort and does not retain events for disconnected
instances. Messages are persisted in PostgreSQL and can be fetched through the
HTTP catch-up endpoint below. Receipt markers are also persisted, while typing
updates are temporary and can be missed during a disconnect or Redis outage.

## Conversation changes

After a direct or group conversation is created, all its participants receive
`conversation:created`. When a participant is added, the new member receives
`conversation:created` and existing members receive `conversation:updated`.
Renaming, removing a participant, and changing a role send
`conversation:updated` to the remaining members. Each `conversation` object
matches `GET /conversations/{id}`, including the recipient's own `role` and
the full participant list:

```json
{
  "type": "conversation:created",
  "conversation": {
    "id": "2eeecb1c-b963-4ed5-ae08-99396c057f64",
    "kind": "group",
    "name": "Project team",
    "created_by": "8e25f37a-782b-4fa2-9b57-37c3a45e8171",
    "created_at": "2026-12-03T10:00:00+00:00",
    "updated_at": "2026-12-03T10:00:00+00:00",
    "role": "admin",
    "participants": [
      { "user_id": "8e25f37a-782b-4fa2-9b57-37c3a45e8171", "username": "alice", "display_name": "Alice", "role": "admin" },
      { "user_id": "11c1d235-142a-4362-bb26-3ce02027657d", "username": "bob", "display_name": "Bob", "role": "member" }
    ]
  }
}
```

After a rename, membership change, or role change, the event uses the same
shape with `type: "conversation:updated"`; the participant list and
recipient-specific `role` show the committed state:

```json
{
  "type": "conversation:updated",
  "conversation": {
    "id": "2eeecb1c-b963-4ed5-ae08-99396c057f64",
    "kind": "group",
    "name": "Project team",
    "created_by": "8e25f37a-782b-4fa2-9b57-37c3a45e8171",
    "created_at": "2026-12-03T10:00:00+00:00",
    "updated_at": "2026-12-03T10:15:00+00:00",
    "role": "member",
    "participants": [
      { "user_id": "8e25f37a-782b-4fa2-9b57-37c3a45e8171", "username": "alice", "display_name": "Alice", "role": "admin" },
      { "user_id": "11c1d235-142a-4362-bb26-3ce02027657d", "username": "bob", "display_name": "Bob", "role": "member" }
    ]
  }
}
```

The affected user receives `conversation:removed` when removed or when they
leave. All participants receive it when a group is deleted. The server also
removes the conversation from each affected socket's room set:

```json
{ "type": "conversation:removed", "conversation_id": "2eeecb1c-b963-4ed5-ae08-99396c057f64" }
```

## Message events

REST and WebSocket message creation use the same messaging use case. It
validates membership, commits the message and conversation activity together,
then publishes a `MessageCreated` event. The WebSocket gateway sends it only to
connected users who are both subscribed to that conversation and were
participants when the message was committed. With Redis configured, eligible
connections on other backend instances receive the same event.

Send a message with:

```json
{
  "type": "message:send",
  "conversation_id": "<uuid>",
  "client_message_id": "<client-generated-uuid>",
  "content": "Hello"
}
```

`client_message_id` is optional for older clients. When provided, retries from
the same sender in the same conversation return the existing message instead
of creating another one. Every WebSocket send is acknowledged privately to its
sender with a `message:sent` frame containing the persisted message. New
messages are also broadcast using `message:new`; retries are not rebroadcast.

The server broadcasts the persisted representation:

```json
{
  "type": "message:new",
  "message": {
    "id": "<uuid>",
    "conversation_id": "<uuid>",
    "sender_id": "<uuid>",
    "content": "Hello",
    "client_message_id": "<client-generated-uuid>",
    "created_at": "<RFC-3339 timestamp>",
    "updated_at": "<RFC-3339 timestamp>"
  }
}
```

## Delivery and read receipts

After receiving a message, a client can acknowledge delivery:

```json
{
  "type": "message:delivered",
  "conversation_id": "<uuid>",
  "message_id": "<uuid>"
}
```

When a user opens a conversation, the client can acknowledge reading through a
message with:

```json
{
  "type": "message:read",
  "conversation_id": "<uuid>",
  "message_id": "<uuid>"
}
```

The server stores per-participant delivery and read message markers and their
timestamps. A read acknowledgement also advances delivery. Markers only move
forward in conversation order; duplicate and older acknowledgements are
idempotent. The server broadcasts the updated marker to authorized participants
on this instance and, when Redis is configured, to authorized connections on
other instances:

```json
{
  "type": "message:read",
  "conversation_id": "<uuid>",
  "message_id": "<uuid>",
  "message_created_at": "<RFC-3339 timestamp>",
  "user_id": "<uuid>",
  "read_at": "<RFC-3339 timestamp>"
}
```

The delivery event has the same fields, with `type: "message:delivered"` and
`delivered_at` in place of `read_at`.

## Typing indicators

Clients can send a temporary typing state for a conversation:

```json
{
  "type": "typing",
  "conversation_id": "<uuid>",
  "is_typing": true
}
```

Send `is_typing: false` when typing stops. The server checks the current token
version and conversation membership for every update, then sends it to the
other participants:

```json
{
  "type": "typing",
  "conversation_id": "<uuid>",
  "user_id": "<uuid>",
  "is_typing": true
}
```

Typing state is not saved. When Redis is configured it is relayed to other
instances, but it can be missed while a client or instance is disconnected.

## Audio/video calls (1-to-1)

The backend authorizes calls, relays WebRTC signaling and records call
metadata. It never carries media: browsers connect directly, or through the
TURN server when NAT prevents it. Calls are only available in `private`
conversations with exactly two members; the invitation names the other member
explicitly.

### Lifecycle

| Transition | Trigger | Result |
| --- | --- | --- |
| invitation | `call:invite` by a member | `ringing` |
| acceptance | `call:accept` by the callee | `active` |
| refusal | `call:reject` (or `call:hangup`) by the callee while ringing | `declined` |
| no answer | 30 s without answer (`CALL_RING_TIMEOUT_SECS`) | `missed` (`timeout`) |
| hang-up | `call:hangup` by a participant | `ended` (`hangup` or `failed`) |
| departure | a participant has no socket on any instance for 10 s | `ended` (`disconnected`) |

Every transition is a conditional SQL update, so concurrent commands cannot
accept a call twice or revive a finished call. A user can only be in one
ringing or active call at a time, across all conversations: invitations lock
both users in a transaction and answer `busy` otherwise. Ringing expiry is
decided by the database (`started_at` + delay); a sweeper running on every
instance publishes `call:missed`, including after a restart.

The invitation rings on every tab of the callee. The `call:accept` frame
reaches all of them: a tab that did not send the acceptance should stop
ringing ("answered elsewhere").

### Client commands

```json
{ "type": "call:invite", "conversation_id": "<uuid>", "target_user_id": "<uuid>", "call_type": "audio" }
{ "type": "call:accept", "call_id": "<uuid>" }
{ "type": "call:reject", "call_id": "<uuid>" }
{ "type": "call:hangup", "call_id": "<uuid>", "reason": "hangup" }
{ "type": "webrtc:offer", "call_id": "<uuid>", "sdp": "<session-description>" }
{ "type": "webrtc:answer", "call_id": "<uuid>", "sdp": "<session-description>" }
{ "type": "webrtc:ice-candidate", "call_id": "<uuid>", "candidate": "<candidate>", "sdp_mid": "0", "sdp_mline_index": 0 }
```

`call_type` is `audio` or `video`. `reason` is optional: `hangup` (default) or
`failed` when the media connection could not be established. An empty
`candidate` marks the end of ICE gathering.

### Server events

Both participants receive lifecycle events with the call metadata:

```json
{
  "type": "call:accept",
  "call": {
    "id": "<uuid>",
    "conversation_id": "<uuid>",
    "caller_id": "<uuid>",
    "callee_id": "<uuid>",
    "call_type": "video",
    "status": "active",
    "started_at": "2026-12-03T14:00:00+00:00",
    "answered_at": "2026-12-03T14:00:04+00:00",
    "ended_at": null,
    "end_reason": null
  }
}
```

| Event | Recipient | Meaning |
| --- | --- | --- |
| `call:ringing` | caller | the invitation is ringing; gives `call.id` |
| `call:invite` | callee (all tabs) | incoming call |
| `call:accept` | both | `active` |
| `call:reject` | both | `declined` |
| `call:missed` | both | `missed`, `end_reason: "timeout"` |
| `call:hangup` | both | `ended`; `end_reason` is `hangup`, `failed` or `disconnected` |

Signaling frames go to the other participant only. The server derives the
recipient from the stored call, so a client can never address another user:

```json
{ "type": "webrtc:offer", "call_id": "<uuid>", "from_user_id": "<uuid>", "sdp": "<session-description>" }
```

`webrtc:answer` and `webrtc:ice-candidate` (with `candidate`, `sdp_mid` and
`sdp_mline_index`) have the same shape. Signaling is accepted only from a
participant while the call is `ringing` (not expired) or `active`.

SDP descriptions and ICE candidates can reveal network addresses: they are
never stored in PostgreSQL, never kept in Redis (Pub/Sub only relays them) and
never logged. An SDP is limited to 32 KiB (a Chrome audio+video offer measures
about 6 KB with its host candidates) and a candidate to 1 KiB.

### Errors

Refused call commands use the common error frame, with the call they concern
when the command had one:

```json
{ "type": "error", "code": "busy" }
{ "type": "error", "code": "invalid_state", "call_id": "<uuid>" }
```

| Code | Meaning |
| --- | --- |
| `invalid_event` | malformed frame or missing field |
| `invalid_request` | wrong target, empty SDP, unsupported hang-up reason |
| `forbidden` | unknown call or conversation, or not a participant |
| `invalid_state` | the call does not allow this command (finished, expired, caller accepting…) |
| `busy` | the caller or the callee is already in a call |
| `not_supported` | not a private two-member conversation |
| `payload_too_large` | SDP or candidate over its limit |

### HTTP endpoints

- `GET /calls/{call_id}/ice-servers` returns the STUN/TURN servers to pass to
  `RTCPeerConnection`, with temporary TURN credentials (`username`
  `"<expiry>:<user id>"`, `credential` signed with HMAC-SHA1 as coturn expects)
  and `ttl_seconds`. Only participants of a ringing or active call get them
  (`403` otherwise, `409` once the call is over). The caller calls it after
  `call:ringing`, the callee after `call:invite`.
- `GET /conversations/{conversation_id}/calls?limit=&before_started_at=&before_id=`
  returns the call history of a conversation, newest first, to its members.
  It contains metadata only.

### Disconnections and several instances

Closing one socket does not end a call: the participant may have other tabs
or be connected to another backend instance. Each instance mirrors its socket
counts into Redis every second (`chat-isen:presence:<user>`, one field per
instance) and refreshes a liveness key `chat-isen:instance:<id>` with a 10 s
TTL, so the counts of a crashed instance are ignored. The sweeper ends a call
as `disconnected` when a participant (both for an active call, the caller for
a ringing call) has no socket on any live instance for the whole grace delay.
When Redis is configured but unreachable, presence is unknown and no call is
ended. Without Redis the backend must run as a single instance: another
instance's users would look offline.

## Catch-up after reconnect

Keep the ID of the latest message processed in each conversation. After
`conversations:subscribed`, fetch missed messages with the authenticated HTTP
endpoint:

```text
GET /conversations/<conversation-id>/messages/since?after_id=<last-message-id>&limit=100
```

The endpoint returns messages oldest-first and a `has_more` flag. When more
messages remain, repeat the request with `after_id` set to `next_after_id` from
the previous page. If a conversation has no saved message ID yet, load its
initial page from `GET /conversations/<conversation-id>/messages?limit=50` and
store the ID of its newest message.

Run the same catch-up after receiving `resync_required`, which indicates that
the in-process event buffer dropped events while a connection was slow. Also
run catch-up after reconnecting from a Redis outage: Pub/Sub does not replay
events published while an instance was disconnected.

## Errors and keepalive

Application errors use a stable frame, for example
`{"type":"error","code":"forbidden"}`. Current codes include
`invalid_event`, `invalid_request`, `unauthorized`, `forbidden`, `conflict`,
`internal_error`, `resync_required`, and the call codes listed above
(`invalid_state`, `busy`, `not_supported`, `payload_too_large`).
`resync_required` means the connection fell behind the in-memory event buffer
and needs a history refresh.

The gateway sends a ping every 15 seconds and closes the socket if it receives
no pong for 30 seconds. Clients should obtain a fresh ticket and reconnect
after a close; room subscriptions are restored from current membership. The
in-process event buffer is bounded and scoped to one backend instance.
