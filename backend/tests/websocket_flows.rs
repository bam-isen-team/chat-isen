//! WebSocket gateway integration tests for Issue #12.
//!
//! The unauthenticated-connection test runs without PostgreSQL. The end-to-end
//! messaging test requires `TEST_DATABASE_URL` to name a dedicated database
//! ending in `_test` with migrations 001 through 003 applied; run it with
//! `cargo test --test websocket_flows -- --ignored`.
//! The cross-instance test also requires `TEST_REDIS_URL` to point to a
//! dedicated Redis instance because it exercises the real Pub/Sub subscribers.

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use backend::{
    auth::{jwt::mint_access_token, password::hash_password},
    config::Config,
    routes::build_router,
    state::AppState,
};
use deadpool_postgres::{Manager, Pool};
use futures_util::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use rstest::rstest;
use serde_json::{Value, json};
use std::{env, net::SocketAddr, sync::Arc, time::Duration};
use tokio::{net::TcpListener, task::JoinHandle, time::timeout};
use tokio_tungstenite::{
    WebSocketStream, connect_async,
    tungstenite::{Message, error::ProtocolError, protocol::frame::coding::CloseCode},
};
use tower::ServiceExt;
use uuid::Uuid;

/// Fixed test-only secret accepted by the HTTP and WebSocket test applications.
const TEST_JWT_SECRET: &str = "Y2hhdC1pc2VuLXRlc3Qtc2VjcmV0";
/// Client WebSocket type used by the local integration test server.
type TestWebSocket = WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Build an app with a lazy, unreachable PostgreSQL pool for negative auth tests.
fn unauthenticated_test_app() -> Router {
    let pg_config = "host=127.0.0.1 port=1 user=test dbname=chatisen_test"
        .parse()
        .expect("valid test database config");
    let pool = Pool::builder(Manager::new(pg_config, tokio_postgres::NoTls))
        .build()
        .expect("build lazy test database pool");
    let config = Config::new(
        "postgres://test:test@127.0.0.1:1/chatisen_test".to_owned(),
        TEST_JWT_SECRET.to_owned(),
        "127.0.0.1:0".parse().expect("valid bind address"),
    );
    build_router(AppState::new(pool, Arc::new(config)))
}

/// Build the Axum app and connection pool using the dedicated test database.
fn database_test_app() -> (Router, Pool) {
    dotenvy::dotenv().ok();
    let database_url = env::var("TEST_DATABASE_URL")
        .expect("set TEST_DATABASE_URL to a dedicated PostgreSQL test database");
    let pg_config: tokio_postgres::Config = database_url
        .parse()
        .expect("TEST_DATABASE_URL must be a valid PostgreSQL URL");
    assert!(
        pg_config
            .get_dbname()
            .unwrap_or_default()
            .ends_with("_test"),
        "refusing to run WebSocket integration tests unless database name ends in _test"
    );
    let pool = Pool::builder(Manager::new(pg_config, tokio_postgres::NoTls))
        .max_size(4)
        .build()
        .expect("build test database pool");
    let config = Config::new(
        database_url,
        TEST_JWT_SECRET.to_owned(),
        "127.0.0.1:0".parse().expect("valid bind address"),
    );
    (
        build_router(AppState::new(pool.clone(), Arc::new(config))),
        pool,
    )
}

/// Build two independent WebSocket applications connected to the same test services.
fn cross_instance_test_apps() -> (Router, Router, Pool) {
    dotenvy::dotenv().ok();
    let database_url = env::var("TEST_DATABASE_URL")
        .expect("set TEST_DATABASE_URL to a dedicated PostgreSQL test database");
    let redis_url =
        env::var("TEST_REDIS_URL").expect("set TEST_REDIS_URL to a dedicated Redis test instance");
    let pg_config: tokio_postgres::Config = database_url
        .parse()
        .expect("TEST_DATABASE_URL must be a valid PostgreSQL URL");
    assert!(
        pg_config
            .get_dbname()
            .unwrap_or_default()
            .ends_with("_test"),
        "refusing to run WebSocket integration tests unless database name ends in _test"
    );
    let pool = Pool::builder(Manager::new(pg_config, tokio_postgres::NoTls))
        .max_size(6)
        .build()
        .expect("build shared test database pool");
    let make_config = || {
        Config::new(
            database_url.clone(),
            TEST_JWT_SECRET.to_owned(),
            "127.0.0.1:0".parse().expect("valid bind address"),
        )
        .with_redis_url(redis_url.clone())
        .expect("valid test Redis URL")
    };
    let app_a = build_router(AppState::new(pool.clone(), Arc::new(make_config())));
    let app_b = build_router(AppState::new(pool.clone(), Arc::new(make_config())));
    (app_a, app_b, pool)
}

