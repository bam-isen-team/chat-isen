//! Prometheus metrics for application workflows and the private scrape endpoint.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    body::Body,
    extract::{MatchedPath, State},
    http::{Request, StatusCode, header},
    middleware::Next,
    response::Response,
};
use deadpool_postgres::Pool;
use prometheus::{
    Encoder, HistogramOpts, HistogramVec, IntCounter, IntCounterVec, IntGauge, IntGaugeVec, Opts,
    Registry, TextEncoder,
};

use crate::state::AppState;

const HTTP_DURATION_BUCKETS: &[f64] = &[
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];
const DB_DURATION_BUCKETS: &[f64] = &[0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5];

/// Process-local registry and strongly typed instruments.
#[derive(Clone)]
pub(crate) struct AppMetrics {
    registry: Registry,
    http_requests: IntCounterVec,
    http_duration: HistogramVec,
    ws_active_connections: IntGauge,
    ws_events: IntCounterVec,
    chat_messages_sent: IntCounter,
    auth_attempts: IntCounterVec,
    rtc_calls: IntCounterVec,
    db_pool_connections: IntGaugeVec,
    db_query_duration: HistogramVec,
}

impl AppMetrics {
    /// Create and register the finite set of application metrics.
    pub(crate) fn new() -> Self {
        let registry = Registry::new();
        let http_requests = IntCounterVec::new(
            Opts::new(
                "http_requests_total",
                "HTTP requests served by method, matched route template and status code.",
            ),
            &["method", "route", "status"],
        )
        .expect("valid HTTP request metric");
        let http_duration = HistogramVec::new(
            HistogramOpts::new(
                "http_request_duration_seconds",
                "HTTP request duration by method, matched route template and status code.",
            )
            .buckets(HTTP_DURATION_BUCKETS.to_vec()),
            &["method", "route", "status"],
        )
        .expect("valid HTTP duration metric");
        let ws_active_connections = IntGauge::new(
            "ws_active_connections",
            "Number of authenticated WebSocket connections currently active.",
        )
        .expect("valid WebSocket connection metric");
        let ws_events = IntCounterVec::new(
            Opts::new(
                "ws_events_total",
                "Authenticated WebSocket commands received by bounded event type.",
            ),
            &["event"],
        )
        .expect("valid WebSocket event metric");
        let chat_messages_sent = IntCounter::new(
            "chat_messages_sent_total",
            "New chat messages successfully persisted.",
        )
        .expect("valid sent-message metric");
        let auth_attempts = IntCounterVec::new(
            Opts::new(
                "auth_attempts_total",
                "Authentication flow attempts by flow and outcome.",
            ),
            &["flow", "outcome"],
        )
        .expect("valid authentication metric");
        let rtc_calls = IntCounterVec::new(
            Opts::new(
                "rtc_calls_total",
                "Committed WebRTC call lifecycle transitions by media type and status.",
            ),
            &["call_type", "status"],
        )
        .expect("valid WebRTC call metric");
        let db_pool_connections = IntGaugeVec::new(
            Opts::new(
                "db_pool_connections",
                "PostgreSQL connection pool status values.",
            ),
            &["state"],
        )
        .expect("valid database pool metric");
        let db_query_duration = HistogramVec::new(
            HistogramOpts::new(
                "db_query_duration_seconds",
                "Duration of selected database operations, without query or user labels.",
            )
            .buckets(DB_DURATION_BUCKETS.to_vec()),
            &["operation"],
        )
        .expect("valid database query metric");

        for collector in [
            Box::new(http_requests.clone()) as Box<dyn prometheus::core::Collector>,
            Box::new(http_duration.clone()),
            Box::new(ws_active_connections.clone()),
            Box::new(ws_events.clone()),
            Box::new(chat_messages_sent.clone()),
            Box::new(auth_attempts.clone()),
            Box::new(rtc_calls.clone()),
            Box::new(db_pool_connections.clone()),
            Box::new(db_query_duration.clone()),
        ] {
            registry
                .register(collector)
                .expect("metric names are unique");
        }

        Self {
            registry,
            http_requests,
            http_duration,
            ws_active_connections,
            ws_events,
            chat_messages_sent,
            auth_attempts,
            rtc_calls,
            db_pool_connections,
            db_query_duration,
        }
    }

