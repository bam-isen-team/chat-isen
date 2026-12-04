//! Redis publisher connection lifecycle shared by application state.
//!
//! Redis is optional while deployment configuration is being rolled out. When
//! configured, connection failures are retried in the background so they do
//! not prevent the HTTP and WebSocket services from starting or staying up.

use redis::aio::ConnectionManager;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8, Ordering},
};
use tokio::sync::{Notify, RwLock};

const STATUS_DISABLED: u8 = 0;
const STATUS_CONNECTING: u8 = 1;
const STATUS_AVAILABLE: u8 = 2;
const STATUS_UNAVAILABLE: u8 = 3;
const REDIS_RETRY_DELAY: std::time::Duration = std::time::Duration::from_secs(2);
const REDIS_PING_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);
const REDIS_PING_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// Cloneable handle to the Redis publisher connection and its health state.
#[derive(Clone)]
pub(crate) struct RedisRuntime {
    client: Option<redis::Client>,
    connection: Arc<RwLock<Option<ConnectionManager>>>,
    status: Arc<AtomicU8>,
    subscriber_available: Arc<AtomicBool>,
    reconnect_requested: Arc<Notify>,
}

impl RedisRuntime {
    /// Start reconnecting to Redis in the background when a URL is configured.
    ///
    /// # Errors
    /// Returns an error when the URL cannot be parsed as a Redis connection URL.
    pub(crate) fn new(redis_url: Option<&str>) -> Result<Self, redis::RedisError> {
        let client = redis_url.map(redis::Client::open).transpose()?;
        let connection = Arc::new(RwLock::new(None));
        let status = Arc::new(AtomicU8::new(if redis_url.is_some() {
            STATUS_CONNECTING
        } else {
            STATUS_DISABLED
        }));
        let runtime = Self {
            client: client.clone(),
            connection,
            status,
            subscriber_available: Arc::new(AtomicBool::new(false)),
            reconnect_requested: Arc::new(Notify::new()),
        };

        if let Some(client) = client {
            let runtime_for_task = runtime.clone();
            tokio::spawn(async move {
                runtime_for_task.run_connection_loop(client).await;
            });
        }

        Ok(runtime)
    }

    /// Return whether the Redis connection most recently passed its health ping.
    pub(crate) fn is_available(&self) -> bool {
        self.status.load(Ordering::Acquire) == STATUS_AVAILABLE
            && self.subscriber_available.load(Ordering::Acquire)
    }

    /// Return the client used to open the dedicated Pub/Sub connection.
    pub(crate) fn client(&self) -> Option<redis::Client> {
        self.client.clone()
    }

    /// Update the health state of the independently managed subscriber.
    pub(crate) fn mark_subscriber_available(&self, available: bool) {
        self.subscriber_available
            .store(available, Ordering::Release);
    }

    /// Return the shared command connection when it is currently established.
    pub(crate) async fn connection(&self) -> Option<ConnectionManager> {
        self.connection.read().await.clone()
    }

    /// Mark the command connection as failed and request a fresh one.
    pub(crate) async fn report_failure(&self) {
        self.status.store(STATUS_UNAVAILABLE, Ordering::Release);
        *self.connection.write().await = None;
        self.reconnect_requested.notify_one();
    }

    /// Publish one serialized event through the dedicated publisher connection.
    pub(crate) async fn publish(
        &self,
        channel: &str,
        payload: &str,
    ) -> Result<(), redis::RedisError> {
        let Some(mut connection) = self.connection.read().await.clone() else {
            self.status.store(STATUS_UNAVAILABLE, Ordering::Release);
            return Err((
                redis::ErrorKind::Io,
                "Redis publisher connection is not ready",
            )
                .into());
        };
        let result = redis::cmd("PUBLISH")
            .arg(channel)
            .arg(payload)
            .query_async::<i64>(&mut connection)
            .await;
        if let Err(error) = result {
            self.status.store(STATUS_UNAVAILABLE, Ordering::Release);
            *self.connection.write().await = None;
            self.reconnect_requested.notify_one();
            return Err(error);
        }
        Ok(())
    }

    /// Keep a publisher connection available and retry after failures.
    async fn run_connection_loop(self, client: redis::Client) {
        loop {
            match client.get_connection_manager().await {
                Ok(mut connection) => {
                    *self.connection.write().await = Some(connection.clone());
                    self.status.store(STATUS_AVAILABLE, Ordering::Release);
                    tracing::info!("connected to Redis");

                    loop {
                        tokio::select! {
                            _ = tokio::time::sleep(REDIS_PING_INTERVAL) => {
                                let ping = tokio::time::timeout(REDIS_PING_TIMEOUT, async {
                                    redis::cmd("PING")
                                        .query_async::<String>(&mut connection)
                                        .await
                                }).await;
                                if !matches!(ping, Ok(Ok(_))) {
                                    self.status.store(STATUS_UNAVAILABLE, Ordering::Release);
                                    *self.connection.write().await = None;
                                    tracing::warn!("Redis health check failed; retrying the connection");
                                    break;
                                }
                                self.status.store(STATUS_AVAILABLE, Ordering::Release);
                            }
                            _ = self.reconnect_requested.notified() => {
                                self.status.store(STATUS_UNAVAILABLE, Ordering::Release);
                                *self.connection.write().await = None;
                                tracing::warn!("Redis publisher requested a fresh connection");
                                break;
                            }
                        }
                    }
                }
                Err(error) => {
                    self.status.store(STATUS_UNAVAILABLE, Ordering::Release);
                    tracing::warn!(
                        error_kind = ?error.kind(),
                        "could not connect to Redis; retrying in the background"
                    );
                }
            }

            tokio::time::sleep(REDIS_RETRY_DELAY).await;
            self.status.store(STATUS_CONNECTING, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{RedisRuntime, STATUS_DISABLED};
    use rstest::rstest;
    use std::sync::atomic::Ordering;
    use std::time::Duration;
    use tokio::time::timeout;

    #[rstest]
    fn no_redis_url_keeps_the_runtime_disabled() {
        let runtime = RedisRuntime::new(None).expect("disabled Redis runtime");

        assert_eq!(runtime.status.load(Ordering::Acquire), STATUS_DISABLED);
        assert!(!runtime.is_available());
    }

    #[rstest]
    #[case("")]
    #[case("not a redis URL")]
    fn rejects_an_invalid_redis_url_before_spawning_a_task(#[case] redis_url: &str) {
        let result = RedisRuntime::new(Some(redis_url));

        assert!(result.is_err());
    }

    #[rstest]
    #[tokio::test]
    async fn remains_alive_when_redis_is_unreachable_at_startup() {
        let runtime = RedisRuntime::new(Some("redis://127.0.0.1:1/"))
            .expect("valid Redis URL with an unavailable endpoint");

        timeout(Duration::from_secs(3), async {
            while runtime.is_available() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("unavailable Redis must not make the runtime report healthy");
    }
}
