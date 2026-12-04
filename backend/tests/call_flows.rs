//! Integration tests for 1-to-1 calls: lifecycle, signaling relay, history,
//! TURN credentials, disconnections and cross-instance delivery.
//!
//! They require `TEST_DATABASE_URL` to name a dedicated database ending in
//! `_test` with migrations 001 through 004 applied. The cross-instance test
//! also requires `TEST_REDIS_URL`. Run them with
//! `cargo test --test call_flows -- --ignored`.

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use backend::{
    auth::{jwt::mint_access_token, password::hash_password},
    calls::spawn_call_sweeper,
    config::{CallSettings, Config, TurnSettings},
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
use tokio_tungstenite::{WebSocketStream, connect_async, tungstenite::Message};
use tower::ServiceExt;
use uuid::Uuid;

/// Fixed test-only secret accepted by the test applications.
const TEST_JWT_SECRET: &str = "Y2hhdC1pc2VuLXRlc3Qtc2VjcmV0";
/// Test-only TURN secret; real deployments read it from Secret Manager.
const TEST_TURN_SECRET: &str = "test-turn-shared-secret";
/// Ringing delay shortened so expiry tests stay fast.
const TEST_RING_TIMEOUT: Duration = Duration::from_millis(1_500);
/// Disconnection grace shortened so disconnection tests stay fast.
const TEST_DISCONNECT_GRACE: Duration = Duration::from_millis(600);
/// Tests run one at a time: every test instance runs a sweeper over the whole
/// shared test database, and without Redis an instance sees the users of other
/// instances as offline (as a real multi-instance deployment without Redis
/// would). Serializing keeps each test's calls away from other sweepers.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// Client WebSocket type used by the local integration test server.
type TestWebSocket = WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Database URL of the dedicated test database, refusing non-test databases.
fn test_database() -> (String, Pool) {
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
        "refusing to run call integration tests unless database name ends in _test"
    );
    let pool = Pool::builder(Manager::new(pg_config, tokio_postgres::NoTls))
        .max_size(8)
        .build()
        .expect("build test database pool");
    (database_url, pool)
}

/// Configuration with short call delays and a test TURN server.
fn test_config(database_url: &str) -> Config {
    Config::new(
        database_url.to_owned(),
        TEST_JWT_SECRET.to_owned(),
        "127.0.0.1:0".parse().expect("valid bind address"),
    )
    .with_call_settings(CallSettings {
        ring_timeout: TEST_RING_TIMEOUT,
        disconnect_grace: TEST_DISCONNECT_GRACE,
        sweep_interval: Duration::from_millis(100),
    })
    .with_turn(
        TurnSettings::new(
            vec!["stun:turn.example.test:3478".to_owned()],
            vec!["turn:turn.example.test:3478?transport=udp".to_owned()],
            Some(TEST_TURN_SECRET.to_owned()),
            Duration::from_secs(3_600),
        )
        .expect("valid test TURN settings"),
    )
}

/// One backend instance (router, served address and sweeper) for the test.
struct Instance {
    app: Router,
    address: SocketAddr,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for Instance {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// Start an instance with its sweeper on an ephemeral port.
async fn start_instance(config: Config, pool: Pool) -> Instance {
    let state = AppState::new(pool, Arc::new(config));
    let sweeper = spawn_call_sweeper(state.clone());
    let app = build_router(state);
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind local test server");
    let address = listener.local_addr().expect("read local server address");
    let server_app = app.clone();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            server_app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .expect("serve test app");
    });
    Instance {
        app,
        address,
        tasks: vec![sweeper, server],
    }
}

