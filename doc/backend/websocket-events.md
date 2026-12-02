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
{ "type": "conversations:subscribed", "conversation_ids": ["<uuid>"] }
```

Clients can join another room while connected with:

```json
{ "type": "conversation:subscribe", "conversation_id": "<uuid>" }
```

The server checks current membership before confirming the subscription:

```json
{ "type": "conversation:subscribed", "conversation_id": "<uuid>" }
```

## Message events

REST and WebSocket message creation use the same messaging use case. It
validates membership, commits the message and conversation activity together,
then publishes a `MessageCreated` event. The WebSocket gateway sends it only to
connected users who are both subscribed to that conversation and were
participants when the message was committed.

Send a message with:

```json
{
  "type": "message:send",
  "conversation_id": "<uuid>",
  "content": "Hello"
}
```

The server broadcasts the persisted representation:

```json
{
  "type": "message:new",
  "message": {
    "id": "<uuid>",
    "conversation_id": "<uuid>",
    "sender_id": "<uuid>",
    "content": "Hello",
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
idempotent. The server broadcasts the updated marker to authorized participants:

```json
{
  "type": "message:read",
  "conversation_id": "<uuid>",
  "message_id": "<uuid>",
  "user_id": "<uuid>",
  "read_at": "<RFC-3339 timestamp>"
}
```

The delivery event has the same fields, with `type: "message:delivered"` and
`delivered_at` in place of `read_at`.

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
the in-process event buffer dropped events while a connection was slow.

## Errors and keepalive

Application errors use a stable frame, for example
`{"type":"error","code":"forbidden"}`. Current codes include
`invalid_event`, `invalid_request`, `unauthorized`, `forbidden`, `conflict`,
`internal_error`, and `resync_required` (the connection fell behind the
in-memory event buffer and needs a history refresh).

The gateway sends a ping every 15 seconds and closes the socket if it receives
no pong for 30 seconds. Clients should obtain a fresh ticket and reconnect
after a close; room subscriptions are restored from current membership. The
in-process event buffer is bounded and scoped to one backend instance.
