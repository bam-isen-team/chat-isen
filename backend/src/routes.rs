use axum::{
    Router,
    extract::State,
    http::{Method, StatusCode, header},
    middleware,
    routing::{get, post},
};
use tower_http::cors::CorsLayer;
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi};
use utoipa_swagger_ui::SwaggerUi;

use crate::auth::rate_limit::{AuthRateLimiter, limit_auth_requests};
use crate::state::AppState;

/// OpenAPI description of the HTTP API.
#[derive(OpenApi)]
#[openapi(
    info(
        title = "Chat Isen API",
        version = "0.1.0",
        description = "HTTP API and WebSocket gateway for authentication, conversations, and real-time messaging."
    ),
    paths(
        health,
        redis_health,
        crate::auth::handlers::register,
        crate::auth::handlers::login,
        crate::auth::handlers::refresh,
        crate::auth::handlers::logout,
        crate::auth::handlers::me,
        crate::auth::handlers::update_me,
        crate::users::search_users,
        crate::messaging::handlers::create_direct_conversation,
        crate::messaging::handlers::create_group_conversation,
        crate::messaging::handlers::list_conversations,
        crate::messaging::handlers::get_conversation,
        crate::messaging::handlers::list_messages,
        crate::messaging::handlers::list_messages_since,
        crate::messaging::handlers::send_message,
        crate::messaging::handlers::add_participant,
        crate::messaging::handlers::remove_participant,
        crate::messaging::handlers::rename_group,
        crate::messaging::handlers::delete_group,
        crate::messaging::handlers::leave_group,
        crate::messaging::handlers::change_participant_role,
        crate::calls::handlers::list_conversation_calls,
        crate::calls::handlers::get_ice_servers,
        crate::websocket::create_ws_ticket
    ),
    components(
        schemas(
            crate::auth::handlers::RegisterRequest,
            crate::auth::handlers::LoginRequest,
            crate::auth::handlers::AuthResponse,
            crate::auth::handlers::UserResponse,
            crate::auth::handlers::UpdateProfileRequest,
            crate::error::ErrorResponse,
            crate::messaging::handlers::CreateDirectRequest,
            crate::messaging::handlers::CreateGroupRequest,
            crate::messaging::handlers::ConversationResponse,
            crate::messaging::handlers::ConversationParticipantResponse,
            crate::users::UserSearchResult,
            crate::messaging::handlers::MessageResponse,
            crate::messaging::handlers::SendMessageRequest,
            crate::messaging::handlers::AddParticipantRequest,
            crate::messaging::handlers::RenameGroupRequest,
            crate::messaging::handlers::ChangeParticipantRoleRequest,
            crate::messaging::handlers::MemberRole,
            crate::messaging::handlers::MessagesPage,
            crate::messaging::handlers::MessagesSincePage,
            crate::calls::model::CallResponse,
            crate::calls::model::CallType,
            crate::calls::model::CallStatus,
            crate::calls::model::EndReason,
            crate::calls::handlers::CallsPage,
            crate::calls::turn::IceServer,
            crate::calls::turn::IceServersResponse,
            crate::websocket::WsTicketResponse
        )
    ),
    modifiers(&BearerAuth)
)]
/// Generated OpenAPI document served by Swagger UI and the JSON endpoint.
pub struct ApiDoc;

/// Register the Bearer JWT scheme used by the current-user endpoint.
struct BearerAuth;

impl Modify for BearerAuth {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        openapi
            .components
            .get_or_insert_with(Default::default)
            .add_security_scheme(
                "BearerAuth",
                SecurityScheme::Http(
                    HttpBuilder::new()
                        .scheme(HttpAuthScheme::Bearer)
                        .bearer_format("JWT")
                        .build(),
                ),
            );
    }
}