/// Insert a uniquely named user and mint a token accepted by the test app.
async fn create_user(pool: &Pool) -> (Uuid, String) {
    let suffix = Uuid::new_v4().simple().to_string();
    let username = format!("c{}", &suffix[..31]);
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

/// Remove calls, conversations and users created by a test.
async fn cleanup(pool: &Pool, users: &[Uuid]) {
    let client = pool.get().await.expect("database connection");
    client
        .execute(
            "DELETE FROM calls WHERE caller_id = ANY($1) OR callee_id = ANY($1)",
            &[&users],
        )
        .await
        .expect("delete test calls");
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

/// Send an authenticated HTTP request and decode the JSON body (if any).
async fn http(
    app: &Router,
    method: &str,
    uri: &str,
    token: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    let body = match body {
        Some(body) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(body.to_string())
        }
        None => Body::empty(),
    };
    let response = app
        .clone()
        .oneshot(builder.body(body).expect("build request"))
        .await
        .expect("HTTP response");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("read response body")
        .to_bytes();
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("parse response JSON")
    };
    (status, json)
}

/// Create a private conversation between two users and return its ID.
async fn direct_conversation(app: &Router, token: &str, other: Uuid) -> Uuid {
    let (status, body) = http(
        app,
        "POST",
        "/conversations/direct",
        token,
        Some(json!({"user_id": other})),
    )
    .await;
    assert!(status.is_success(), "direct conversation: {status} {body}");
    body["id"]
        .as_str()
        .expect("conversation id")
        .parse()
        .expect("UUID")
}

/// Open an authenticated socket and consume its startup frames.
async fn connect(instance: &Instance, token: &str) -> TestWebSocket {
    let (status, body) = http(&instance.app, "POST", "/auth/ws-ticket", token, None).await;
    assert_eq!(status, StatusCode::CREATED);
    let ticket = body["ticket"].as_str().expect("ticket").to_owned();
    let (mut socket, _) = connect_async(format!("ws://{}/ws", instance.address))
        .await
        .expect("connect to WebSocket gateway");
    socket
        .send(Message::Text(
            json!({"type": "auth", "ticket": ticket}).to_string().into(),
        ))
        .await
        .expect("send authentication frame");
    for expected in [
        "connection:ready",
        "conversations:subscribed",
        "presence:snapshot",
    ] {
        assert_eq!(next_frame(&mut socket).await["type"], expected);
    }
    socket
}

/// Send one JSON frame.
async fn send(socket: &mut TestWebSocket, frame: Value) {
    socket
        .send(Message::Text(frame.to_string().into()))
        .await
        .expect("send frame");
}

/// Next JSON text frame, failing after three seconds.
async fn next_frame(socket: &mut TestWebSocket) -> Value {
    loop {
        let message = timeout(Duration::from_secs(3), socket.next())
            .await
            .expect("timed out waiting for a WebSocket frame")
            .expect("WebSocket stream ended")
            .expect("read WebSocket frame");
        match message {
            Message::Text(text) => {
                return serde_json::from_str(text.as_str()).expect("parse frame");
            }
            Message::Ping(_) | Message::Pong(_) => continue,
            other => panic!("expected a JSON text frame, got {other:?}"),
        }
    }
}

/// Whether a frame belongs to the call protocol (others, like presence, are skipped).
fn is_call_frame(frame: &Value) -> bool {
    let kind = frame["type"].as_str().unwrap_or_default();
    kind.starts_with("call:") || kind.starts_with("webrtc:") || kind == "error"
}

/// Next call, signaling or error frame, skipping presence and room updates.
async fn next_call_frame(socket: &mut TestWebSocket) -> Value {
    loop {
        let frame = next_frame(socket).await;
        if is_call_frame(&frame) {
            return frame;
        }
    }
}

/// Assert that no call frame arrives during `wait` (no duplicate, no leak).
async fn expect_no_call_frame(socket: &mut TestWebSocket, wait: Duration) {
    let deadline = tokio::time::Instant::now() + wait;
    while let Ok(message) = tokio::time::timeout_at(deadline, socket.next()).await {
        let Some(Ok(Message::Text(text))) = message else {
            continue;
        };
        let frame: Value = serde_json::from_str(text.as_str()).expect("parse frame");
        assert!(!is_call_frame(&frame), "unexpected call frame: {frame}");
    }
}