/// Wait until a backend has both Redis publisher and subscriber connections ready.
async fn wait_for_redis(app: &Router) {
    timeout(Duration::from_secs(20), async {
        loop {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri("/health/redis")
                        .body(Body::empty())
                        .expect("build Redis health request"),
                )
                .await
                .expect("Redis health response");
            if response.status() == StatusCode::OK {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("backend Redis publisher and subscriber become healthy");
}

/// Start an Axum router on an ephemeral local port and return its task handle.
async fn start_server(app: Router) -> (SocketAddr, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind local WebSocket test server");
    let address = listener.local_addr().expect("read local server address");
    let task = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .expect("serve WebSocket test app");
    });
    (address, task)
}

/// Insert a uniquely named user and mint a token accepted by the test app.
async fn create_user(pool: &Pool) -> (Uuid, String) {
    let suffix = Uuid::new_v4().simple().to_string();
    let username = format!("t{}", &suffix[..31]);
    let email = format!("{username}@example.test");
    let password_hash = hash_password("integration test password").expect("hash password");
    let client = pool.get().await.expect("database connection");
    let row = client
        .query_one(
            "INSERT INTO users (username, email, password_hash, display_name) \
             VALUES ($1, $2, $3, $1) RETURNING id",
            &[&username, &email, &password_hash],
        )
        .await
        .expect("insert test user");
    let user_id: Uuid = row.get("id");
    let token = mint_access_token(TEST_JWT_SECRET, &user_id.to_string(), 0)
        .expect("mint test access token");
    (user_id, token)
}

/// Build a bearer-authenticated JSON request for the test router.
fn json_request(method: &str, uri: &str, token: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("build JSON request")
}

/// Request a one-use ticket from the same app state that serves the socket.
async fn request_ticket(app: &Router, token: &str) -> String {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/auth/ws-ticket")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .expect("build WebSocket ticket request"),
        )
        .await
        .expect("WebSocket ticket response");
    assert_eq!(response.status(), StatusCode::CREATED);
    response_json(response).await["ticket"]
        .as_str()
        .expect("ticket value")
        .to_owned()
}

/// Open a socket, authenticate with its one-use ticket, and consume startup frames.
async fn connect_authenticated(
    address: SocketAddr,
    app: &Router,
    token: &str,
) -> (TestWebSocket, Vec<String>, Value, Value) {
    let ticket = request_ticket(app, token).await;
    let (mut socket, _) = connect_async(format!("ws://{address}/ws"))
        .await
        .expect("connect to WebSocket gateway");
    socket
        .send(Message::Text(
            json!({"type": "auth", "ticket": ticket}).to_string().into(),
        ))
        .await
        .expect("send WebSocket authentication frame");
    assert_eq!(receive_json(&mut socket).await["type"], "connection:ready");
    let subscriptions = receive_json(&mut socket).await;
    assert_eq!(subscriptions["type"], "conversations:subscribed");
    assert!(subscriptions["receipt_markers"].is_array());
    let conversation_ids = subscriptions["conversation_ids"]
        .as_array()
        .expect("conversation subscription list")
        .iter()
        .map(|value| value.as_str().expect("conversation UUID").to_owned())
        .collect();
    let snapshot = receive_json(&mut socket).await;
    assert_eq!(snapshot["type"], "presence:snapshot");
    (socket, conversation_ids, snapshot, subscriptions)
}

