//! Integration coverage for public user search and conversation participants.
//!
//! Database-backed tests require `TEST_DATABASE_URL` to point to a dedicated
//! database ending in `_test` with every migration applied.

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
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::{env, sync::Arc};
use tower::ServiceExt;
use uuid::Uuid;

const TEST_JWT_SECRET: &str = "Y2hhdC1pc2VuLXRlc3Qtc2VjcmV0";

/// Build the application and pool for an isolated integration database.
fn test_app() -> (Router, Pool) {
    dotenvy::dotenv().ok();
    let database_url = env::var("TEST_DATABASE_URL")
        .expect("set TEST_DATABASE_URL to a dedicated PostgreSQL test database");
    let pg_config: tokio_postgres::Config = database_url.parse().expect("valid test database URL");
    assert!(
        pg_config
            .get_dbname()
            .unwrap_or_default()
            .ends_with("_test"),
        "refusing non-test database"
    );
    let pool = Pool::builder(Manager::new(pg_config, tokio_postgres::NoTls))
        .max_size(4)
        .build()
        .expect("build test pool");
    let config = Config::new(
        database_url,
        TEST_JWT_SECRET.to_owned(),
        "127.0.0.1:0".parse().unwrap(),
    );
    (
        build_router(AppState::new(pool.clone(), Arc::new(config))),
        pool,
    )
}

/// Insert a temporary test user and mint an access token for it.
async fn create_user(pool: &Pool, display_name: &str) -> (Uuid, String, String) {
    let suffix = Uuid::new_v4().simple().to_string();
    let username = format!("t{}", &suffix[..31]);
    let email = format!("{username}@example.test");
    let password_hash = hash_password("integration test password").expect("hash password");
    let client = pool.get().await.expect("database connection");
    let row = client.query_one(
        "INSERT INTO users (username, email, password_hash, display_name) VALUES ($1, $2, $3, $4) RETURNING id",
        &[&username, &email, &password_hash, &display_name],
    ).await.expect("insert test user");
    let user_id: Uuid = row.get("id");
    let token = mint_access_token(TEST_JWT_SECRET, &user_id.to_string(), 0).expect("mint token");
    (user_id, token, username)
}

/// Build an authenticated JSON request.
fn request(method: &str, uri: &str, token: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("build request")
}

/// Decode a JSON HTTP response body.
async fn response_json(response: axum::response::Response) -> Value {
    serde_json::from_slice(
        &response
            .into_body()
            .collect()
            .await
            .expect("read response")
            .to_bytes(),
    )
    .expect("parse response JSON")
}

/// Delete test conversations and users created by an integration test.
async fn cleanup(pool: &Pool, user_ids: &[Uuid]) {
    let client = pool.get().await.expect("database connection");
    for id in user_ids {
        client
            .execute("DELETE FROM conversations WHERE created_by = $1", &[id])
            .await
            .expect("delete test conversations");
        client
            .execute("DELETE FROM users WHERE id = $1", &[id])
            .await
            .expect("delete test user");
    }
}

