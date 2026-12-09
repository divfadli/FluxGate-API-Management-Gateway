//! Redis-backed distributed rate limiting and response caching.
//!
//! All keys are tenant/route namespaced (`fg:rl:{tenant}:{route}:{subject}`) so
//! two tenants can never collide or poison each other's quota/cache.

use std::time::Duration;

use redis::aio::ConnectionManager;
use redis::Script;
use sha2::{Digest, Sha256};

/// Sliding-window-counter limiter. One round trip, fully atomic.
///
/// Returns `(allowed, remaining, retry_after_seconds)`.
const SLIDING_WINDOW_LUA: &str = r#"
local key    = KEYS[1]
local limit  = tonumber(ARGV[1])
local window = tonumber(ARGV[2])   -- milliseconds
local now    = tonumber(ARGV[3])   -- unix ms

local current = redis.call('INCR', key)
if current == 1 then
  redis.call('PEXPIRE', key, window)
end
local ttl = redis.call('PTTL', key)
if ttl < 0 then
  redis.call('PEXPIRE', key, window)
  ttl = window
end

if current > limit then
  return {0, 0, ttl}
end
return {1, limit - current, ttl}
"#;

pub struct RateDecision {
    pub allowed: bool,
    pub remaining: u32,
    pub retry_after_secs: u64,
}

/// Enforce the rate limit for a subject. `burst` inflates the effective ceiling
/// the same way a token bucket would (steady limit + burst headroom).
pub async fn check_rate_limit(
    conn: &mut ConnectionManager,
    key: &str,
    requests_per_minute: u32,
    burst: u32,
) -> Result<RateDecision, redis::RedisError> {
    let limit = requests_per_minute.saturating_add(burst).max(1);
    let now_ms = chrono::Utc::now().timestamp_millis();
    let script = Script::new(SLIDING_WINDOW_LUA);
    let (allowed, remaining, ttl_ms): (i64, i64, i64) = script
        .key(key)
        .arg(limit)
        .arg(60_000)
        .arg(now_ms)
        .invoke_async(conn)
        .await?;

    Ok(RateDecision {
        allowed: allowed == 1,
        remaining: remaining.max(0) as u32,
        // Round up so clients never retry too early.
        retry_after_secs: ((ttl_ms.max(0) as f64) / 1000.0).ceil() as u64,
    })
}

/// Redis key for rate limiting, partitioned by tenant + route + subject.
pub fn rate_key(tenant_id: uuid::Uuid, route_id: uuid::Uuid, subject: &str) -> String {
    format!("fg:rl:{tenant_id}:{route_id}:{subject}")
}

/// Redis key for the response cache. Includes method+path+query+auth subject+
/// vary headers so authenticated responses are never served across consumers.
pub fn cache_key(
    tenant_id: uuid::Uuid,
    route_id: uuid::Uuid,
    method: &str,
    path: &str,
    query: Option<&str>,
    subject: &str,
    vary: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(method.as_bytes());
    hasher.update(b"|");
    hasher.update(path.as_bytes());
    hasher.update(b"|");
    hasher.update(query.unwrap_or("").as_bytes());
    hasher.update(b"|");
    hasher.update(subject.as_bytes());
    hasher.update(b"|");
    hasher.update(vary.as_bytes());
    let digest = hex::encode(hasher.finalize());
    format!("fg:cache:{tenant_id}:{route_id}:{digest}")
}

/// Serializable cached response.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct CachedResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    /// base64 of the raw body.
    pub body_b64: String,
    pub stored_at: i64,
}

pub async fn cache_get(
    conn: &mut ConnectionManager,
    key: &str,
) -> Result<Option<CachedResponse>, redis::RedisError> {
    let raw: Option<String> = redis::cmd("GET").arg(key).query_async(conn).await?;
    Ok(raw.and_then(|s| serde_json::from_str(&s).ok()))
}

pub async fn cache_put(
    conn: &mut ConnectionManager,
    key: &str,
    value: &CachedResponse,
    ttl: Duration,
) -> Result<(), redis::RedisError> {
    let payload = serde_json::to_string(value).unwrap_or_default();
    redis::cmd("SET")
        .arg(key)
        .arg(payload)
        .arg("PX")
        .arg(ttl.as_millis().max(1) as u64)
        .query_async::<()>(conn)
        .await
}

/// Best-effort invalidation of every cached entry for a route.
pub async fn cache_invalidate_route(
    conn: &mut ConnectionManager,
    tenant_id: uuid::Uuid,
    route_id: uuid::Uuid,
) -> Result<u64, redis::RedisError> {
    let pattern = format!("fg:cache:{tenant_id}:{route_id}:*");
    let mut cursor: u64 = 0;
    let mut removed = 0u64;
    loop {
        let (next, keys): (u64, Vec<String>) = redis::cmd("SCAN")
            .arg(cursor)
            .arg("MATCH")
            .arg(&pattern)
            .arg("COUNT")
            .arg(200)
            .query_async(conn)
            .await?;
        if !keys.is_empty() {
            removed += redis::cmd("DEL")
                .arg(&keys)
                .query_async::<u64>(conn)
                .await?;
        }
        cursor = next;
        if cursor == 0 {
            break;
        }
    }
    Ok(removed)
}