/// Receive one JSON text frame from a WebSocket before the test timeout.
async fn receive_json(socket: &mut TestWebSocket) -> Value {
    let message = timeout(Duration::from_secs(3), socket.next())
        .await
        .expect("timed out waiting for WebSocket frame")
        .expect("WebSocket stream ended")
        .expect("read WebSocket frame");
    match message {
        Message::Text(text) => serde_json::from_str(text.as_str()).expect("parse event JSON"),
        other => panic!("expected a JSON text frame, got {other:?}"),
    }
}

/// Consume an HTTP response body and decode it as JSON.
async fn response_json(response: axum::response::Response) -> Value {
    serde_json::from_slice(
        &response
            .into_body()
            .collect()
            .await
            .expect("read response body")
            .to_bytes(),
    )
    .expect("parse response JSON")
}

/// Remove conversations created by the test users, then delete those users.
async fn cleanup(pool: &Pool, users: &[Uuid]) {
    let client = pool.get().await.expect("database connection");
    for user_id in users {
        client
            .execute(
                "DELETE FROM conversations WHERE created_by = $1",
                &[user_id],
            )
            .await
            .expect("delete test conversations");
        client
            .execute("DELETE FROM users WHERE id = $1", &[user_id])
            .await
            .expect("delete test user");
    }
}

#[tokio::test]
/// Reject an unissued ticket with the documented error and close code.
async fn websocket_rejects_an_invalid_ticket() {
    let (address, server_task) = start_server(unauthenticated_test_app()).await;
    let (mut socket, _) = connect_async(format!("ws://{address}/ws"))
        .await
        .expect("connect to WebSocket gateway");
    socket
        .send(Message::Text(
            json!({"type": "auth", "ticket": "not-issued"})
                .to_string()
                .into(),
        ))
        .await
        .expect("send invalid ticket frame");

    let error = receive_json(&mut socket).await;
    assert_eq!(error["type"], "error");
    assert_eq!(error["code"], "unauthorized");
    let close = timeout(Duration::from_secs(3), socket.next())
        .await
        .expect("timed out waiting for unauthorized close")
        .expect("WebSocket stream ended")
        .expect("read close frame");
    match close {
        Message::Close(Some(frame)) => assert_eq!(frame.code, CloseCode::Library(4401)),
        other => panic!("expected unauthorized close frame, got {other:?}"),
    }
    server_task.abort();
}