/// Build the HTTP router and apply shared state and authentication policies.
///
/// Messaging handlers validate the current token version and conversation
/// membership themselves. CORS origins come from runtime configuration; the
/// allowed methods and headers are limited to those currently used by the API.
pub fn build_router(state: AppState) -> Router {
    let allowed_origins = state.config.cors_allowed_origins.clone();
    let metrics = state.metrics.clone();
    // Only password/refresh operations consume these quotas; GET /auth/me is
    // authenticated but does not use the request-rate buckets.
    let limited_auth_routes = Router::new()
        .route("/auth/register", post(crate::auth::handlers::register))
        .route("/auth/login", post(crate::auth::handlers::login))
        .route("/auth/refresh", post(crate::auth::handlers::refresh))
        .layer(middleware::from_fn_with_state(
            AuthRateLimiter::default(),
            limit_auth_requests,
        ));

    let current_user_route = Router::new()
        .route(
            "/auth/me",
            get(crate::auth::handlers::me).patch(crate::auth::handlers::update_me),
        )
        .route("/auth/ws-ticket", post(crate::websocket::create_ws_ticket));
    let user_routes = Router::new().route("/users/search", get(crate::users::search_users));
    let logout_route = Router::new().route("/auth/logout", post(crate::auth::handlers::logout));
    // Keep messaging endpoints together; each handler owns its membership and
    // role checks so those policies stay close to the database operations.
    let messaging_routes = Router::new()
        .route(
            "/conversations/direct",
            post(crate::messaging::handlers::create_direct_conversation),
        )
        .route(
            "/conversations/groups",
            post(crate::messaging::handlers::create_group_conversation),
        )
        .route(
            "/conversations",
            get(crate::messaging::handlers::list_conversations),
        )
        .route(
            "/conversations/{conversation_id}/messages",
            get(crate::messaging::handlers::list_messages)
                .post(crate::messaging::handlers::send_message),
        )
        .route(
            "/conversations/{conversation_id}/messages/since",
            get(crate::messaging::handlers::list_messages_since),
        )
        .route(
            "/conversations/{conversation_id}/participants",
            post(crate::messaging::handlers::add_participant),
        )
        .route(
            "/conversations/{conversation_id}/participants/{user_id}",
            axum::routing::delete(crate::messaging::handlers::remove_participant)
                .patch(crate::messaging::handlers::change_participant_role),
        )
        .route(
            "/conversations/{conversation_id}/leave",
            post(crate::messaging::handlers::leave_group),
        )
        .route(
            "/conversations/{conversation_id}/calls",
            get(crate::calls::handlers::list_conversation_calls),
        )
        .route(
            "/calls/{call_id}/ice-servers",
            get(crate::calls::handlers::get_ice_servers),
        )
        .route(
            "/conversations/{conversation_id}",
            get(crate::messaging::handlers::get_conversation)
                .patch(crate::messaging::handlers::rename_group)
                .delete(crate::messaging::handlers::delete_group),
        );

    Router::new()
        .route("/health", get(health))
        .route("/health/redis", get(redis_health))
        .route("/ws", get(crate::websocket::websocket_upgrade))
        .merge(limited_auth_routes)
        .merge(current_user_route)
        .merge(user_routes)
        .merge(logout_route)
        .merge(messaging_routes)
        .merge(SwaggerUi::new("/docs").url("/api-docs/openapi.json", ApiDoc::openapi()))
        .with_state(state)
        .layer(middleware::from_fn_with_state(
            metrics,
            crate::metrics::track_http_request,
        ))
        .layer(
            CorsLayer::new()
                .allow_origin(allowed_origins)
                .allow_credentials(true)
                .allow_methods([Method::GET, Method::POST, Method::PATCH, Method::DELETE])
                .allow_headers([header::CONTENT_TYPE, header::AUTHORIZATION]),
        )
}

/// Build the loopback-only Prometheus router, separate from the public API.
pub fn build_metrics_router(state: AppState) -> Router {
    Router::new()
        .route("/metrics", get(crate::metrics::scrape_metrics))
        .with_state(state)
}

/// Check that PostgreSQL is reachable and can execute a simple query.
#[utoipa::path(
    get,
    path = "/health",
    tag = "System",
    responses(
        (status = 200, description = "Database is reachable"),
        (status = 503, description = "Database is unavailable")
    )
)]
async fn health(State(state): State<AppState>) -> StatusCode {
    // Check a connection out of the pool: failure means the db is
    // unreachable (stopped, network issue, pool timed out).
    let Ok(client) = state.pool.get().await else {
        return StatusCode::SERVICE_UNAVAILABLE;
    };

    // Actually talk to the database; anything but success means unhealthy.
    let Ok(_) = client.query_one("SELECT 1", &[]).await else {
        return StatusCode::SERVICE_UNAVAILABLE;
    };

    StatusCode::OK
}

/// Report whether the optional Redis connection is currently available.
#[utoipa::path(
    get,
    path = "/health/redis",
    tag = "System",
    responses(
        (status = 200, description = "Redis is connected"),
        (status = 503, description = "Redis is disabled, connecting, or unavailable")
    )
)]
async fn redis_health(State(state): State<AppState>) -> StatusCode {
    if state.redis.is_available() {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    }
}

#[cfg(test)]
mod tests {
    use super::{ApiDoc, build_metrics_router, build_router};
    use crate::{config::Config, state::AppState};
    use axum::{
        Router,
        body::Body,
        http::{Request, StatusCode, header},
    };
    use deadpool_postgres::{Manager, Pool};
    use http_body_util::BodyExt;
    use rstest::rstest;
    use serde_json::json;
    use std::sync::Arc;
    use tower::ServiceExt;
    use utoipa::OpenApi;

