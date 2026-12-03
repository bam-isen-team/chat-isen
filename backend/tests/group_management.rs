//! Integration coverage for group deletion, leaving, and role management.
//!
//! Database-backed cases require a dedicated `_test` database with migrations applied.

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

/// Build an authenticated app with a dedicated integration database.
fn test_app() -> (Router, Pool) {
    dotenvy::dotenv().ok();
    let database_url = env::var("TEST_DATABASE_URL")
        .expect("set TEST_DATABASE_URL to a dedicated PostgreSQL test database");
    let pg_config: tokio_postgres::Config = database_url.parse().expect("valid test database URL");
    assert!(
        pg_config
            .get_dbname()
            .unwrap_or_default()
            .ends_with("_test")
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

/// Insert a temporary account and mint its access token.
async fn create_user(pool: &Pool) -> (Uuid, String) {
    let suffix = Uuid::new_v4().simple().to_string();
    let username = format!("t{}", &suffix[..31]);
    let email = format!("{username}@example.test");
    let password_hash = hash_password("integration test password").expect("hash password");
    let client = pool.get().await.expect("database connection");
    let row = client.query_one(
        "INSERT INTO users (username, email, password_hash, display_name) VALUES ($1, $2, $3, $1) RETURNING id",
        &[&username, &email, &password_hash],
    ).await.expect("insert test user");
    let id: Uuid = row.get("id");
    let token = mint_access_token(TEST_JWT_SECRET, &id.to_string(), 0).expect("mint access token");
    (id, token)
}

/// Build an authenticated JSON request, or an unauthenticated one when token is absent.
fn request(method: &str, uri: &str, token: Option<&str>, body: Value) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    builder
        .body(Body::from(body.to_string()))
        .expect("build request")
}

/// Decode a JSON response body.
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

/// Create a group and return its UUID.
async fn create_group(app: &Router, token: &str, participant_ids: &[Uuid]) -> Uuid {
    let response = app
        .clone()
        .oneshot(request(
            "POST",
            "/conversations/groups",
            Some(token),
            json!({
                "name": "Integration group", "participant_ids": participant_ids
            }),
        ))
        .await
        .expect("create group");
    assert_eq!(response.status(), StatusCode::CREATED);
    Uuid::parse_str(response_json(response).await["id"].as_str().unwrap()).unwrap()
}

/// Remove test-created conversations and users.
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
#[ignore = "requires TEST_DATABASE_URL and applied migrations"]
/// Check authentication, group administration, leaving, and role invariants.
async fn group_routes_enforce_membership_and_admin_rules() {
    let (app, pool) = test_app();
    let (alice_id, alice) = create_user(&pool).await;
    let (bob_id, bob) = create_user(&pool).await;
    let (carol_id, carol) = create_user(&pool).await;
    let users = [alice_id, bob_id, carol_id];

    let unauthenticated = app
        .clone()
        .oneshot(request(
            "DELETE",
            "/conversations/00000000-0000-0000-0000-000000000001",
            None,
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        response_json(unauthenticated).await["error"],
        "unauthorized"
    );

    let direct = app
        .clone()
        .oneshot(request(
            "POST",
            "/conversations/direct",
            Some(&alice),
            json!({"user_id": bob_id}),
        ))
        .await
        .unwrap();
    assert_eq!(direct.status(), StatusCode::OK);
    let private_id = response_json(direct).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let private_delete = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/conversations/{private_id}"),
            Some(&alice),
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(private_delete.status(), StatusCode::BAD_REQUEST);

    let group = create_group(&app, &alice, &[bob_id, carol_id]).await;
    let forbidden_delete = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/conversations/{group}"),
            Some(&bob),
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(forbidden_delete.status(), StatusCode::FORBIDDEN);

    let last_admin_leave = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/conversations/{group}/leave"),
            Some(&alice),
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(last_admin_leave.status(), StatusCode::BAD_REQUEST);
    assert!(
        response_json(last_admin_leave).await["error"]
            .as_str()
            .unwrap()
            .contains("promote")
    );

    let last_admin_demote = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/conversations/{group}/participants/{alice_id}"),
            Some(&alice),
            json!({"role":"member"}),
        ))
        .await
        .unwrap();
    assert_eq!(last_admin_demote.status(), StatusCode::BAD_REQUEST);

    let promote = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/conversations/{group}/participants/{bob_id}"),
            Some(&alice),
            json!({"role":"admin"}),
        ))
        .await
        .unwrap();
    assert_eq!(promote.status(), StatusCode::NO_CONTENT);
    let missing_user_id = Uuid::new_v4();
    let nonmember_target = app
        .clone()
        .oneshot(request(
            "PATCH",
            &format!("/conversations/{group}/participants/{missing_user_id}"),
            Some(&alice),
            json!({"role":"admin"}),
        ))
        .await
        .unwrap();
    assert_eq!(nonmember_target.status(), StatusCode::FORBIDDEN);

    let member_leave = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/conversations/{group}/leave"),
            Some(&carol),
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(member_leave.status(), StatusCode::NO_CONTENT);
    let alice_leave = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/conversations/{group}/leave"),
            Some(&alice),
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(alice_leave.status(), StatusCode::NO_CONTENT);
    let remaining_admin_leave = app
        .clone()
        .oneshot(request(
            "POST",
            &format!("/conversations/{group}/leave"),
            Some(&bob),
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(remaining_admin_leave.status(), StatusCode::NO_CONTENT);
    let missing_group = app
        .clone()
        .oneshot(request(
            "GET",
            &format!("/conversations/{group}"),
            Some(&bob),
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(missing_group.status(), StatusCode::FORBIDDEN);

    let deletable_group = create_group(&app, &alice, &[bob_id]).await;
    let member_delete = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/conversations/{deletable_group}"),
            Some(&bob),
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(member_delete.status(), StatusCode::FORBIDDEN);
    let delete = app
        .clone()
        .oneshot(request(
            "DELETE",
            &format!("/conversations/{deletable_group}"),
            Some(&alice),
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(delete.status(), StatusCode::NO_CONTENT);

    cleanup(&pool, &users).await;
}