/// Every call frame received during `wait`.
async fn collect_call_frames(socket: &mut TestWebSocket, wait: Duration) -> Vec<Value> {
    let deadline = tokio::time::Instant::now() + wait;
    let mut frames = Vec::new();
    while let Ok(message) = tokio::time::timeout_at(deadline, socket.next()).await {
        let Some(Ok(Message::Text(text))) = message else {
            continue;
        };
        let frame: Value = serde_json::from_str(text.as_str()).expect("parse frame");
        if is_call_frame(&frame) {
            frames.push(frame);
        }
    }
    frames
}

/// Invite and return the call ID from the caller's `call:ringing` frame.
async fn invite(
    caller: &mut TestWebSocket,
    conversation_id: Uuid,
    target: Uuid,
    call_type: &str,
) -> Value {
    send(
        caller,
        json!({
            "type": "call:invite",
            "conversation_id": conversation_id,
            "target_user_id": target,
            "call_type": call_type
        }),
    )
    .await;
    next_call_frame(caller).await
}

/// Assert an `error` frame with the given code (and call, when expected).
fn assert_error(frame: &Value, code: &str, call_id: Option<&Value>) {
    assert_eq!(frame["type"], "error", "expected error, got {frame}");
    assert_eq!(frame["code"], code, "unexpected error {frame}");
    if let Some(call_id) = call_id {
        assert_eq!(&frame["call_id"], call_id);
    }
}