    /// Build the router with a lazy, deliberately unreachable database pool.
    fn test_state() -> AppState {
        let pg_config = "host=127.0.0.1 port=1 user=test dbname=chatisen_test"
            .parse()
            .expect("valid test database config");
        let pool = Pool::builder(Manager::new(pg_config, tokio_postgres::NoTls))
            .build()
            .expect("build lazy test database pool");
        let config = Config::new(
            "postgres://test:test@127.0.0.1:1/chatisen_test".to_owned(),
            "Y2hhdC1pc2VuLXRlc3Qtc2VjcmV0".to_owned(),
            "127.0.0.1:0".parse().expect("valid test bind address"),
        );

        AppState::new(pool, Arc::new(config))
    }

    fn test_router() -> Router {
        build_router(test_state())
    }

    /// Ensure registration is rate limited while the idempotent logout route is not.
    #[rstest]
    #[tokio::test]
    async fn register_is_throttled_and_logout_is_not() {
        let app = test_router();

        for _ in 0..5 {
            let request = Request::builder()
                .method("POST")
                .uri("/auth/register")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "username": "a",
                        "email": "a@example.test",
                        "password": "correct horse battery staple"
                    })
                    .to_string(),
                ))
                .expect("build invalid registration request");
            let response = app.clone().oneshot(request).await.expect("router response");
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        }

        let limited = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/auth/register")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "username": "a",
                            "email": "a@example.test",
                            "password": "correct horse battery staple"
                        })
                        .to_string(),
                    ))
                    .expect("build throttled registration request"),
            )
            .await
            .expect("router response");
        assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(limited.headers()[header::RETRY_AFTER], "60");

        for _ in 0..11 {
            let logout = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/auth/logout")
                        .body(Body::empty())
                        .expect("build logout request"),
                )
                .await
                .expect("router response");
            assert_eq!(logout.status(), StatusCode::NO_CONTENT);
        }
    }

    #[rstest]
    #[tokio::test]
    async fn redis_health_is_unavailable_when_redis_is_not_configured() {
        let response = test_router()
            .oneshot(
                Request::builder()
                    .uri("/health/redis")
                    .body(Body::empty())
                    .expect("build Redis health request"),
            )
            .await
            .expect("Redis health response");

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[rstest]
    fn redis_health_route_is_documented_in_openapi() {
        let openapi = ApiDoc::openapi();

        assert!(openapi.paths.paths.contains_key("/health/redis"));
    }

    #[rstest]
    #[case("/conversations/{conversation_id}/calls")]
    #[case("/calls/{call_id}/ice-servers")]
    fn call_routes_are_documented_in_openapi(#[case] path: &str) {
        let openapi = ApiDoc::openapi();

        assert!(openapi.paths.paths.contains_key(path));
    }

    #[rstest]
    #[case("/conversations/00000000-0000-0000-0000-000000000001/calls")]
    #[case("/calls/00000000-0000-0000-0000-000000000001/ice-servers")]
    #[tokio::test]
    async fn call_routes_require_an_access_token(#[case] uri: &str) {
        let response = test_router()
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .body(Body::empty())
                    .expect("build call request"),
            )
            .await
            .expect("call route response");

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn profile_update_requires_an_access_token() {
        let response = test_router()
            .oneshot(
                Request::builder()
                    .method(axum::http::Method::PATCH)
                    .uri("/auth/me")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"display_name":"Updated"}"#))
                    .expect("build profile update request"),
            )
            .await
            .expect("profile update response");

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn metrics_endpoint_uses_prometheus_format_and_is_not_on_the_api_router() {
        let state = test_state();
        let api = build_router(state.clone());
        let metrics = build_metrics_router(state);
        let health = api
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .expect("build health request"),
            )
            .await
            .expect("health response");
        assert_eq!(health.status(), StatusCode::SERVICE_UNAVAILABLE);

        let public_metrics = api
            .oneshot(
                Request::builder()
                    .uri("/metrics")
                    .body(Body::empty())
                    .expect("build public metrics request"),
            )
            .await
            .expect("public metrics response");
        assert_eq!(public_metrics.status(), StatusCode::NOT_FOUND);

        let response = metrics
            .oneshot(
                Request::builder()
                    .uri("/metrics")
                    .body(Body::empty())
                    .expect("build private metrics request"),
            )
            .await
            .expect("private metrics response");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "text/plain; version=0.0.4; charset=utf-8"
        );
        let body = response
            .into_body()
            .collect()
            .await
            .expect("read metrics body")
            .to_bytes();
        let exposition = String::from_utf8(body.to_vec()).expect("metrics are UTF-8");
        assert!(exposition.contains("# TYPE http_requests_total counter"));
        assert!(
            exposition
                .contains("http_requests_total{method=\"GET\",route=\"/health\",status=\"503\"} 1")
        );
        assert!(exposition.contains("db_pool_connections{state=\"max\"}"));
    }
}