#[tokio::test]
/// Reject user search when no bearer token is supplied.
async fn user_search_requires_authentication() {
    let pg_config = "host=127.0.0.1 port=1 user=test dbname=chatisen_test"
        .parse()
        .expect("valid test config");
    let pool = Pool::builder(Manager::new(pg_config, tokio_postgres::NoTls))
        .build()
        .expect("build lazy test pool");
    let config = Config::new(
        "postgres://test:test@127.0.0.1:1/chatisen_test".to_owned(),
        TEST_JWT_SECRET.to_owned(),
        "127.0.0.1:0".parse().unwrap(),
    );
    let app = build_router(AppState::new(pool, Arc::new(config)));
    let response = app
        .oneshot(
            Request::builder()
                .uri("/users/search?q=abc")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(response_json(response).await["error"], "unauthorized");
}

#[tokio::test]
#[ignore = "requires a dedicated TEST_DATABASE_URL and applied migrations"]
/// Search matches names case-insensitively, excludes self, and omits email.
async fn user_search_returns_public_matches_and_excludes_self() {
    let (app, pool) = test_app();
    let (alice_id, alice_token, alice_username) = create_user(&pool, "Alice Search Fixture").await;
    let (bob_id, _, bob_username) = create_user(&pool, "Unique Search Display").await;

    let self_result = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/users/search?q={alice_username}"),
            &alice_token,
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(self_result.status(), StatusCode::OK);
    assert_eq!(
        response_json(self_result).await.as_array().unwrap().len(),
        0
    );

    let search = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/users/search?q={}", &bob_username[..8].to_uppercase()),
            &alice_token,
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(search.status(), StatusCode::OK);
    let results = response_json(search).await;
    assert_eq!(results.as_array().unwrap().len(), 1);
    assert_eq!(results[0]["id"], bob_id.to_string());
    assert_eq!(results[0]["display_name"], "Unique Search Display");
    assert!(results[0].get("email").is_none());

    let display_search = app
        .clone()
        .oneshot(request(
            "GET",
            "/users/search?q=unique%20search&limit=1",
            &alice_token,
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(display_search.status(), StatusCode::OK);
    let display_results = response_json(display_search).await;
    assert_eq!(display_results[0]["id"], bob_id.to_string());
    assert!(display_results[0].get("email").is_none());

    cleanup(&pool, &[alice_id, bob_id]).await;
}

#[tokio::test]
#[ignore = "requires a dedicated TEST_DATABASE_URL and applied migrations"]
/// Profile updates are authenticated, validated, and returned with public account fields.
async fn authenticated_user_can_update_their_display_name() {
    let (app, pool) = test_app();
    let (user_id, token, username) = create_user(&pool, "Before Update").await;

    let invalid = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/auth/me",
            &token,
            json!({"display_name": "   "}),
        ))
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);

    let updated = app
        .clone()
        .oneshot(request(
            "PATCH",
            "/auth/me",
            &token,
            json!({"display_name": "  Updated Name  "}),
        ))
        .await
        .unwrap();
    assert_eq!(updated.status(), StatusCode::OK);
    let profile = response_json(updated).await;
    assert_eq!(profile["display_name"], "Updated Name");
    assert_eq!(profile["username"], username);
    assert_eq!(profile["email"], format!("{username}@example.test"));

    let current = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/auth/me")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(current.status(), StatusCode::OK);
    assert_eq!(response_json(current).await["display_name"], "Updated Name");

    cleanup(&pool, &[user_id]).await;
}

#[tokio::test]
#[ignore = "requires a dedicated TEST_DATABASE_URL and applied migrations"]
/// Conversation creation and listing include all public participant profiles.
async fn conversations_include_correct_participants() {
    let (app, pool) = test_app();
    let (alice_id, alice_token, alice_username) = create_user(&pool, "Alice Display").await;
    let (bob_id, _, bob_username) = create_user(&pool, "Bob Display").await;

    let created = app
        .clone()
        .oneshot(request(
            "POST",
            "/conversations/direct",
            &alice_token,
            json!({"user_id": bob_id}),
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::OK);
    let direct = response_json(created).await;
    let participants = direct["participants"]
        .as_array()
        .expect("participants array");
    assert_eq!(participants.len(), 2);
    let alice = participants
        .iter()
        .find(|p| p["user_id"] == alice_id.to_string())
        .unwrap();
    assert_eq!(alice["username"], alice_username);
    assert_eq!(alice["display_name"], "Alice Display");
    assert_eq!(alice["role"], "member");
    let bob = participants
        .iter()
        .find(|p| p["user_id"] == bob_id.to_string())
        .unwrap();
    assert_eq!(bob["username"], bob_username);
    assert_eq!(bob["display_name"], "Bob Display");
    assert_eq!(bob["role"], "member");

    let list = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/conversations")
                .header(header::AUTHORIZATION, format!("Bearer {alice_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list.status(), StatusCode::OK);
    assert_eq!(
        response_json(list).await[0]["participants"],
        direct["participants"]
    );

    let conversation_id = direct["id"].as_str().expect("conversation id");
    let detail = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/conversations/{conversation_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {alice_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(detail.status(), StatusCode::OK);
    assert_eq!(
        response_json(detail).await["participants"],
        direct["participants"]
    );

    cleanup(&pool, &[alice_id, bob_id]).await;
}
