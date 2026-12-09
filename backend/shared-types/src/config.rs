//! Versioned gateway configuration snapshot.
//!
//! The control plane compiles PostgreSQL rows into this structure, stores it in
//! `config_versions.snapshot` and publishes it on
//! `fluxgate.config.updated`. The data plane validates & swaps it atomically.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Load-balancing algorithm for a route's upstream pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LbAlgorithm {
    #[default]
    RoundRobin,
    LeastConn,
}

/// Case-insensitive HTTP method wrapper (matches the `routes.methods` TEXT[]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Head,
    Options,
}

impl Method {
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
            Method::Head => "HEAD",
            Method::Options => "OPTIONS",
        }
    }

    pub fn from_http_method(m: &http::Method) -> Option<Self> {
        match *m {
            http::Method::GET => Some(Method::Get),
            http::Method::POST => Some(Method::Post),
            http::Method::PUT => Some(Method::Put),
            http::Method::PATCH => Some(Method::Patch),
            http::Method::DELETE => Some(Method::Delete),
            http::Method::HEAD => Some(Method::Head),
            http::Method::OPTIONS => Some(Method::Options),
            _ => None,
        }
    }
}

/// Distributed rate-limit policy. Enforced per API-key subject (or per IP for
/// unauthenticated access) using a Redis sliding window.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct RateLimitPolicy {
    pub requests_per_minute: u32,
    /// Extra tokens allowed above the steady window before hard rejection.
    #[serde(default)]
    pub burst: u32,
    /// When Redis is unreachable: `true` rejects (fail-closed), `false` allows
    /// the request through. Local default is fail-closed.
    #[serde(default = "default_true")]
    pub fail_closed: bool,
}

fn default_true() -> bool {
    true
}

impl Default for RateLimitPolicy {
    fn default() -> Self {
        Self {
            requests_per_minute: 60,
            burst: 0,
            fail_closed: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct CachePolicy {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_cache_ttl")]
    pub ttl_seconds: u64,
}

fn default_cache_ttl() -> u64 {
    30
}

impl Default for CachePolicy {
    fn default() -> Self {
        Self {
            enabled: false,
            ttl_seconds: 30,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct CircuitBreakerPolicy {
    #[serde(default = "default_cb_threshold")]
    pub failure_threshold: u32,
    #[serde(default = "default_cb_cooldown")]
    pub open_cooldown_seconds: u64,
    #[serde(default = "default_cb_probes")]
    pub half_open_max_probes: u32,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_cb_threshold() -> u32 {
    5
}
fn default_cb_cooldown() -> u64 {
    15
}
fn default_cb_probes() -> u32 {
    2
}

impl Default for CircuitBreakerPolicy {
    fn default() -> Self {
        Self {
            failure_threshold: 5,
            open_cooldown_seconds: 15,
            half_open_max_probes: 2,
            enabled: false,
        }
    }
}

/// Header mutation instructions applied before forwarding to the upstream
/// (request) or before returning to the client (response).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HeaderTransform {
    #[serde(default)]
    pub set: BTreeMap<String, String>,
    #[serde(default)]
    pub remove: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JwtPolicy {
    /// `HS256` or `RS256`.
    pub alg: String,
    /// HS256 shared secret. Never leaves the control/data plane boundary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    /// RS256 public key (PEM). Preferred over `secret` for RS256.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key_pem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issuer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audience: Option<String>,
    #[serde(default)]
    pub leeway_seconds: u64,
}

/// One compiled routing + policy entry served by the data plane.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteConfig {
    pub route_id: Uuid,
    pub tenant_id: Uuid,
    pub api_id: Uuid,
    pub api_name: String,
    pub api_version: String,
    /// Optional host matcher (e.g. `localhost`). `None` matches any host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Effective longest-prefix matcher, already compiled from base_path +
    /// path_pattern by the control plane.
    pub path_prefix: String,
    pub methods: Vec<Method>,
    pub upstreams: Vec<String>,
    pub lb_algorithm: LbAlgorithm,
    /// `none | api_key | jwt | api_key_or_jwt`
    pub auth_mode: String,
    pub rate_limit: RateLimitPolicy,
    #[serde(default)]
    pub ip_allowlist: Vec<String>,
    #[serde(default)]
    pub ip_denylist: Vec<String>,
    #[serde(default)]
    pub strip_prefix: bool,
    /// Prefix to prepend to the upstream path after stripping, e.g. `/v1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rewrite_prefix: Option<String>,
    #[serde(default)]
    pub cache: CachePolicy,
    #[serde(default)]
    pub circuit_breaker: CircuitBreakerPolicy,
    #[serde(default)]
    pub request_transform: HeaderTransform,
    #[serde(default)]
    pub response_transform: HeaderTransform,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jwt: Option<JwtPolicy>,
}

impl RouteConfig {
    pub fn allows_method(&self, method: &http::Method) -> bool {
        match Method::from_http_method(method) {
            Some(m) => self.methods.contains(&m),
            None => false,
        }
    }
}

/// API key metadata carried in-memory by the data plane. The raw secret is
/// never present here: only the HMAC-SHA256 digest and the public prefix.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiKeyRecord {
    pub key_id: Uuid,
    pub tenant_id: Uuid,
    pub developer_id: Uuid,
    pub api_id: Uuid,
    pub key_prefix: String,
    /// HMAC-SHA256(pepper, raw_key) as lowercase hex.
    pub key_hash: String,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub rate_limit_rpm: Option<u32>,
    #[serde(default)]
    pub revoked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
}

/// Full versioned configuration consumed by the data plane.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewaySnapshot {
    /// Always `CONFIG_PUBLISHED` for this payload.
    #[serde(default = "default_event_type")]
    pub event_type: String,
    pub config_version: i64,
    pub timestamp: DateTime<Utc>,
    #[serde(default)]
    pub routes: Vec<RouteConfig>,
    #[serde(default)]
    pub api_keys: Vec<ApiKeyRecord>,
    /// Optional gateway-wide default JWT policy (routes may override).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jwt: Option<JwtPolicy>,
}

fn default_event_type() -> String {
    "CONFIG_PUBLISHED".to_string()
}

impl GatewaySnapshot {
    pub fn empty() -> Self {
        Self {
            event_type: default_event_type(),
            config_version: 0,
            timestamp: Utc::now(),
            routes: Vec::new(),
            api_keys: Vec::new(),
            jwt: None,
        }
    }
}
