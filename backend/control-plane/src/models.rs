//! Typed request/response DTOs for the control-plane REST API.
//! Mirrored by the browser-safe types in `web/lib/api-types.ts`.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

// ---------------------------------------------------------------------------
// Tenants
// ---------------------------------------------------------------------------
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct TenantRow {
    pub id: Uuid,
    pub name: String,
    pub plan_tier: String,
    pub created_at: DateTime<Utc>,
}

// ---------------------------------------------------------------------------
// Developers
// ---------------------------------------------------------------------------
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct DeveloperRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub email: String,
    pub name: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct CreateDeveloperRequest {
    pub email: String,
    pub name: String,
}

// ---------------------------------------------------------------------------
// APIs
// ---------------------------------------------------------------------------
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ApiRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub slug: String,
    pub base_path: String,
    pub version: String,
    pub status: String,
    pub description: String,
    pub openapi_spec: Option<serde_json::Value>,
    pub created_at: DateTime<Utc>,
    /// Number of routes (correlated subquery in list/detail selects).
    #[sqlx(default)]
    pub route_count: Option<i64>,
}

#[derive(Debug, Deserialize)]
pub struct CreateApiRequest {
    pub name: String,
    pub slug: String,
    pub base_path: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub openapi_spec: Option<serde_json::Value>,
}

fn default_version() -> String {
    "v1".to_string()
}

#[derive(Debug, Deserialize)]
pub struct UpdateApiRequest {
    pub name: Option<String>,
    pub description: Option<String>,
    pub status: Option<String>,
    pub openapi_spec: Option<serde_json::Value>,
}

// ---------------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------------
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct RouteRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub api_id: Uuid,
    pub path_pattern: String,
    pub methods: Vec<String>,
    pub upstream_urls: Vec<String>,
    pub lb_algorithm: String,
    pub policy_config: serde_json::Value,
    pub created_at: DateTime<Utc>,
}

/// Policy block stored in `routes.policy_config`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutePolicy {
    #[serde(default = "default_auth_mode")]
    pub auth_mode: String,
    #[serde(default = "default_rpm")]
    pub requests_per_minute: u32,
    #[serde(default)]
    pub burst: u32,
    #[serde(default = "default_true")]
    pub fail_closed: bool,
    #[serde(default)]
    pub ip_allowlist: Vec<String>,
    #[serde(default)]
    pub ip_denylist: Vec<String>,
    #[serde(default)]
    pub strip_prefix: bool,
    #[serde(default)]
    pub rewrite_prefix: Option<String>,
    #[serde(default)]
    pub cache_enabled: bool,
    #[serde(default = "default_cache_ttl")]
    pub cache_ttl_seconds: u64,
    #[serde(default)]
    pub circuit_breaker_enabled: bool,
    #[serde(default = "default_cb_threshold")]
    pub cb_failure_threshold: u32,
    #[serde(default = "default_cb_cooldown")]
    pub cb_cooldown_seconds: u64,
    #[serde(default)]
    pub request_set_headers: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub request_remove_headers: Vec<String>,
    #[serde(default)]
    pub response_set_headers: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub jwt: Option<fluxgate_shared::JwtPolicy>,
}

fn default_auth_mode() -> String {
    "api_key".to_string()
}
fn default_rpm() -> u32 {
    60
}
fn default_true() -> bool {
    true
}
fn default_cache_ttl() -> u64 {
    30
}
fn default_cb_threshold() -> u32 {
    5
}
fn default_cb_cooldown() -> u64 {
    15
}

