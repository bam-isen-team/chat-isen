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

## Transport behavior

The gateway answers WebSocket ping frames with pong frames. A client should
discard its current connection after a close and obtain a fresh ticket before
reconnecting. Application events, conversation room subscriptions, receipts,
and message catch-up are specified alongside their implementation.
