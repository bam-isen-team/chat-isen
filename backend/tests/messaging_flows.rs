//! PostgreSQL-backed tests for Issue #11 conversation and message flows.
//!
//! Set `TEST_DATABASE_URL` to a dedicated database ending in `_test`, apply
//! every migration, then run `cargo test --test messaging_flows -- --ignored`.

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

/// Build the Axum app and connection pool using the dedicated test database.
fn test_app() -> (Router, Pool) {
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
        "refusing to run messaging integration tests unless database name ends in _test"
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

/// Build a JSON request carrying the supplied test user's bearer token.
fn json_request(method: &str, uri: &str, token: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("build JSON request")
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
#[ignore = "requires a dedicated TEST_DATABASE_URL and applied migrations"]
/// Checks direct-conversation reuse, chronological cursors, and membership privacy.
async fn direct_conversations_are_reused_and_history_is_private_and_paginated() {
    let (app, pool) = test_app();
    let (alice_id, alice_token) = create_user(&pool).await;
    let (bob_id, bob_token) = create_user(&pool).await;
    let (mallory_id, mallory_token) = create_user(&pool).await;

    let first = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/conversations/direct",
            &alice_token,
            json!({"user_id": bob_id}),
        ))
        .await
        .expect("direct conversation response");
    assert_eq!(first.status(), StatusCode::OK);
    let conversation_id = response_json(first).await["id"]
        .as_str()
        .expect("conversation id")
        .to_owned();

    let second = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/conversations/direct",
            &bob_token,
            json!({"user_id": alice_id}),
        ))
        .await
        .expect("reused direct conversation response");
    assert_eq!(second.status(), StatusCode::OK);
    assert_eq!(response_json(second).await["id"], conversation_id);

    for content in ["first", "second"] {
        let response = app
            .clone()
            .oneshot(json_request(
                "POST",
                &format!("/conversations/{conversation_id}/messages"),
                &alice_token,
                json!({"content": content}),
            ))
            .await
            .expect("send message response");
        assert_eq!(response.status(), StatusCode::CREATED);
    }

    let page = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/conversations/{conversation_id}/messages?limit=1"))
                .header(header::AUTHORIZATION, format!("Bearer {bob_token}"))
                .body(Body::empty())
                .expect("build history request"),
        )
        .await
        .expect("message history response");
    assert_eq!(page.status(), StatusCode::OK);
    let page = response_json(page).await;
    assert_eq!(page["messages"].as_array().unwrap().len(), 1);
    assert_eq!(page["messages"][0]["content"], "second");
    assert_eq!(page["has_more"], true);

    let before_created_at = page["next_before_created_at"]
        .as_str()
        .expect("next page timestamp")
        .replace('+', "%2B");
    let before_id = page["next_before_id"]
        .as_str()
        .expect("next page message id");
    let previous_page = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/conversations/{conversation_id}/messages?limit=1&before_created_at={before_created_at}&before_id={before_id}"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {bob_token}"))
                .body(Body::empty())
                .expect("build next history request"),
        )
        .await
        .expect("next message history response");
    assert_eq!(previous_page.status(), StatusCode::OK);
    let previous_page = response_json(previous_page).await;
    assert_eq!(previous_page["messages"][0]["content"], "first");
    assert_eq!(previous_page["has_more"], false);

    let denied = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/conversations/{conversation_id}/messages"))
                .header(header::AUTHORIZATION, format!("Bearer {mallory_token}"))
                .body(Body::empty())
                .expect("build unauthorized history request"),
        )
        .await
        .expect("unauthorized history response");
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);

    let denied_metadata = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/conversations/{conversation_id}"))
                .header(header::AUTHORIZATION, format!("Bearer {mallory_token}"))
                .body(Body::empty())
                .expect("build unauthorized metadata request"),
        )
        .await
        .expect("unauthorized metadata response");
    assert_eq!(denied_metadata.status(), StatusCode::FORBIDDEN);

    let denied_send = app
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/conversations/{conversation_id}/messages"),
            &mallory_token,
            json!({"content": "unauthorized"}),
        ))
        .await
        .expect("unauthorized send response");
    assert_eq!(denied_send.status(), StatusCode::FORBIDDEN);

    cleanup(&pool, &[alice_id, bob_id, mallory_id]).await;
}

#[tokio::test]
#[ignore = "requires a dedicated TEST_DATABASE_URL and applied migrations"]
/// Checks optional group names and admin-only participant and name management.
async fn only_group_admins_can_manage_participants_or_rename_groups() {
    let (app, pool) = test_app();
    let (alice_id, alice_token) = create_user(&pool).await;
    let (bob_id, bob_token) = create_user(&pool).await;
    let (carol_id, carol_token) = create_user(&pool).await;

    let response = app
        .clone()
        .oneshot(json_request(
            "POST",
            "/conversations/groups",
            &alice_token,
            json!({"name": null, "participant_ids": [bob_id]}),
        ))
        .await
        .expect("group creation response");
    assert_eq!(response.status(), StatusCode::CREATED);
    let group = response_json(response).await;
    assert_eq!(group["name"], Value::Null);
    let conversation_id = group["id"].as_str().expect("group id").to_owned();

    let forbidden_add = app
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/conversations/{conversation_id}/participants"),
            &bob_token,
            json!({"user_id": carol_id}),
        ))
        .await
        .expect("non-admin participant add response");
    assert_eq!(forbidden_add.status(), StatusCode::FORBIDDEN);

    let forbid_last_admin_removal = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!(
                    "/conversations/{conversation_id}/participants/{alice_id}"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {alice_token}"))
                .body(Body::empty())
                .expect("build last admin removal request"),
        )
        .await
        .expect("last admin removal response");
    assert_eq!(forbid_last_admin_removal.status(), StatusCode::BAD_REQUEST);

    let added = app
        .clone()
        .oneshot(json_request(
            "POST",
            &format!("/conversations/{conversation_id}/participants"),
            &alice_token,
            json!({"user_id": carol_id}),
        ))
        .await
        .expect("admin participant add response");
    assert_eq!(added.status(), StatusCode::NO_CONTENT);

    let renamed = app
        .clone()
        .oneshot(json_request(
            "PATCH",
            &format!("/conversations/{conversation_id}"),
            &alice_token,
            json!({"name": "team"}),
        ))
        .await
        .expect("admin rename response");
    assert_eq!(renamed.status(), StatusCode::NO_CONTENT);

    let forbidden_rename = app
        .clone()
        .oneshot(json_request(
            "PATCH",
            &format!("/conversations/{conversation_id}"),
            &bob_token,
            json!({"name": "not allowed"}),
        ))
        .await
        .expect("non-admin rename response");
    assert_eq!(forbidden_rename.status(), StatusCode::FORBIDDEN);

    let removed = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!(
                    "/conversations/{conversation_id}/participants/{carol_id}"
                ))
                .header(header::AUTHORIZATION, format!("Bearer {alice_token}"))
                .body(Body::empty())
                .expect("build remove participant request"),
        )
        .await
        .expect("admin participant remove response");
    assert_eq!(removed.status(), StatusCode::NO_CONTENT);

    let denied_history = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/conversations/{conversation_id}/messages"))
                .header(header::AUTHORIZATION, format!("Bearer {carol_token}"))
                .body(Body::empty())
                .expect("build removed participant history request"),
        )
        .await
        .expect("removed participant history response");
    assert_eq!(denied_history.status(), StatusCode::FORBIDDEN);

    cleanup(&pool, &[alice_id, bob_id, carol_id]).await;
}