#[rstest]
#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and migrations 001 through 004"]
/// RINGING → ACTIVE → ENDED with SDP/ICE relay, history and TURN credentials.
async fn completes_a_call_and_relays_signaling_only_to_the_peer() {
    let _serial = SERIAL.lock().await;
    let (database_url, pool) = test_database();
    let instance = start_instance(test_config(&database_url), pool.clone()).await;
    let (alice, alice_token) = create_user(&pool).await;
    let (bob, bob_token) = create_user(&pool).await;
    let (mallory, mallory_token) = create_user(&pool).await;
    let conversation = direct_conversation(&instance.app, &alice_token, bob).await;
    let mut alice_ws = connect(&instance, &alice_token).await;
    let mut bob_ws = connect(&instance, &bob_token).await;
    let mut mallory_ws = connect(&instance, &mallory_token).await;

    let ringing = invite(&mut alice_ws, conversation, bob, "video").await;
    assert_eq!(ringing["type"], "call:ringing");
    let call = &ringing["call"];
    let call_id = call["id"].clone();
    assert_eq!(call["status"], "ringing");
    assert_eq!(call["call_type"], "video");
    assert_eq!(call["caller_id"], json!(alice));
    assert_eq!(call["callee_id"], json!(bob));
    let invitation = next_call_frame(&mut bob_ws).await;
    assert_eq!(invitation["type"], "call:invite");
    assert_eq!(invitation["call"]["id"], call_id);

    // TURN credentials are reserved to participants of a live call.
    let ice_uri = format!("/calls/{}/ice-servers", call_id.as_str().expect("call id"));
    let (status, ice) = http(&instance.app, "GET", &ice_uri, &bob_token, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ice["ttl_seconds"], 3_600);
    assert_eq!(
        ice["ice_servers"][0]["urls"][0],
        "stun:turn.example.test:3478"
    );
    let username = ice["ice_servers"][1]["username"]
        .as_str()
        .expect("TURN username");
    assert!(username.ends_with(&format!(":{bob}")));
    assert!(ice["ice_servers"][1]["credential"].as_str().is_some());
    assert!(!ice.to_string().contains(TEST_TURN_SECRET));
    let (status, _) = http(&instance.app, "GET", &ice_uri, &mallory_token, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    send(
        &mut bob_ws,
        json!({"type": "call:accept", "call_id": call_id}),
    )
    .await;
    for socket in [&mut alice_ws, &mut bob_ws] {
        let accepted = next_call_frame(socket).await;
        assert_eq!(accepted["type"], "call:accept");
        assert_eq!(accepted["call"]["status"], "active");
        assert!(accepted["call"]["answered_at"].is_string());
    }

    send(
        &mut alice_ws,
        json!({"type": "webrtc:offer", "call_id": call_id, "sdp": "v=0 offer"}),
    )
    .await;
    let offer = next_call_frame(&mut bob_ws).await;
    assert_eq!(
        offer,
        json!({"type": "webrtc:offer", "call_id": call_id, "from_user_id": alice, "sdp": "v=0 offer"})
    );
    send(
        &mut bob_ws,
        json!({"type": "webrtc:answer", "call_id": call_id, "sdp": "v=0 answer"}),
    )
    .await;
    let answer = next_call_frame(&mut alice_ws).await;
    assert_eq!(answer["type"], "webrtc:answer");
    assert_eq!(answer["from_user_id"], json!(bob));
    assert_eq!(answer["sdp"], "v=0 answer");
    send(
        &mut bob_ws,
        json!({
            "type": "webrtc:ice-candidate",
            "call_id": call_id,
            "candidate": "candidate:1 1 udp 2122260223 192.0.2.10 54400 typ host",
            "sdp_mid": "0",
            "sdp_mline_index": 0
        }),
    )
    .await;
    let candidate = next_call_frame(&mut alice_ws).await;
    assert_eq!(candidate["type"], "webrtc:ice-candidate");
    assert_eq!(candidate["sdp_mid"], "0");
    assert_eq!(candidate["sdp_mline_index"], 0);

    // A non-participant can neither inject signaling nor receive any.
    send(
        &mut mallory_ws,
        json!({"type": "webrtc:offer", "call_id": call_id, "sdp": "v=0 evil"}),
    )
    .await;
    assert_error(
        &next_call_frame(&mut mallory_ws).await,
        "forbidden",
        Some(&call_id),
    );
    send(
        &mut mallory_ws,
        json!({"type": "call:hangup", "call_id": call_id}),
    )
    .await;
    assert_error(
        &next_call_frame(&mut mallory_ws).await,
        "forbidden",
        Some(&call_id),
    );
    expect_no_call_frame(&mut bob_ws, Duration::from_millis(300)).await;

    send(
        &mut alice_ws,
        json!({"type": "call:hangup", "call_id": call_id}),
    )
    .await;
    for socket in [&mut alice_ws, &mut bob_ws] {
        let ended = next_call_frame(socket).await;
        assert_eq!(ended["type"], "call:hangup");
        assert_eq!(ended["call"]["status"], "ended");
        assert_eq!(ended["call"]["end_reason"], "hangup");
    }

    // Signaling and credentials stop with the call.
    send(
        &mut bob_ws,
        json!({"type": "webrtc:offer", "call_id": call_id, "sdp": "v=0 late"}),
    )
    .await;
    assert_error(
        &next_call_frame(&mut bob_ws).await,
        "invalid_state",
        Some(&call_id),
    );
    let (status, _) = http(&instance.app, "GET", &ice_uri, &bob_token, None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    expect_no_call_frame(&mut alice_ws, Duration::from_millis(200)).await;

    let history_uri = format!("/conversations/{conversation}/calls");
    let (status, history) = http(&instance.app, "GET", &history_uri, &bob_token, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(history["has_more"], false);
    assert_eq!(history["calls"].as_array().expect("calls").len(), 1);
    assert_eq!(history["calls"][0]["id"], call_id);
    assert_eq!(history["calls"][0]["end_reason"], "hangup");
    assert!(
        !history.to_string().contains("v=0"),
        "history must not expose SDP"
    );
    let (status, _) = http(&instance.app, "GET", &history_uri, &mallory_token, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = http(
        &instance.app,
        "GET",
        &format!("{history_uri}?limit=0"),
        &bob_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    cleanup(&pool, &[alice, bob, mallory]).await;
}

#[rstest]
#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and migrations 001 through 004"]
/// DECLINED by the callee, then MISSED after the ringing delay, with paginated history.
async fn records_declined_and_missed_calls() {
    let _serial = SERIAL.lock().await;
    let (database_url, pool) = test_database();
    let instance = start_instance(test_config(&database_url), pool.clone()).await;
    let (alice, alice_token) = create_user(&pool).await;
    let (bob, bob_token) = create_user(&pool).await;
    let conversation = direct_conversation(&instance.app, &alice_token, bob).await;
    let mut alice_ws = connect(&instance, &alice_token).await;
    let mut bob_ws = connect(&instance, &bob_token).await;

    let ringing = invite(&mut alice_ws, conversation, bob, "audio").await;
    let call_id = ringing["call"]["id"].clone();
    next_call_frame(&mut bob_ws).await;
    send(
        &mut bob_ws,
        json!({"type": "call:reject", "call_id": call_id}),
    )
    .await;
    for socket in [&mut alice_ws, &mut bob_ws] {
        let declined = next_call_frame(socket).await;
        assert_eq!(declined["type"], "call:reject");
        assert_eq!(declined["call"]["status"], "declined");
        assert_eq!(declined["call"]["end_reason"], "declined");
    }

    let ringing = invite(&mut alice_ws, conversation, bob, "audio").await;
    assert_eq!(
        ringing["type"], "call:ringing",
        "a declined call must not keep users busy"
    );
    let missed_id = ringing["call"]["id"].clone();
    next_call_frame(&mut bob_ws).await;
    for socket in [&mut alice_ws, &mut bob_ws] {
        let missed = next_call_frame(socket).await;
        assert_eq!(missed["type"], "call:missed");
        assert_eq!(missed["call"]["id"], missed_id);
        assert_eq!(missed["call"]["end_reason"], "timeout");
    }
    send(
        &mut bob_ws,
        json!({"type": "call:accept", "call_id": missed_id}),
    )
    .await;
    assert_error(
        &next_call_frame(&mut bob_ws).await,
        "invalid_state",
        Some(&missed_id),
    );

    let uri = format!("/conversations/{conversation}/calls?limit=1");
    let (status, first) = http(&instance.app, "GET", &uri, &alice_token, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first["calls"][0]["status"], "missed");
    assert_eq!(first["has_more"], true);
    let next = format!(
        "{uri}&before_started_at={}&before_id={}",
        urlencode(first["next_before_started_at"].as_str().expect("cursor")),
        first["next_before_id"].as_str().expect("cursor id")
    );
    let (_, second) = http(&instance.app, "GET", &next, &alice_token, None).await;
    assert_eq!(second["calls"][0]["status"], "declined");
    assert_eq!(second["has_more"], false);

    cleanup(&pool, &[alice, bob]).await;
}

/// Percent-encode the characters of an RFC 3339 timestamp used in a query string.
fn urlencode(value: &str) -> String {
    value.replace('+', "%2B").replace(':', "%3A")
}

#[rstest]
#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and migrations 001 through 004"]
/// Invalid transitions, double acceptance, busy users and unsupported conversations.
async fn refuses_invalid_transitions_and_concurrent_calls() {
    let _serial = SERIAL.lock().await;
    let (database_url, pool) = test_database();
    let instance = start_instance(test_config(&database_url), pool.clone()).await;
    let (alice, alice_token) = create_user(&pool).await;
    let (bob, bob_token) = create_user(&pool).await;
    let (carol, carol_token) = create_user(&pool).await;
    let alice_bob = direct_conversation(&instance.app, &alice_token, bob).await;
    let carol_bob = direct_conversation(&instance.app, &carol_token, bob).await;
    let alice_carol = direct_conversation(&instance.app, &alice_token, carol).await;
    let (status, group) = http(
        &instance.app,
        "POST",
        "/conversations/groups",
        &alice_token,
        Some(json!({"name": "Trio", "participant_ids": [bob, carol]})),
    )
    .await;
    assert!(status.is_success());
    let group_id: Uuid = group["id"]
        .as_str()
        .expect("group id")
        .parse()
        .expect("UUID");
    let mut alice_ws = connect(&instance, &alice_token).await;
    let mut bob_tab1 = connect(&instance, &bob_token).await;
    let mut bob_tab2 = connect(&instance, &bob_token).await;
    let mut carol_ws = connect(&instance, &carol_token).await;

    // Groups, foreign conversations and wrong targets are refused.
    assert_error(
        &invite(&mut alice_ws, group_id, bob, "audio").await,
        "not_supported",
        None,
    );
    assert_error(
        &invite(&mut carol_ws, alice_bob, bob, "audio").await,
        "forbidden",
        None,
    );
    assert_error(
        &invite(&mut alice_ws, alice_bob, carol, "audio").await,
        "invalid_request",
        None,
    );
    assert_error(
        &invite(&mut alice_ws, alice_bob, alice, "audio").await,
        "invalid_request",
        None,
    );

    // Two simultaneous invitations towards Bob: exactly one rings.
    let invite_frame = |conversation: Uuid| json!({"type": "call:invite", "conversation_id": conversation, "target_user_id": bob, "call_type": "audio"});
    send(&mut alice_ws, invite_frame(alice_bob)).await;
    send(&mut carol_ws, invite_frame(carol_bob)).await;
    let alice_result = next_call_frame(&mut alice_ws).await;
    let carol_result = next_call_frame(&mut carol_ws).await;
    let outcomes = [alice_result["type"].clone(), carol_result["type"].clone()];
    assert!(outcomes.contains(&json!("call:ringing")), "{outcomes:?}");
    assert!(outcomes.contains(&json!("error")), "{outcomes:?}");
    let (winner_ws, winner_result, loser_result) = if alice_result["type"] == "call:ringing" {
        (&mut alice_ws, &alice_result, &carol_result)
    } else {
        (&mut carol_ws, &carol_result, &alice_result)
    };
    assert_error(loser_result, "busy", None);
    let call_id = winner_result["call"]["id"].clone();
    for tab in [&mut bob_tab1, &mut bob_tab2] {
        assert_eq!(
            next_call_frame(tab).await["type"],
            "call:invite",
            "every tab rings"
        );
    }

    // The caller cannot accept their own call.
    send(
        winner_ws,
        json!({"type": "call:accept", "call_id": call_id}),
    )
    .await;
    assert_error(
        &next_call_frame(winner_ws).await,
        "invalid_state",
        Some(&call_id),
    );

    // Both tabs accept at the same time: one wins, the other gets invalid_state.
    send(
        &mut bob_tab1,
        json!({"type": "call:accept", "call_id": call_id}),
    )
    .await;
    send(
        &mut bob_tab2,
        json!({"type": "call:accept", "call_id": call_id}),
    )
    .await;
    let mut frames = collect_call_frames(&mut bob_tab1, Duration::from_millis(700)).await;
    frames.extend(collect_call_frames(&mut bob_tab2, Duration::from_millis(100)).await);
    let accepted = frames
        .iter()
        .filter(|frame| frame["type"] == "call:accept")
        .count();
    let refused: Vec<_> = frames
        .iter()
        .filter(|frame| frame["type"] == "error")
        .collect();
    assert_eq!(refused.len(), 1, "{frames:?}");
    assert_error(refused[0], "invalid_state", Some(&call_id));
    assert_eq!(accepted, 2, "one acceptance event per tab: {frames:?}");
    assert_eq!(next_call_frame(winner_ws).await["type"], "call:accept");

    // While Bob is in a call, nobody can start another call involving him,
    // and the caller cannot start a second call in another conversation.
    let winner_is_alice = winner_result["call"]["caller_id"] == json!(alice);
    let (idle_ws, idle_conversation) = if winner_is_alice {
        (&mut carol_ws, carol_bob)
    } else {
        (&mut alice_ws, alice_bob)
    };
    assert_error(
        &invite(idle_ws, idle_conversation, bob, "video").await,
        "busy",
        None,
    );
    let (caller_ws, other) = if winner_is_alice {
        (&mut alice_ws, carol)
    } else {
        (&mut carol_ws, alice)
    };
    assert_error(
        &invite(caller_ws, alice_carol, other, "audio").await,
        "busy",
        None,
    );

    // Finished calls reject every further transition.
    send(
        &mut bob_tab1,
        json!({"type": "call:hangup", "call_id": call_id}),
    )
    .await;
    assert_eq!(next_call_frame(&mut bob_tab1).await["type"], "call:hangup");
    send(
        &mut bob_tab1,
        json!({"type": "call:hangup", "call_id": call_id}),
    )
    .await;
    assert_error(
        &next_call_frame(&mut bob_tab1).await,
        "invalid_state",
        Some(&call_id),
    );
    send(
        &mut bob_tab1,
        json!({"type": "call:reject", "call_id": call_id}),
    )
    .await;
    assert_error(
        &next_call_frame(&mut bob_tab1).await,
        "invalid_state",
        Some(&call_id),
    );
    send(
        &mut bob_tab1,
        json!({"type": "call:hangup", "call_id": call_id, "reason": "timeout"}),
    )
    .await;
    assert_error(
        &next_call_frame(&mut bob_tab1).await,
        "invalid_request",
        Some(&call_id),
    );

    // Drop the hang-up notification of whoever was the caller.
    collect_call_frames(&mut alice_ws, Duration::from_millis(300)).await;
    collect_call_frames(&mut carol_ws, Duration::from_millis(100)).await;

    // Oversized and malformed payloads never reach the peer.
    let ringing = invite(&mut alice_ws, alice_bob, bob, "audio").await;
    let new_call = ringing["call"]["id"].clone();
    send(
        &mut alice_ws,
        json!({"type": "webrtc:offer", "call_id": new_call, "sdp": "a".repeat(33 * 1024)}),
    )
    .await;
    assert_error(
        &next_call_frame(&mut alice_ws).await,
        "payload_too_large",
        Some(&new_call),
    );
    send(
        &mut alice_ws,
        json!({"type": "webrtc:offer", "call_id": new_call, "sdp": ""}),
    )
    .await;
    assert_error(
        &next_call_frame(&mut alice_ws).await,
        "invalid_request",
        Some(&new_call),
    );
    send(
        &mut alice_ws,
        json!({"type": "call:invite", "conversation_id": alice_bob}),
    )
    .await;
    assert_error(&next_call_frame(&mut alice_ws).await, "invalid_event", None);
    // The caller cancels while ringing.
    send(
        &mut alice_ws,
        json!({"type": "call:hangup", "call_id": new_call}),
    )
    .await;
    let cancelled = next_call_frame(&mut alice_ws).await;
    assert_eq!(cancelled["call"]["status"], "ended");
    assert_eq!(cancelled["call"]["end_reason"], "hangup");

    cleanup(&pool, &[alice, bob, carol]).await;
}

#[rstest]
#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL and migrations 001 through 004"]
/// An active call ends only when the participant's last socket is gone for the grace delay.
async fn ends_an_active_call_after_the_last_socket_disconnects() {
    let _serial = SERIAL.lock().await;
    let (database_url, pool) = test_database();
    let instance = start_instance(test_config(&database_url), pool.clone()).await;
    let (alice, alice_token) = create_user(&pool).await;
    let (bob, bob_token) = create_user(&pool).await;
    let conversation = direct_conversation(&instance.app, &alice_token, bob).await;
    let mut alice_ws = connect(&instance, &alice_token).await;
    let mut bob_tab1 = connect(&instance, &bob_token).await;
    let mut bob_tab2 = connect(&instance, &bob_token).await;

    let call_id = invite(&mut alice_ws, conversation, bob, "video").await["call"]["id"].clone();
    next_call_frame(&mut bob_tab1).await;
    next_call_frame(&mut bob_tab2).await;
    send(
        &mut bob_tab1,
        json!({"type": "call:accept", "call_id": call_id}),
    )
    .await;
    assert_eq!(next_call_frame(&mut alice_ws).await["type"], "call:accept");

    // Closing one tab is not leaving: another socket remains.
    bob_tab1.close(None).await.expect("close first tab");
    expect_no_call_frame(&mut alice_ws, TEST_DISCONNECT_GRACE * 3).await;

    bob_tab2.close(None).await.expect("close last tab");
    let ended = next_call_frame(&mut alice_ws).await;
    assert_eq!(ended["type"], "call:hangup");
    assert_eq!(ended["call"]["id"], call_id);
    assert_eq!(ended["call"]["end_reason"], "disconnected");
    expect_no_call_frame(&mut alice_ws, Duration::from_millis(500)).await;

    cleanup(&pool, &[alice, bob]).await;
}

#[rstest]
#[tokio::test]
#[ignore = "requires TEST_DATABASE_URL, TEST_REDIS_URL and migrations 001 through 004"]
/// Two instances linked by Redis: events cross once, without echo, and presence is shared.
async fn relays_calls_between_instances_through_redis_without_echo() {
    let _serial = SERIAL.lock().await;
    let (database_url, pool) = test_database();
    let redis_url = env::var("TEST_REDIS_URL").expect("set TEST_REDIS_URL");
    let config = || {
        test_config(&database_url)
            .with_redis_url(redis_url.clone())
            .expect("valid Redis URL")
    };
    let instance_a = start_instance(config(), pool.clone()).await;
    let instance_b = start_instance(config(), pool.clone()).await;
    for instance in [&instance_a, &instance_b] {
        timeout(Duration::from_secs(20), async {
            loop {
                let response = instance
                    .app
                    .clone()
                    .oneshot(
                        Request::builder()
                            .uri("/health/redis")
                            .body(Body::empty())
                            .expect("request"),
                    )
                    .await
                    .expect("Redis health");
                if response.status() == StatusCode::OK {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("Redis connections become healthy");
    }
    let (alice, alice_token) = create_user(&pool).await;
    let (bob, bob_token) = create_user(&pool).await;
    let conversation = direct_conversation(&instance_a.app, &alice_token, bob).await;
    let mut alice_ws = connect(&instance_a, &alice_token).await;
    let mut bob_ws = connect(&instance_b, &bob_token).await;

    let call_id = invite(&mut alice_ws, conversation, bob, "audio").await["call"]["id"].clone();
    let invitation = next_call_frame(&mut bob_ws).await;
    assert_eq!(invitation["type"], "call:invite");
    assert_eq!(invitation["call"]["id"], call_id);
    expect_no_call_frame(&mut bob_ws, Duration::from_millis(300)).await;
    expect_no_call_frame(&mut alice_ws, Duration::from_millis(100)).await;

    send(
        &mut bob_ws,
        json!({"type": "call:accept", "call_id": call_id}),
    )
    .await;
    assert_eq!(next_call_frame(&mut alice_ws).await["type"], "call:accept");
    assert_eq!(next_call_frame(&mut bob_ws).await["type"], "call:accept");
    send(
        &mut alice_ws,
        json!({"type": "webrtc:offer", "call_id": call_id, "sdp": "v=0 cross"}),
    )
    .await;
    let offer = next_call_frame(&mut bob_ws).await;
    assert_eq!(offer["type"], "webrtc:offer");
    assert_eq!(offer["sdp"], "v=0 cross");
    expect_no_call_frame(&mut bob_ws, Duration::from_millis(300)).await;
    expect_no_call_frame(&mut alice_ws, Duration::from_millis(100)).await;

    // Bob stays online for instance A while his socket lives on instance B.
    expect_no_call_frame(&mut alice_ws, TEST_DISCONNECT_GRACE * 3).await;
    bob_ws.close(None).await.expect("close Bob's socket");
    let ended = next_call_frame(&mut alice_ws).await;
    assert_eq!(ended["type"], "call:hangup");
    assert_eq!(ended["call"]["end_reason"], "disconnected");
    // Both sweepers saw the disconnection; only one transition is published.
    expect_no_call_frame(&mut alice_ws, Duration::from_millis(800)).await;

    cleanup(&pool, &[alice, bob]).await;
}
