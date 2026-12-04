//! Cross-instance presence registry used to detect participants who left a call.
//!
//! Each backend instance keeps counting its own sockets in memory
//! ([`PresenceStore`]). When Redis is configured, a background task mirrors
//! these counts into Redis once per second:
//!
//! * `chat-isen:instance:<instance>` is a liveness key refreshed with a short
//!   TTL. If an instance crashes, its key expires and its counts are ignored.
//! * `chat-isen:presence:<user>` is a hash `instance → socket count`. Each
//!   instance only writes its own field, with atomic pipelines, so instances
//!   never overwrite each other.
//!
//! A user is online when one live instance reports at least one socket. When
//! Redis is configured but unreachable, the answer is [`UserPresence::Unknown`]:
//! the local count alone must not be used to conclude that a user left every
//! instance.

use std::{collections::HashSet, sync::Arc, time::Duration};

use uuid::Uuid;

use crate::{redis_bus::RedisRuntime, websocket::PresenceStore};

/// Prefix of the per-user hash `instance → socket count`.
const PRESENCE_KEY_PREFIX: &str = "chat-isen:presence:";
/// Prefix of the per-instance liveness key.
const INSTANCE_KEY_PREFIX: &str = "chat-isen:instance:";
/// Interval between two mirrors of the local counts into Redis.
const PRESENCE_SYNC_INTERVAL: Duration = Duration::from_secs(1);
/// Lifetime of an instance liveness key; a crashed instance is ignored after it.
const INSTANCE_TTL: Duration = Duration::from_secs(10);
/// Lifetime of a presence hash that nobody refreshes any more.
const PRESENCE_HASH_TTL: Duration = Duration::from_secs(60);

/// Return 1 when a live instance reports a socket for the user, and remove the
/// fields of instances whose liveness key expired. Runs atomically in Redis.
const PRESENCE_SCRIPT: &str = r"
local fields = redis.call('HGETALL', KEYS[1])
local online = 0
for i = 1, #fields, 2 do
  local instance = fields[i]
  local count = tonumber(fields[i + 1]) or 0
  if redis.call('EXISTS', ARGV[1] .. instance) == 1 then
    if count > 0 then online = 1 end
  else
    redis.call('HDEL', KEYS[1], instance)
  end
end
return online
";

/// Whether a user still holds a connection somewhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UserPresence {
    /// At least one socket is open on a live instance.
    Online,
    /// No live instance reports a socket.
    Offline,
    /// Redis is configured but unreachable: do not act on presence.
    Unknown,
}

/// Cloneable handle answering presence questions across instances.
#[derive(Clone)]
pub(crate) struct PresenceRegistry {
    local: Arc<PresenceStore>,
    redis: RedisRuntime,
    script: Arc<redis::Script>,
}

impl PresenceRegistry {
    /// Create the registry and, when Redis is configured, start mirroring local counts.
    pub(crate) fn new(instance_id: Uuid, local: Arc<PresenceStore>, redis: RedisRuntime) -> Self {
        if redis.client().is_some() {
            tokio::spawn(sync_local_counts(instance_id, local.clone(), redis.clone()));
        }
        Self {
            local,
            redis,
            script: Arc::new(redis::Script::new(PRESENCE_SCRIPT)),
        }
    }

    /// Report whether the user still has a socket on any live instance.
    pub(crate) async fn presence_of(&self, user_id: Uuid) -> UserPresence {
        if self.local.count(user_id) > 0 {
            return UserPresence::Online;
        }
        if self.redis.client().is_none() {
            // Single-instance mode: the local count is authoritative.
            return UserPresence::Offline;
        }
        let Some(mut connection) = self.redis.connection().await else {
            return UserPresence::Unknown;
        };
        match self
            .script
            .key(presence_key(user_id))
            .arg(INSTANCE_KEY_PREFIX)
            .invoke_async::<i64>(&mut connection)
            .await
        {
            Ok(1) => UserPresence::Online,
            Ok(_) => UserPresence::Offline,
            Err(error) => {
                tracing::warn!(error_kind = ?error.kind(), "could not read shared presence");
                self.redis.report_failure().await;
                UserPresence::Unknown
            }
        }
    }
}

/// Redis hash holding the socket counts of one user.
fn presence_key(user_id: Uuid) -> String {
    format!("{PRESENCE_KEY_PREFIX}{user_id}")
}

/// Liveness key of one backend instance.
fn instance_key(instance_id: Uuid) -> String {
    format!("{INSTANCE_KEY_PREFIX}{instance_id}")
}