    pub(crate) fn observe_http_request(
        &self,
        method: &str,
        route: &str,
        status: &str,
        elapsed: Duration,
    ) {
        let labels = &[method, route, status];
        self.http_requests.with_label_values(labels).inc();
        self.http_duration
            .with_label_values(labels)
            .observe(elapsed.as_secs_f64());
        if let Some(flow) = auth_flow_for_route(route) {
            self.record_auth_attempt(flow, status.starts_with('2'));
        }
    }

    pub(crate) fn record_auth_attempt(&self, flow: &'static str, succeeded: bool) {
        self.auth_attempts
            .with_label_values(&[flow, if succeeded { "success" } else { "failure" }])
            .inc();
    }

    pub(crate) fn record_ws_event(&self, event: &'static str) {
        self.ws_events.with_label_values(&[event]).inc();
    }

    pub(crate) fn record_message_sent(&self) {
        self.chat_messages_sent.inc();
    }

    pub(crate) fn record_rtc_transition(&self, call_type: &'static str, status: &'static str) {
        self.rtc_calls.with_label_values(&[call_type, status]).inc();
    }

    pub(crate) fn observe_db_query(&self, operation: &'static str, elapsed: Duration) {
        self.db_query_duration
            .with_label_values(&[operation])
            .observe(elapsed.as_secs_f64());
    }

    pub(crate) fn time_db_operation(&self, operation: &'static str) -> DbOperationTimer<'_> {
        DbOperationTimer {
            metrics: self,
            operation,
            started: Instant::now(),
        }
    }

    pub(crate) fn track_ws_connection(&self) -> ActiveWsConnection<'_> {
        self.ws_active_connections.inc();
        ActiveWsConnection {
            gauge: &self.ws_active_connections,
        }
    }

    fn update_pool_status(&self, pool: &Pool) {
        let status = pool.status();
        for (name, value) in [
            ("size", status.size),
            ("available", status.available),
            ("waiting", status.waiting),
            ("max", status.max_size),
        ] {
            self.db_pool_connections
                .with_label_values(&[name])
                .set(value as i64);
        }
    }
}

pub(crate) struct DbOperationTimer<'a> {
    metrics: &'a AppMetrics,
    operation: &'static str,
    started: Instant,
}

impl Drop for DbOperationTimer<'_> {
    fn drop(&mut self) {
        self.metrics
            .observe_db_query(self.operation, self.started.elapsed());
    }
}

pub(crate) struct ActiveWsConnection<'a> {
    gauge: &'a IntGauge,
}

impl Drop for ActiveWsConnection<'_> {
    fn drop(&mut self) {
        self.gauge.dec();
    }
}

/// Record a request after its handler returns. `MatchedPath` is a route template,
/// so path parameters never become metric labels.
pub(crate) async fn track_http_request(
    State(metrics): State<Arc<AppMetrics>>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let method = bounded_method(request.method().as_str());
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(MatchedPath::as_str)
        .map(bounded_route)
        .unwrap_or("unmatched");
    let started = std::time::Instant::now();
    let response = next.run(request).await;
    metrics.observe_http_request(
        method,
        route,
        &response.status().as_u16().to_string(),
        started.elapsed(),
    );
    response
}

/// Render metrics in Prometheus text exposition format.
pub(crate) async fn scrape_metrics(State(state): State<AppState>) -> Result<Response, StatusCode> {
    state.metrics.update_pool_status(&state.pool);
    let encoder = TextEncoder::new();
    let mut body = Vec::new();
    encoder
        .encode(&state.metrics.registry.gather(), &mut body)
        .map_err(|error| {
            tracing::error!(cause = %error, "encoding Prometheus metrics failed");
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    let mut response = Response::new(Body::from(body));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("text/plain; version=0.0.4; charset=utf-8"),
    );
    Ok(response)
}

fn bounded_method(method: &str) -> &'static str {
    match method {
        "GET" => "GET",
        "POST" => "POST",
        "PUT" => "PUT",
        "PATCH" => "PATCH",
        "DELETE" => "DELETE",
        "OPTIONS" => "OPTIONS",
        "HEAD" => "HEAD",
        _ => "OTHER",
    }
}

