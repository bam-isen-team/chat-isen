# Backend observability

The backend exposes Prometheus metrics on a **separate HTTP listener**. It does
not add `/metrics` to the public API or the load balancer.

## Scrape endpoint

`METRICS_BIND_ADDR` configures the listener address and defaults to
`127.0.0.1:9090`. On the GCP backend VM, the container uses host networking, so
a collector on that same host can scrape:

```text
http://127.0.0.1:9090/metrics
```

Keep the listener on loopback when scraping locally. If a collector must run on
another host, bind to the VM's private address instead and allow port `9090`
only from that collector in the VPC firewall. Do not bind to a public interface
or expose this endpoint through the HTTPS load balancer.

The current backend VM image is Container-Optimized OS (COS), which is not
supported by the Google Cloud Ops Agent. No OS, firewall, or Terraform changes
are made here. If retaining COS, choose a Prometheus-compatible collection
method supported by your VM setup; otherwise migrate the VM to an Ops Agent
supported OS before following Google's Ops Agent instructions. When writing
metrics to Cloud Monitoring, grant the collector's service account the
`roles/monitoring.metricWriter` role. Configure a scrape interval of 60 seconds
or longer to avoid unnecessary load.

## Exported metrics

| Metric | Type | Labels | Meaning |
| --- | --- | --- | --- |
| `http_requests_total` | Counter | `method`, `route`, `status` | Completed HTTP requests |
| `http_request_duration_seconds` | Histogram | `method`, `route`, `status` | Request latency in seconds |
| `ws_active_connections` | Gauge | — | Authenticated active WebSocket connections |
| `ws_events_total` | Counter | `event` | WebSocket commands received, by bounded event type |
| `chat_messages_sent_total` | Counter | — | New messages successfully persisted |
| `auth_attempts_total` | Counter | `flow`, `outcome` | HTTP auth flows and WebSocket authentication |
| `rtc_calls_total` | Counter | `call_type`, `status` | Committed call lifecycle transitions |
| `db_pool_connections` | Gauge | `state` | Pool `size`, `available`, `waiting`, and `max` |
| `db_query_duration_seconds` | Histogram | `operation` | Selected database workflow durations |

HTTP routes are matched templates from a fixed allowlist; unrecognized methods
and paths are grouped as `OTHER` and `unmatched`. Other labels are also fixed
values. Metrics do not include usernames, email addresses, message contents,
conversation IDs, call IDs, SQL text, or other user-provided values.

`auth_attempts_total` records HTTP register, login, refresh, logout, and
WebSocket-ticket results from the response status; authenticated WebSocket
handshakes are counted separately as `websocket`. Database operation labels
currently include `auth_login_lookup`, `message_persist`, `call_invite`, and
`call_transition`.

## Example PromQL

Request rate by route and status:

```promql
sum by (route, status) (rate(http_requests_total[5m]))
```

95th-percentile HTTP latency by route:

```promql
histogram_quantile(
  0.95,
  sum by (le, route) (rate(http_request_duration_seconds_bucket[5m]))
)
```

Failed authentication rate by flow:

```promql
sum by (flow) (rate(auth_attempts_total{outcome="failure"}[5m]))
```

Database connections waiting for a pool slot:

```promql
db_pool_connections{state="waiting"}
```

## Operational checks

- Scrape `http://127.0.0.1:9090/metrics` from the backend VM and verify the
  response is Prometheus text exposition format.
- Confirm the scrape target is healthy and `up` remains `1`.
- Alert on scrape failure, elevated 5xx rate, high request latency, sustained
  database pool waiters, and persistent authentication failures.
- Keep alert thresholds aligned with the deployment's normal traffic and
  latency; the examples above intentionally do not prescribe production
  thresholds.