impl Default for RoutePolicy {
    fn default() -> Self {
        Self {
            auth_mode: default_auth_mode(),
            requests_per_minute: default_rpm(),
            burst: 0,
            fail_closed: true,
            ip_allowlist: Vec::new(),
            ip_denylist: Vec::new(),
            strip_prefix: false,
            rewrite_prefix: None,
            cache_enabled: false,
            cache_ttl_seconds: default_cache_ttl(),
            circuit_breaker_enabled: false,
            cb_failure_threshold: default_cb_threshold(),
            cb_cooldown_seconds: default_cb_cooldown(),
            request_set_headers: Default::default(),
            request_remove_headers: Vec::new(),
            response_set_headers: Default::default(),
            jwt: None,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct CreateRouteRequest {
    pub path_pattern: String,
    pub methods: Vec<String>,
    pub upstream_urls: Vec<String>,
    #[serde(default = "default_lb")]
    pub lb_algorithm: String,
    #[serde(default)]
    pub policy: RoutePolicy,
    /// Optional host matcher for the data plane.
    #[serde(default)]
    pub host: Option<String>,
}

fn default_lb() -> String {
    "round_robin".to_string()
}

#[derive(Debug, Deserialize)]
pub struct UpdateRouteRequest {
    pub path_pattern: Option<String>,
    pub methods: Option<Vec<String>>,
    pub upstream_urls: Option<Vec<String>>,
    pub lb_algorithm: Option<String>,
    pub policy: Option<RoutePolicy>,
    pub host: Option<String>,
}

// ---------------------------------------------------------------------------
// API Keys
// ---------------------------------------------------------------------------
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ApiKeyRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub developer_id: Uuid,
    pub api_id: Uuid,
    pub name: String,
    pub key_prefix: String,
    pub scopes: Vec<String>,
    pub rate_limit_rpm: i32,
    pub request_count: i64,
    pub last_used_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    // Joined display fields.
    #[sqlx(default)]
    pub developer_name: Option<String>,
    #[sqlx(default)]
    pub api_name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateKeyRequest {
    pub developer_id: Uuid,
    pub api_id: Uuid,
    #[serde(default = "default_key_name")]
    pub name: String,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default = "default_rpm")]
    pub rate_limit_rpm: u32,
    #[serde(default)]
    pub expires_in_days: Option<i64>,
}

fn default_key_name() -> String {
    "default".to_string()
}

/// Response for key creation — `key` is shown exactly once.
#[derive(Debug, Serialize)]
pub struct CreateKeyResponse {
    pub id: Uuid,
    pub key: String,
    pub key_prefix: String,
    pub warning: &'static str,
    pub record: ApiKeyRow,
}

#[derive(Debug, Deserialize)]
pub struct RotateKeyRequest {
    #[serde(default = "default_key_name")]
    pub name: String,
}

// ---------------------------------------------------------------------------
// Subscriptions
// ---------------------------------------------------------------------------
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct SubscriptionRow {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub developer_id: Uuid,
    pub api_id: Uuid,
    pub plan: String,
    pub monthly_quota: i64,
    pub created_at: DateTime<Utc>,
    #[sqlx(default)]
    pub api_name: Option<String>,
    #[sqlx(default)]
    pub api_version: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreateSubscriptionRequest {
    pub developer_id: Uuid,
    pub api_id: Uuid,
    #[serde(default = "default_plan")]
    pub plan: String,
}

fn default_plan() -> String {
    "starter".to_string()
}

// ---------------------------------------------------------------------------
// Config publish
// ---------------------------------------------------------------------------
#[derive(Debug, Serialize)]
pub struct PublishResponse {
    pub config_version: i64,
    pub published_at: DateTime<Utc>,
    pub routes: usize,
    pub api_keys: usize,
}

#[derive(Debug, Serialize)]
pub struct ConfigStatusResponse {
    pub latest_version: i64,
    pub published_at: Option<DateTime<Utc>>,
    pub published_by: Option<Uuid>,
    pub stale_drafts: bool,
    pub route_count: i64,
}

// ---------------------------------------------------------------------------
// Overview
// ---------------------------------------------------------------------------
#[derive(Debug, Serialize)]
pub struct OverviewResponse {
    pub tenant_id: Uuid,
    pub tenant_name: String,
    pub plan_tier: String,
    pub api_count: i64,
    pub published_api_count: i64,
    pub route_count: i64,
    pub developer_count: i64,
    pub active_key_count: i64,
    pub latest_config_version: i64,
    pub config_published_at: Option<DateTime<Utc>>,
    pub stale_drafts: bool,
    pub data_plane_url: String,
}