fn bounded_route(route: &str) -> &'static str {
    match route {
        "/health" => "/health",
        "/health/redis" => "/health/redis",
        "/auth/register" => "/auth/register",
        "/auth/login" => "/auth/login",
        "/auth/refresh" => "/auth/refresh",
        "/auth/logout" => "/auth/logout",
        "/auth/me" => "/auth/me",
        "/auth/ws-ticket" => "/auth/ws-ticket",
        "/users/search" => "/users/search",
        "/conversations" => "/conversations",
        "/conversations/direct" => "/conversations/direct",
        "/conversations/groups" => "/conversations/groups",
        "/conversations/{conversation_id}" => "/conversations/{conversation_id}",
        "/conversations/{conversation_id}/messages" => "/conversations/{conversation_id}/messages",
        "/conversations/{conversation_id}/messages/since" => {
            "/conversations/{conversation_id}/messages/since"
        }
        "/conversations/{conversation_id}/participants" => {
            "/conversations/{conversation_id}/participants"
        }
        "/conversations/{conversation_id}/participants/{user_id}" => {
            "/conversations/{conversation_id}/participants/{user_id}"
        }
        "/conversations/{conversation_id}/leave" => "/conversations/{conversation_id}/leave",
        "/conversations/{conversation_id}/calls" => "/conversations/{conversation_id}/calls",
        "/calls/{call_id}/ice-servers" => "/calls/{call_id}/ice-servers",
        "/ws" => "/ws",
        _ => "unmatched",
    }
}

fn auth_flow_for_route(route: &str) -> Option<&'static str> {
    match route {
        "/auth/register" => Some("register"),
        "/auth/login" => Some("login"),
        "/auth/refresh" => Some("refresh"),
        "/auth/logout" => Some("logout"),
        "/auth/ws-ticket" => Some("ws_ticket"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{AppMetrics, auth_flow_for_route, bounded_method, bounded_route};
    use std::time::Duration;

    #[test]
    fn labels_are_bounded_to_known_values_and_route_templates() {
        assert_eq!(bounded_method("GET"), "GET");
        assert_eq!(bounded_method("custom-user-method"), "OTHER");
        assert_eq!(
            bounded_route("/conversations/{conversation_id}/messages"),
            "/conversations/{conversation_id}/messages"
        );
        assert_eq!(bounded_route("/users/secret@example.com"), "unmatched");
        assert_eq!(auth_flow_for_route("/auth/login"), Some("login"));
        assert_eq!(auth_flow_for_route("/auth/me"), None);
    }

    #[test]
    fn workflow_metrics_are_exported_with_prometheus_names() {
        let metrics = AppMetrics::new();
        metrics.observe_http_request("GET", "/health", "200", Duration::from_millis(12));
        metrics.record_auth_attempt("login", false);
        metrics.record_ws_event("message_send");
        metrics.record_message_sent();
        metrics.record_rtc_transition("audio", "ringing");
        metrics.observe_db_query("auth_login_lookup", Duration::from_millis(3));
        let active = metrics.track_ws_connection();

        let encoded = prometheus::TextEncoder::new()
            .encode_to_string(&metrics.registry.gather())
            .expect("encode metrics");

        assert!(encoded.contains("http_requests_total"));
        assert!(encoded.contains("auth_attempts_total"));
        assert!(encoded.contains("ws_active_connections 1"));
        assert!(encoded.contains("ws_events_total"));
        assert!(encoded.contains("chat_messages_sent_total 1"));
        assert!(encoded.contains("rtc_calls_total"));
        assert!(encoded.contains("db_query_duration_seconds"));
        drop(active);
    }
}