#[rstest]
#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and migrations 001 through 004"]
/// Verify authorized broadcasts, durable receipts, room restoration, and catch-up.
async fn messaging_socket_scopes_events_persists_receipts_and_catches_up() {
    let (app, pool) = database_test_app();
    let (alice_id, alice_token) = create_user(&pool).await;
    let (bob_id, bob_token) = create_user(&pool).await;
    let (mallory_id, mallory_token) = create_user(&pool).await;

    let direct = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/conversations/direct",
            &alice_token,
            json!({"user_id": bob_id}),
        ))
        .await
        .expect("create direct conversation");
    assert_eq!(direct.status(), StatusCode::OK);
    let conversation_id = response_json(direct).await["id"]
        .as_str()
        .expect("conversation UUID")
        .to_owned();

    let (address, server_task) = start_server(app.clone()).await;
    let (mut alice, alice_rooms, _, _) = connect_authenticated(address, &app, &alice_token).await;
    let (mut bob, bob_rooms, _, _) = connect_authenticated(address, &app, &bob_token).await;
    let (mut mallory, mallory_rooms, _, _) =
        connect_authenticated(address, &app, &mallory_token).await;
    assert!(alice_rooms.contains(&conversation_id));
    assert!(bob_rooms.contains(&conversation_id));
    assert!(!mallory_rooms.contains(&conversation_id));
    let bob_online = receive_json(&mut alice).await;
    assert_eq!(bob_online["type"], "presence:update");
    assert_eq!(bob_online["user_id"], bob_id.to_string());
    assert_eq!(bob_online["status"], "online");

    let client_message_id = Uuid::new_v4();
    alice
        .send(Message::Text(
            json!({
                "type": "message:send",
                "conversation_id": conversation_id,
                "content": "first online message",
                "client_message_id": client_message_id
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("send message through WebSocket");
    let alice_frame_one = receive_json(&mut alice).await;
    let alice_frame_two = receive_json(&mut alice).await;
    assert!(
        [
            alice_frame_one["type"].as_str(),
            alice_frame_two["type"].as_str()
        ]
        .contains(&Some("message:new"))
    );
    assert!(
        [
            alice_frame_one["type"].as_str(),
            alice_frame_two["type"].as_str()
        ]
        .contains(&Some("message:sent"))
    );
    let alice_message = if alice_frame_one["type"] == "message:new" {
        alice_frame_one
    } else {
        alice_frame_two
    };
    let bob_message = receive_json(&mut bob).await;
    assert_eq!(alice_message["type"], "message:new");
    assert_eq!(bob_message["type"], "message:new");
    assert_eq!(alice_message["message"]["id"], bob_message["message"]["id"]);
    assert_eq!(
        alice_message["message"]["client_message_id"],
        client_message_id.to_string()
    );
    let first_message_id = alice_message["message"]["id"]
        .as_str()
        .expect("created message UUID")
        .to_owned();

    alice
        .send(Message::Text(
            json!({
                "type": "message:send",
                "conversation_id": conversation_id,
                "content": "first online message",
                "client_message_id": client_message_id
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("retry message through WebSocket");
    let duplicate_ack = receive_json(&mut alice).await;
    assert_eq!(duplicate_ack["type"], "message:sent");
    assert_eq!(duplicate_ack["message"]["id"], first_message_id);

    let duplicate_rest_response = app
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/conversations/{conversation_id}/messages"),
            &alice_token,
            json!({
                "content": "first online message",
                "client_message_id": client_message_id
            }),
        ))
        .await
        .expect("retry message through REST");
    assert_eq!(duplicate_rest_response.status(), StatusCode::OK);
    assert_eq!(
        response_json(duplicate_rest_response).await["id"],
        first_message_id
    );
    assert!(
        timeout(Duration::from_millis(250), bob.next())
            .await
            .is_err()
    );
    let idempotency_client = pool.get().await.expect("database connection");
    let idempotent_count: i64 = idempotency_client
        .query_one(
            "SELECT count(*) FROM messages \
             WHERE conversation_id = $1 AND sender_id = $2 AND client_message_id = $3",
            &[
                &Uuid::parse_str(&conversation_id).expect("conversation UUID"),
                &alice_id,
                &client_message_id,
            ],
        )
        .await
        .expect("count idempotent message")
        .get(0);
    assert_eq!(idempotent_count, 1);
    assert!(
        timeout(Duration::from_millis(250), mallory.next())
            .await
            .is_err()
    );

    alice
        .send(Message::Text(
            json!({
                "type": "typing",
                "conversation_id": conversation_id,
                "is_typing": true
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("send typing state");
    let bob_typing = receive_json(&mut bob).await;
    assert_eq!(bob_typing["type"], "typing");
    assert_eq!(bob_typing["conversation_id"], conversation_id);
    assert_eq!(bob_typing["user_id"], alice_id.to_string());
    assert_eq!(bob_typing["is_typing"], true);
    assert!(
        timeout(Duration::from_millis(250), alice.next())
            .await
            .is_err()
    );
    assert!(
        timeout(Duration::from_millis(250), mallory.next())
            .await
            .is_err()
    );

    mallory
        .send(Message::Text(
            json!({
                "type": "typing",
                "conversation_id": conversation_id,
                "is_typing": true
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("send unauthorized typing state");
    let unauthorized_typing = receive_json(&mut mallory).await;
    assert_eq!(unauthorized_typing["type"], "error");
    assert_eq!(unauthorized_typing["code"], "forbidden");
    assert!(
        timeout(Duration::from_millis(250), bob.next())
            .await
            .is_err()
    );

    bob.send(Message::Text(
        json!({
            "type": "message:delivered",
            "conversation_id": conversation_id,
            "message_id": first_message_id
        })
        .to_string()
        .into(),
    ))
    .await
    .expect("send delivery receipt");
    let delivery_event = receive_json(&mut alice).await;
    assert_eq!(delivery_event["type"], "message:delivered");
    assert_eq!(delivery_event["user_id"], bob_id.to_string());
    assert_eq!(
        delivery_event["message_created_at"],
        alice_message["message"]["created_at"]
    );
    let _bob_delivery_event = receive_json(&mut bob).await;

    bob.send(Message::Text(
        json!({
            "type": "message:read",
            "conversation_id": conversation_id,
            "message_id": first_message_id
        })
        .to_string()
        .into(),
    ))
    .await
    .expect("send read receipt");
    let read_event = receive_json(&mut alice).await;
    assert_eq!(read_event["type"], "message:read");
    assert_eq!(read_event["user_id"], bob_id.to_string());
    let _bob_read_event = receive_json(&mut bob).await;

    let client = pool.get().await.expect("database connection");
    let receipts = client
        .query_one(
            "SELECT last_delivered_message_id, last_read_message_id, \
                    last_delivered_at IS NOT NULL AS delivered, \
                    last_read_at IS NOT NULL AS is_read \
             FROM conversation_participants \
             WHERE conversation_id = $1 AND user_id = $2",
            &[
                &Uuid::parse_str(&conversation_id).expect("conversation UUID"),
                &bob_id,
            ],
        )
        .await
        .expect("load persisted participant receipts");
    let delivered_id: Option<Uuid> = receipts.get("last_delivered_message_id");
    let read_id: Option<Uuid> = receipts.get("last_read_message_id");
    assert_eq!(
        delivered_id,
        Some(Uuid::parse_str(&first_message_id).unwrap())
    );
    assert_eq!(read_id, Some(Uuid::parse_str(&first_message_id).unwrap()));
    assert!(receipts.get::<_, bool>("delivered"));
    assert!(receipts.get::<_, bool>("is_read"));

    bob.send(Message::Close(None))
        .await
        .expect("close Bob's WebSocket before disconnecting");
    let close = timeout(Duration::from_secs(3), bob.next())
        .await
        .expect("timed out waiting for Bob's WebSocket to close")
        .expect("Bob's WebSocket stream ended");
    match close {
        Ok(Message::Close(_))
        | Err(tokio_tungstenite::tungstenite::Error::Protocol(
            ProtocolError::ResetWithoutClosingHandshake,
        )) => {}
        other => panic!("expected a terminal WebSocket close, got {other:?}"),
    }
    drop(bob);
    let bob_offline = receive_json(&mut alice).await;
    assert_eq!(bob_offline["type"], "presence:update");
    assert_eq!(bob_offline["user_id"], bob_id.to_string());
    assert_eq!(bob_offline["status"], "offline");
    for content in ["missed message one", "missed message two"] {
        alice
            .send(Message::Text(
                json!({
                    "type": "message:send",
                    "conversation_id": conversation_id,
                    "content": content
                })
                .to_string()
                .into(),
            ))
            .await
            .expect("send message while Bob is disconnected");
        assert_eq!(receive_json(&mut alice).await["type"], "message:new");
    }

    let (mut bob, bob_rooms, _, bob_subscriptions) =
        connect_authenticated(address, &app, &bob_token).await;
    assert!(bob_rooms.contains(&conversation_id));
    let bob_markers = bob_subscriptions["receipt_markers"]
        .as_array()
        .expect("receipt marker snapshot")
        .iter()
        .find(|marker| marker["user_id"] == bob_id.to_string())
        .expect("Bob's receipt markers");
    assert_eq!(bob_markers["read"]["message_id"], first_message_id);
    let first_page = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/conversations/{conversation_id}/messages/since?after_id={first_message_id}&limit=1"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {bob_token}"))
                .body(Body::empty())
                .expect("build catch-up request"),
        )
        .await
        .expect("catch-up response");
    assert_eq!(first_page.status(), StatusCode::OK);
    let first_page = response_json(first_page).await;
    assert_eq!(first_page["messages"].as_array().unwrap().len(), 1);
    assert_eq!(first_page["messages"][0]["content"], "missed message one");
    assert_eq!(first_page["has_more"], true);
    let next_after_id = first_page["next_after_id"]
        .as_str()
        .expect("next catch-up message UUID");

    let second_page = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/conversations/{conversation_id}/messages/since?after_id={next_after_id}&limit=1"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {bob_token}"))
                .body(Body::empty())
                .expect("build next catch-up request"),
        )
        .await
        .expect("next catch-up response");
    assert_eq!(second_page.status(), StatusCode::OK);
    let second_page = response_json(second_page).await;
    assert_eq!(second_page["messages"][0]["content"], "missed message two");
    assert_eq!(second_page["has_more"], false);

    alice
        .send(Message::Close(None))
        .await
        .expect("close Alice socket");
    bob.send(Message::Close(None))
        .await
        .expect("close Bob socket");
    mallory
        .send(Message::Close(None))
        .await
        .expect("close Mallory socket");
    server_task.abort();
    cleanup(&pool, &[alice_id, bob_id, mallory_id]).await;
}

#[rstest]
#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and TEST_REDIS_URL with an isolated test database and Redis"]
/// Verify authorized messages and receipts cross between two real WebSocket servers once each.
async fn redis_relays_messages_and_receipts_between_websocket_instances_once() {
    let (app_a, app_b, pool) = cross_instance_test_apps();
    let (alice_id, alice_token) = create_user(&pool).await;
    let (bob_id, bob_token) = create_user(&pool).await;
    let (mallory_id, mallory_token) = create_user(&pool).await;

    let conversation = app_a
        .clone()
        .oneshot(json_request(
            "POST",
            "/conversations/direct",
            &alice_token,
            json!({"user_id": bob_id}),
        ))
        .await
        .expect("create direct conversation");
    assert_eq!(conversation.status(), StatusCode::OK);
    let conversation_id = response_json(conversation).await["id"]
        .as_str()
        .expect("conversation UUID")
        .to_owned();

    wait_for_redis(&app_a).await;
    wait_for_redis(&app_b).await;
    let (address_a, server_a) = start_server(app_a.clone()).await;
    let (address_b, server_b) = start_server(app_b.clone()).await;
    let (mut alice, alice_rooms, _, _) =
        connect_authenticated(address_a, &app_a, &alice_token).await;
    let (mut bob, bob_rooms, _, _) = connect_authenticated(address_b, &app_b, &bob_token).await;
    let (mut mallory, mallory_rooms, _, _) =
        connect_authenticated(address_b, &app_b, &mallory_token).await;
    assert!(alice_rooms.contains(&conversation_id));
    assert!(bob_rooms.contains(&conversation_id));
    assert!(!mallory_rooms.contains(&conversation_id));

    alice
        .send(Message::Text(
            json!({
                "type": "message:send",
                "conversation_id": conversation_id,
                "content": "cross-instance message"
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("send message through instance A");
    let alice_message = receive_json(&mut alice).await;
    let bob_message = receive_json(&mut bob).await;
    assert_eq!(alice_message["type"], "message:new");
    assert_eq!(bob_message["type"], "message:new");
    assert_eq!(alice_message["message"]["id"], bob_message["message"]["id"]);
    assert!(
        timeout(Duration::from_millis(300), alice.next())
            .await
            .is_err(),
        "the sending socket must not receive a duplicate self-echo"
    );
    assert!(
        timeout(Duration::from_millis(300), bob.next())
            .await
            .is_err(),
        "the remote participant must receive one copy"
    );
    assert!(
        timeout(Duration::from_millis(300), mallory.next())
            .await
            .is_err(),
        "a non-participant must not receive the conversation event"
    );

    let message_id = alice_message["message"]["id"]
        .as_str()
        .expect("message UUID")
        .to_owned();
    bob.send(Message::Text(
        json!({
            "type": "message:delivered",
            "conversation_id": conversation_id,
            "message_id": message_id
        })
        .to_string()
        .into(),
    ))
    .await
    .expect("send delivery receipt through instance B");
    let bob_receipt = receive_json(&mut bob).await;
    let alice_receipt = receive_json(&mut alice).await;
    assert_eq!(bob_receipt["type"], "message:delivered");
    assert_eq!(alice_receipt["type"], "message:delivered");
    assert_eq!(bob_receipt["message_id"], alice_receipt["message_id"]);
    assert_eq!(bob_receipt["user_id"], bob_id.to_string());
    assert!(
        timeout(Duration::from_millis(300), alice.next())
            .await
            .is_err(),
        "the remote receipt must not be duplicated"
    );
    assert!(
        timeout(Duration::from_millis(300), bob.next())
            .await
            .is_err(),
        "the receipt sender must not receive a duplicate self-echo"
    );
    assert!(
        timeout(Duration::from_millis(300), mallory.next())
            .await
            .is_err(),
        "a non-participant must not receive the receipt"
    );

    alice
        .send(Message::Close(None))
        .await
        .expect("close Alice WebSocket");
    bob.send(Message::Close(None))
        .await
        .expect("close Bob WebSocket");
    mallory
        .send(Message::Close(None))
        .await
        .expect("close Mallory WebSocket");
    server_a.abort();
    server_b.abort();
    cleanup(&pool, &[alice_id, bob_id, mallory_id]).await;
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and migrations 001 through 003"]
/// Verify conversation event fanout and exclude users outside the affected group.
async fn conversation_events_reach_only_current_and_affected_members() {
    let (app, pool) = database_test_app();
    let (alice_id, alice_token) = create_user(&pool).await;
    let (bob_id, bob_token) = create_user(&pool).await;
    let (mallory_id, mallory_token) = create_user(&pool).await;
    let (dave_id, dave_token) = create_user(&pool).await;
    let created = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/conversations/groups",
            &alice_token,
            json!({"name":"Realtime group", "participant_ids":[bob_id]}),
        ))
        .await
        .expect("create group");
    assert_eq!(created.status(), StatusCode::CREATED);
    let conversation_id = response_json(created).await["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (address, server_task) = start_server(app.clone()).await;
    let (mut alice, _, alice_snapshot, _) =
        connect_authenticated(address, &app, &alice_token).await;
    assert_eq!(alice_snapshot["online_user_ids"], json!([]));
    let (mut bob, _, bob_snapshot, _) = connect_authenticated(address, &app, &bob_token).await;
    assert_eq!(
        bob_snapshot["online_user_ids"],
        json!([alice_id.to_string()])
    );
    let bob_online = receive_json(&mut alice).await;
    assert_eq!(bob_online["type"], "presence:update");
    assert_eq!(bob_online["user_id"], bob_id.to_string());
    assert_eq!(bob_online["status"], "online");
    let (mut mallory, _, mallory_snapshot, _) =
        connect_authenticated(address, &app, &mallory_token).await;
    assert_eq!(mallory_snapshot["online_user_ids"], json!([]));
    let (mut dave, _, dave_snapshot, _) = connect_authenticated(address, &app, &dave_token).await;
    assert_eq!(dave_snapshot["online_user_ids"], json!([]));

    let added = app
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/conversations/{conversation_id}/participants"),
            &alice_token,
            json!({"user_id":mallory_id}),
        ))
        .await
        .expect("add participant");
    assert_eq!(added.status(), StatusCode::NO_CONTENT);
    let alice_update = receive_json(&mut alice).await;
    let bob_update = receive_json(&mut bob).await;
    let mallory_created = receive_json(&mut mallory).await;
    assert_eq!(alice_update["type"], "conversation:updated");
    assert_eq!(bob_update["type"], "conversation:updated");
    assert_eq!(mallory_created["type"], "conversation:created");
    assert_eq!(mallory_created["conversation"]["id"], conversation_id);
    assert!(
        timeout(Duration::from_millis(250), dave.next())
            .await
            .is_err()
    );

    let role = app
        .clone()
        .oneshot(json_request(
            "PATCH",
            &format!("/conversations/{conversation_id}/participants/{mallory_id}"),
            &alice_token,
            json!({"role":"admin"}),
        ))
        .await
        .expect("change role");
    assert_eq!(role.status(), StatusCode::NO_CONTENT);
    for socket in [&mut alice, &mut bob, &mut mallory] {
        let event = receive_json(socket).await;
        assert_eq!(event["type"], "conversation:updated");
    }
    assert!(
        timeout(Duration::from_millis(250), dave.next())
            .await
            .is_err()
    );

    let removed = app
        .clone()
        .oneshot(json_request(
            "DELETE",
            &format!("/conversations/{conversation_id}/participants/{mallory_id}"),
            &alice_token,
            json!({}),
        ))
        .await
        .expect("remove participant");
    assert_eq!(removed.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        receive_json(&mut alice).await["type"],
        "conversation:updated"
    );
    assert_eq!(receive_json(&mut bob).await["type"], "conversation:updated");
    let mallory_removed = receive_json(&mut mallory).await;
    assert_eq!(mallory_removed["type"], "conversation:removed");
    assert_eq!(mallory_removed["conversation_id"], conversation_id);
    assert!(
        timeout(Duration::from_millis(250), dave.next())
            .await
            .is_err()
    );

    let deleted = app
        .clone()
        .oneshot(json_request(
            "DELETE",
            &format!("/conversations/{conversation_id}"),
            &alice_token,
            json!({}),
        ))
        .await
        .expect("delete group");
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
    for socket in [&mut alice, &mut bob] {
        let event = receive_json(socket).await;
        assert_eq!(event["type"], "conversation:removed");
        assert_eq!(event["conversation_id"], conversation_id);
    }
    assert!(
        timeout(Duration::from_millis(250), dave.next())
            .await
            .is_err()
    );

    server_task.abort();
    cleanup(&pool, &[alice_id, bob_id, mallory_id, dave_id]).await;
}

#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and migrations 001 through 003"]
/// Count sockets per user so a second tab closing does not emit offline.
async fn presence_waits_for_the_last_socket_to_close() {
    let (app, pool) = database_test_app();
    let (alice_id, alice_token) = create_user(&pool).await;
    let (bob_id, bob_token) = create_user(&pool).await;
    let direct = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/conversations/direct",
            &alice_token,
            json!({"user_id":bob_id}),
        ))
        .await
        .expect("create direct conversation");
    assert_eq!(direct.status(), StatusCode::OK);

    let (address, server_task) = start_server(app.clone()).await;
    let (mut alice, _, alice_snapshot, _) =
        connect_authenticated(address, &app, &alice_token).await;
    assert_eq!(alice_snapshot["online_user_ids"], json!([]));
    let (mut bob_first, _, first_snapshot, _) =
        connect_authenticated(address, &app, &bob_token).await;
    assert_eq!(
        first_snapshot["online_user_ids"],
        json!([alice_id.to_string()])
    );
    let online = receive_json(&mut alice).await;
    assert_eq!(online["type"], "presence:update");
    assert_eq!(online["user_id"], bob_id.to_string());
    assert_eq!(online["status"], "online");
    let (mut bob_second, _, second_snapshot, _) =
        connect_authenticated(address, &app, &bob_token).await;
    assert_eq!(
        second_snapshot["online_user_ids"],
        json!([alice_id.to_string()])
    );

    bob_first
        .send(Message::Close(None))
        .await
        .expect("close first Bob socket");
    assert!(
        timeout(Duration::from_millis(300), alice.next())
            .await
            .is_err()
    );
    bob_second
        .send(Message::Close(None))
        .await
        .expect("close second Bob socket");
    let offline = receive_json(&mut alice).await;
    assert_eq!(offline["type"], "presence:update");
    assert_eq!(offline["user_id"], bob_id.to_string());
    assert_eq!(offline["status"], "offline");

    alice
        .send(Message::Close(None))
        .await
        .expect("close Alice socket");
    server_task.abort();
    cleanup(&pool, &[alice_id, bob_id]).await;
}