/// Mirror this instance's socket counts into Redis until the process stops.
///
/// Every tick rewrites all local counts, so the registry recovers by itself
/// after a Redis restart or a failed write.
async fn sync_local_counts(instance_id: Uuid, local: Arc<PresenceStore>, redis: RedisRuntime) {
    let instance = instance_id.to_string();
    let mut written: HashSet<Uuid> = HashSet::new();
    let mut ticker = tokio::time::interval(PRESENCE_SYNC_INTERVAL);
    loop {
        ticker.tick().await;
        let Ok(snapshot) = local.snapshot() else {
            continue;
        };
        let Some(mut connection) = redis.connection().await else {
            continue;
        };
        let current: HashSet<Uuid> = snapshot.iter().map(|(user, _)| *user).collect();
        let mut pipeline = redis::pipe();
        pipeline.atomic();
        pipeline
            .cmd("SET")
            .arg(instance_key(instance_id))
            .arg(1)
            .arg("PX")
            .arg(INSTANCE_TTL.as_millis() as u64)
            .ignore();
        for (user_id, count) in &snapshot {
            pipeline
                .cmd("HSET")
                .arg(presence_key(*user_id))
                .arg(&instance)
                .arg(*count)
                .ignore();
            pipeline
                .cmd("PEXPIRE")
                .arg(presence_key(*user_id))
                .arg(PRESENCE_HASH_TTL.as_millis() as u64)
                .ignore();
        }
        for user_id in written.difference(&current) {
            pipeline
                .cmd("HDEL")
                .arg(presence_key(*user_id))
                .arg(&instance)
                .ignore();
        }
        match pipeline.query_async::<()>(&mut connection).await {
            Ok(()) => written = current,
            Err(error) => {
                // Keep every user that may still have a field so the next
                // successful tick can remove stale entries.
                written.extend(current);
                tracing::warn!(error_kind = ?error.kind(), "could not mirror presence into Redis");
                redis.report_failure().await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{INSTANCE_KEY_PREFIX, PresenceRegistry, UserPresence, presence_key};
    use crate::{redis_bus::RedisRuntime, websocket::PresenceStore};
    use rstest::rstest;
    use std::{sync::Arc, time::Duration};
    use tokio::time::timeout;
    use uuid::Uuid;

    #[rstest]
    #[tokio::test]
    async fn without_redis_the_local_count_is_authoritative() {
        let local = Arc::new(PresenceStore::default());
        let registry = PresenceRegistry::new(
            Uuid::new_v4(),
            local.clone(),
            RedisRuntime::new(None).expect("disabled Redis"),
        );
        let user = Uuid::new_v4();

        assert_eq!(registry.presence_of(user).await, UserPresence::Offline);
        local.connect_for_tests(user);
        assert_eq!(registry.presence_of(user).await, UserPresence::Online);
    }

    #[rstest]
    #[tokio::test]
    async fn unreachable_redis_never_reports_a_remote_user_offline() {
        let registry = PresenceRegistry::new(
            Uuid::new_v4(),
            Arc::new(PresenceStore::default()),
            RedisRuntime::new(Some("redis://127.0.0.1:1/")).expect("valid URL"),
        );

        assert_eq!(
            registry.presence_of(Uuid::new_v4()).await,
            UserPresence::Unknown
        );
    }

    async fn wait_for(registry: &PresenceRegistry, user: Uuid, expected: UserPresence) {
        timeout(Duration::from_secs(10), async {
            while registry.presence_of(user).await != expected {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("presence never became {expected:?}"));
    }

    #[rstest]
    #[tokio::test]
    #[ignore = "requires an isolated Redis test instance in TEST_REDIS_URL"]
    async fn shares_presence_between_instances_and_ignores_dead_instances() {
        dotenvy::dotenv().ok();
        let redis_url = std::env::var("TEST_REDIS_URL").expect("set TEST_REDIS_URL");
        let local_a = Arc::new(PresenceStore::default());
        let registry_a = PresenceRegistry::new(
            Uuid::new_v4(),
            local_a.clone(),
            RedisRuntime::new(Some(&redis_url)).expect("Redis runtime A"),
        );
        let registry_b = PresenceRegistry::new(
            Uuid::new_v4(),
            Arc::new(PresenceStore::default()),
            RedisRuntime::new(Some(&redis_url)).expect("Redis runtime B"),
        );
        let user = Uuid::new_v4();

        local_a.connect_for_tests(user);
        assert_eq!(registry_a.presence_of(user).await, UserPresence::Online);
        wait_for(&registry_b, user, UserPresence::Online).await;

        local_a.disconnect_for_tests(user);
        wait_for(&registry_b, user, UserPresence::Offline).await;

        // A field written by an instance whose liveness key does not exist
        // (crashed instance) is ignored and cleaned up.
        let ghost = Uuid::new_v4();
        let client = redis::Client::open(redis_url.as_str()).expect("Redis client");
        let mut connection = client
            .get_multiplexed_async_connection()
            .await
            .expect("Redis connection");
        redis::cmd("HSET")
            .arg(presence_key(ghost))
            .arg(Uuid::new_v4().to_string())
            .arg(3)
            .query_async::<()>(&mut connection)
            .await
            .expect("write ghost presence");
        wait_for(&registry_b, ghost, UserPresence::Offline).await;
        let remaining: i64 = redis::cmd("HLEN")
            .arg(presence_key(ghost))
            .query_async(&mut connection)
            .await
            .expect("read ghost presence");
        assert_eq!(remaining, 0);
        assert!(INSTANCE_KEY_PREFIX.ends_with(':'));
    }
}
