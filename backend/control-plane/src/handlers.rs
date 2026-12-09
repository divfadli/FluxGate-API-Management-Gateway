//! REST handlers for the control plane (`/api/v1/*`).
//!
//! Every query is scoped by the configured tenant id (local MVP: one tenant
//! selected via `TENANT_ID`), which is the same isolation boundary used by the
//! data plane's route/key tables and Redis keys.

use std::collections::BTreeMap;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::{Duration, Utc};
use serde::Deserialize;
use uuid::Uuid;

use crate::api_keys::generate_api_key;
use crate::config_compiler;
use crate::models::*;
use crate::ssrf;
use crate::state::{map_unique, ApiResult, AppError, AppState};

type Api<T> = ApiResult<T>;

// ---------------------------------------------------------------------------
// Tenants
// ---------------------------------------------------------------------------
pub async fn get_tenant(State(st): State<AppState>) -> Api<Json<TenantRow>> {
    let row = sqlx::query_as::<_, TenantRow>(
        "SELECT id, name, plan_tier, created_at FROM tenants WHERE id = $1",
    )
    .bind(st.settings.tenant_id)
    .fetch_optional(&st.db)
    .await?
    .ok_or_else(|| AppError::NotFound("tenant not found".into()))?;
    Ok(Json(row))
}

// ---------------------------------------------------------------------------
// Overview
// ---------------------------------------------------------------------------
pub async fn overview(State(st): State<AppState>) -> Api<Json<OverviewResponse>> {
    let t = st.settings.tenant_id;
    let tenant = sqlx::query_as::<_, TenantRow>(
        "SELECT id, name, plan_tier, created_at FROM tenants WHERE id = $1",
    )
    .bind(t)
    .fetch_optional(&st.db)
    .await?
    .ok_or_else(|| AppError::NotFound("tenant not found".into()))?;

    let api_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM apis WHERE tenant_id = $1")
        .bind(t)
        .fetch_one(&st.db)
        .await?;
    let published_api_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM apis WHERE tenant_id = $1 AND status = 'published'",
    )
    .bind(t)
    .fetch_one(&st.db)
    .await?;
    let route_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM routes WHERE tenant_id = $1")
        .bind(t)
        .fetch_one(&st.db)
        .await?;
    let developer_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM developers WHERE tenant_id = $1")
            .bind(t)
            .fetch_one(&st.db)
            .await?;
    let active_key_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM api_keys WHERE tenant_id = $1 AND revoked_at IS NULL",
    )
    .bind(t)
    .fetch_one(&st.db)
    .await?;

    let latest: Option<(i64, chrono::DateTime<Utc>)> = sqlx::query_as(
        "SELECT version, published_at FROM config_versions WHERE tenant_id = $1
         ORDER BY version DESC LIMIT 1",
    )
    .bind(t)
    .fetch_optional(&st.db)
    .await?;

    let stale_drafts: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM apis WHERE tenant_id = $1 AND status = 'draft')",
    )
    .bind(t)
    .fetch_one(&st.db)
    .await?;

    Ok(Json(OverviewResponse {
        tenant_id: tenant.id,
        tenant_name: tenant.name,
        plan_tier: tenant.plan_tier,
        api_count,
        published_api_count,
        route_count,
        developer_count,
        active_key_count,
        latest_config_version: latest.as_ref().map(|l| l.0).unwrap_or(0),
        config_published_at: latest.map(|l| l.1),
        stale_drafts,
        data_plane_url: st.settings.data_plane_url.clone(),
    }))
}

// ---------------------------------------------------------------------------
// APIs
// ---------------------------------------------------------------------------
pub async fn list_apis(State(st): State<AppState>) -> Api<Json<Vec<ApiRow>>> {
    let rows = sqlx::query_as::<_, ApiRow>(
        "SELECT a.id, a.tenant_id, a.name, a.slug, a.base_path, a.version, a.status,
                a.description, a.openapi_spec, a.created_at,
                (SELECT COUNT(*) FROM routes r WHERE r.api_id = a.id) AS route_count
         FROM apis a WHERE a.tenant_id = $1 ORDER BY a.created_at DESC",
    )
    .bind(st.settings.tenant_id)
    .fetch_all(&st.db)
    .await?;
    Ok(Json(rows))
}

pub async fn get_api(State(st): State<AppState>, Path(id): Path<Uuid>) -> Api<Json<serde_json::Value>> {
    let api = sqlx::query_as::<_, ApiRow>(
        "SELECT a.id, a.tenant_id, a.name, a.slug, a.base_path, a.version, a.status,
                a.description, a.openapi_spec, a.created_at,
                (SELECT COUNT(*) FROM routes r WHERE r.api_id = a.id) AS route_count
         FROM apis a WHERE a.tenant_id = $1 AND a.id = $2",
    )
    .bind(st.settings.tenant_id)
    .bind(id)
    .fetch_optional(&st.db)
    .await?
    .ok_or_else(|| AppError::NotFound("api not found".into()))?;

    let routes = sqlx::query_as::<_, RouteRow>(
        "SELECT id, tenant_id, api_id, path_pattern, methods, upstream_urls, lb_algorithm,
                policy_config, created_at
         FROM routes WHERE tenant_id = $1 AND api_id = $2 ORDER BY created_at",
    )
    .bind(st.settings.tenant_id)
    .bind(id)
    .fetch_all(&st.db)
    .await?;

    Ok(Json(serde_json::json!({ "api": api, "routes": routes })))
}

pub async fn create_api(
    State(st): State<AppState>,
    Json(req): Json<CreateApiRequest>,
) -> Api<(StatusCode, Json<ApiRow>)> {
    validate_slug(&req.slug)?;
    validate_base_path(&req.base_path)?;
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO apis (id, tenant_id, name, slug, base_path, version, status, description, openapi_spec)
         VALUES ($1, $2, $3, $4, $5, $6, 'draft', $7, $8)",
    )
    .bind(id)
    .bind(st.settings.tenant_id)
    .bind(req.name.trim())
    .bind(req.slug.trim())
    .bind(normalize_base_path(&req.base_path))
    .bind(req.version.trim())
    .bind(req.description)
    .bind(req.openapi_spec)
    .execute(&st.db)
    .await
    .map_err(|e| map_unique(e, "an API with this base path and version already exists"))?;

    let row = fetch_api(&st, id).await?;
    Ok((StatusCode::CREATED, Json(row)))
}

pub async fn update_api(
    State(st): State<AppState>,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateApiRequest>,
) -> Api<Json<ApiRow>> {
    if let Some(status) = &req.status {
        if !matches!(status.as_str(), "draft" | "published" | "deprecated") {
            return Err(AppError::BadRequest(
                "status must be draft, published or deprecated".into(),
            ));
        }
    }
    let affected = sqlx::query(
        "UPDATE apis SET
            name = COALESCE($3, name),
            description = COALESCE($4, description),
            status = COALESCE($5, status),
            openapi_spec = COALESCE($6, openapi_spec)
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(st.settings.tenant_id)
    .bind(id)
    .bind(req.name)
    .bind(req.description)
    .bind(req.status)
    .bind(req.openapi_spec)
    .execute(&st.db)
    .await?
    .rows_affected();

    if affected == 0 {
        return Err(AppError::NotFound("api not found".into()));
    }
    Ok(Json(fetch_api(&st, id).await?))
}

pub async fn delete_api(State(st): State<AppState>, Path(id): Path<Uuid>) -> Api<StatusCode> {
    let affected = sqlx::query("DELETE FROM apis WHERE tenant_id = $1 AND id = $2")
        .bind(st.settings.tenant_id)
        .bind(id)
        .execute(&st.db)
        .await?
        .rows_affected();
    if affected == 0 {
        return Err(AppError::NotFound("api not found".into()));
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn fetch_api(st: &AppState, id: Uuid) -> Result<ApiRow, AppError> {
    sqlx::query_as::<_, ApiRow>(
        "SELECT a.id, a.tenant_id, a.name, a.slug, a.base_path, a.version, a.status,
                a.description, a.openapi_spec, a.created_at,
                (SELECT COUNT(*) FROM routes r WHERE r.api_id = a.id) AS route_count
         FROM apis a WHERE a.tenant_id = $1 AND a.id = $2",
    )
    .bind(st.settings.tenant_id)
    .bind(id)
    .fetch_optional(&st.db)
    .await?
    .ok_or_else(|| AppError::NotFound("api not found".into()))
}

// ---------------------------------------------------------------------------
// Routes
// ---------------------------------------------------------------------------
pub async fn list_routes(State(st): State<AppState>) -> Api<Json<Vec<RouteRow>>> {
    let rows = sqlx::query_as::<_, RouteRow>(
        "SELECT id, tenant_id, api_id, path_pattern, methods, upstream_urls, lb_algorithm,
                policy_config, created_at
         FROM routes WHERE tenant_id = $1 ORDER BY created_at DESC",
    )
    .bind(st.settings.tenant_id)
    .fetch_all(&st.db)
    .await?;
    Ok(Json(rows))
}

pub async fn create_route(
    State(st): State<AppState>,
    Path(api_id): Path<Uuid>,
    Json(req): Json<CreateRouteRequest>,
) -> Api<(StatusCode, Json<RouteRow>)> {
    ensure_api_exists(&st, api_id).await?;
    validate_route_input(&st, &req.methods, &req.upstream_urls, &req.policy, &req.lb_algorithm).await?;

    let id = Uuid::now_v7();
    let policy_json = serde_json::to_value(&req.policy).map_err(|e| AppError::Internal(e.to_string()))?;
    let methods: Vec<String> = req.methods.iter().map(|m| m.to_ascii_uppercase()).collect();
    sqlx::query(
        "INSERT INTO routes (id, tenant_id, api_id, path_pattern, methods, upstream_urls, lb_algorithm, policy_config)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(id)
    .bind(st.settings.tenant_id)
    .bind(api_id)
    .bind(normalize_path_pattern(&req.path_pattern))
    .bind(&methods)
    .bind(&req.upstream_urls)
    .bind(&req.lb_algorithm)
    .bind(policy_json)
    .execute(&st.db)
    .await?;

    let row = fetch_route(&st, id).await?;
    Ok((StatusCode::CREATED, Json(row)))
}

pub async fn update_route(
    State(st): State<AppState>,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateRouteRequest>,
) -> Api<Json<RouteRow>> {
    let existing = fetch_route(&st, id).await?;
    let policy = req.policy.unwrap_or_else(|| {
        serde_json::from_value(existing.policy_config.clone()).unwrap_or_default()
    });
    let methods = req.methods.unwrap_or_else(|| existing.methods.clone());
    let upstreams = req
        .upstream_urls
        .unwrap_or_else(|| existing.upstream_urls.clone());
    let lb = req.lb_algorithm.unwrap_or_else(|| existing.lb_algorithm.clone());
    validate_route_input(&st, &methods, &upstreams, &policy, &lb).await?;

    let policy_json = serde_json::to_value(&policy).map_err(|e| AppError::Internal(e.to_string()))?;
    let methods: Vec<String> = methods.iter().map(|m| m.to_ascii_uppercase()).collect();
    let path_pattern = req
        .path_pattern
        .map(|p| normalize_path_pattern(&p))
        .unwrap_or(existing.path_pattern);

    sqlx::query(
        "UPDATE routes SET path_pattern = $3, methods = $4, upstream_urls = $5,
                lb_algorithm = $6, policy_config = $7
         WHERE tenant_id = $1 AND id = $2",
    )
    .bind(st.settings.tenant_id)
    .bind(id)
    .bind(path_pattern)
    .bind(&methods)
    .bind(&upstreams)
    .bind(&lb)
    .bind(policy_json)
    .execute(&st.db)
    .await?;

    Ok(Json(fetch_route(&st, id).await?))
}

pub async fn delete_route(State(st): State<AppState>, Path(id): Path<Uuid>) -> Api<StatusCode> {
    let affected = sqlx::query("DELETE FROM routes WHERE tenant_id = $1 AND id = $2")
        .bind(st.settings.tenant_id)
        .bind(id)
        .execute(&st.db)
        .await?
        .rows_affected();
    if affected == 0 {
        return Err(AppError::NotFound("route not found".into()));
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn fetch_route(st: &AppState, id: Uuid) -> Result<RouteRow, AppError> {
    sqlx::query_as::<_, RouteRow>(
        "SELECT id, tenant_id, api_id, path_pattern, methods, upstream_urls, lb_algorithm,
                policy_config, created_at
         FROM routes WHERE tenant_id = $1 AND id = $2",
    )
    .bind(st.settings.tenant_id)
    .bind(id)
    .fetch_optional(&st.db)
    .await?
    .ok_or_else(|| AppError::NotFound("route not found".into()))
}

async fn ensure_api_exists(st: &AppState, api_id: Uuid) -> Result<(), AppError> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM apis WHERE tenant_id = $1 AND id = $2)",
    )
    .bind(st.settings.tenant_id)
    .bind(api_id)
    .fetch_one(&st.db)
    .await?;
    if exists {
        Ok(())
    } else {
        Err(AppError::NotFound("api not found".into()))
    }
}

async fn validate_route_input(
    st: &AppState,
    methods: &[String],
    upstreams: &[String],
    policy: &RoutePolicy,
    lb: &str,
) -> Result<(), AppError> {
    if methods.is_empty() {
        return Err(AppError::BadRequest("at least one HTTP method is required".into()));
    }
    if upstreams.is_empty() {
        return Err(AppError::BadRequest("at least one upstream URL is required".into()));
    }
    if !matches!(lb, "round_robin" | "least_conn") {
        return Err(AppError::BadRequest("lb_algorithm must be round_robin or least_conn".into()));
    }
    if !matches!(policy.auth_mode.as_str(), "none" | "api_key" | "jwt" | "api_key_or_jwt") {
        return Err(AppError::BadRequest(
            "auth_mode must be none, api_key, jwt or api_key_or_jwt".into(),
        ));
    }
    if policy.requests_per_minute > 1_000_000 {
        return Err(AppError::BadRequest("requests_per_minute is unrealistically high".into()));
    }
    for cidr in policy.ip_allowlist.iter().chain(policy.ip_denylist.iter()) {
        ssrf::validate_cidr(cidr).map_err(AppError::BadRequest)?;
    }
    for name in policy
        .request_set_headers
        .keys()
        .chain(policy.response_set_headers.keys())
    {
        if !is_allowed_header_name(name) {
            return Err(AppError::BadRequest(format!(
                "header `{name}` is reserved or invalid; internal identity headers cannot be overridden"
            )));
        }
    }
    for url in upstreams {
        ssrf::validate_upstream(url, st.settings.allow_private_upstreams)
            .await
            .map_err(AppError::BadRequest)?;
    }
    Ok(())
}

/// Reject header names that would let configuration spoof trusted identity or
/// break framing.
fn is_allowed_header_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    const BLOCKED: &[&str] = &[
        "host",
        "content-length",
        "connection",
        "transfer-encoding",
        "te",
        "upgrade",
        "proxy-authorization",
        "x-tenant-id",
        "x-consumer-id",
        "x-authenticated-scopes",
        "x-api-key",
        "authorization",
    ];
    if BLOCKED.contains(&lower.as_str()) {
        return false;
    }
    !lower.is_empty()
        && lower
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

// ---------------------------------------------------------------------------
// Developers
// ---------------------------------------------------------------------------
pub async fn list_developers(State(st): State<AppState>) -> Api<Json<Vec<DeveloperRow>>> {
    let rows = sqlx::query_as::<_, DeveloperRow>(
        "SELECT id, tenant_id, email, name, created_at FROM developers
         WHERE tenant_id = $1 ORDER BY created_at DESC",
    )
    .bind(st.settings.tenant_id)
    .fetch_all(&st.db)
    .await?;
    Ok(Json(rows))
}

pub async fn create_developer(
    State(st): State<AppState>,
    Json(req): Json<CreateDeveloperRequest>,
) -> Api<(StatusCode, Json<DeveloperRow>)> {
    let email = req.email.trim().to_ascii_lowercase();
    if !email.contains('@') || email.len() < 5 {
        return Err(AppError::BadRequest("a valid email is required".into()));
    }
    if req.name.trim().is_empty() {
        return Err(AppError::BadRequest("name is required".into()));
    }
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO developers (id, tenant_id, email, name) VALUES ($1, $2, $3, $4)",
    )
    .bind(id)
    .bind(st.settings.tenant_id)
    .bind(&email)
    .bind(req.name.trim())
    .execute(&st.db)
    .await
    .map_err(|e| map_unique(e, "a developer with this email already exists"))?;

    let row = sqlx::query_as::<_, DeveloperRow>(
        "SELECT id, tenant_id, email, name, created_at FROM developers WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&st.db)
    .await?;
    Ok((StatusCode::CREATED, Json(row)))
}

// ---------------------------------------------------------------------------
// API Keys
// ---------------------------------------------------------------------------
pub async fn list_keys(State(st): State<AppState>) -> Api<Json<Vec<ApiKeyRow>>> {
    let rows = sqlx::query_as::<_, ApiKeyRow>(
        "SELECT k.id, k.tenant_id, k.developer_id, k.api_id, k.name, k.key_prefix, k.scopes,
                k.rate_limit_rpm, k.request_count, k.last_used_at, k.revoked_at, k.expires_at,
                k.created_at, d.name AS developer_name, a.name AS api_name
         FROM api_keys k
         JOIN developers d ON d.id = k.developer_id
         JOIN apis a ON a.id = k.api_id
         WHERE k.tenant_id = $1
         ORDER BY k.created_at DESC",
    )
    .bind(st.settings.tenant_id)
    .fetch_all(&st.db)
    .await?;
    Ok(Json(rows))
}

pub async fn create_key(
    State(st): State<AppState>,
    Json(req): Json<CreateKeyRequest>,
) -> Api<(StatusCode, Json<CreateKeyResponse>)> {
    ensure_developer(&st, req.developer_id).await?;
    ensure_api_exists(&st, req.api_id).await?;

    let generated = generate_api_key(&st.settings.api_key_pepper);
    let id = Uuid::now_v7();
    let expires_at = req
        .expires_in_days
        .map(|d| Utc::now() + Duration::days(d.clamp(1, 3650)));

    sqlx::query(
        "INSERT INTO api_keys (id, tenant_id, developer_id, api_id, name, key_prefix, key_hash,
                scopes, rate_limit_rpm, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(id)
    .bind(st.settings.tenant_id)
    .bind(req.developer_id)
    .bind(req.api_id)
    .bind(req.name.trim())
    .bind(&generated.prefix)
    .bind(&generated.hash)
    .bind(&req.scopes)
    .bind(req.rate_limit_rpm as i32)
    .bind(expires_at)
    .execute(&st.db)
    .await?;

    let record = fetch_key(&st, id).await?;
    // Keys are enforced by the data plane's in-memory snapshot, so a freshly
    // issued key must be distributed before it can authenticate. Publishing here
    // keeps issuance a single, coherent operation for the caller.
    let _ = config_compiler::compile_and_publish(&st, st.settings.tenant_id).await;
    let response = CreateKeyResponse {
        id,
        key: generated.raw,
        key_prefix: generated.prefix,
        warning: "Copy this key now. It is shown only once and cannot be recovered.",
        record,
    };
    Ok((StatusCode::CREATED, Json(response)))
}

/// Rotate = revoke the old key + issue a replacement in one transaction.
pub async fn rotate_key(
    State(st): State<AppState>,
    Path(id): Path<Uuid>,
    Json(req): Json<RotateKeyRequest>,
) -> Api<(StatusCode, Json<CreateKeyResponse>)> {
    let existing = fetch_key(&st, id).await?;
    if existing.revoked_at.is_some() {
        return Err(AppError::Conflict("cannot rotate a revoked key".into()));
    }

    let generated = generate_api_key(&st.settings.api_key_pepper);
    let new_id = Uuid::now_v7();
    let mut tx = st.db.begin().await?;

    sqlx::query("UPDATE api_keys SET revoked_at = NOW() WHERE tenant_id = $1 AND id = $2")
        .bind(st.settings.tenant_id)
        .bind(id)
        .execute(&mut *tx)
        .await?;

    sqlx::query(
        "INSERT INTO api_keys (id, tenant_id, developer_id, api_id, name, key_prefix, key_hash,
                scopes, rate_limit_rpm, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(new_id)
    .bind(st.settings.tenant_id)
    .bind(existing.developer_id)
    .bind(existing.api_id)
    .bind(req.name.trim())
    .bind(&generated.prefix)
    .bind(&generated.hash)
    .bind(&existing.scopes)
    .bind(existing.rate_limit_rpm)
    .bind(existing.expires_at)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    config_compiler::publish_key_revoked(st.nats.clone(), id, existing.key_prefix.clone()).await;
    // Distribute the replacement key so it works immediately.
    let _ = config_compiler::compile_and_publish(&st, st.settings.tenant_id).await;

    let record = fetch_key(&st, new_id).await?;
    Ok((
        StatusCode::CREATED,
        Json(CreateKeyResponse {
            id: new_id,
            key: generated.raw,
            key_prefix: generated.prefix,
            warning: "Rotation complete. Store the new key now; the old key is revoked.",
            record,
        }),
    ))
}

pub async fn revoke_key(State(st): State<AppState>, Path(id): Path<Uuid>) -> Api<StatusCode> {
    let row = sqlx::query_as::<_, (String,)>(
        "UPDATE api_keys SET revoked_at = NOW()
         WHERE tenant_id = $1 AND id = $2 AND revoked_at IS NULL
         RETURNING key_prefix",
    )
    .bind(st.settings.tenant_id)
    .bind(id)
    .fetch_optional(&st.db)
    .await?;

    let Some((prefix,)) = row else {
        return Err(AppError::NotFound("active key not found".into()));
    };
    config_compiler::publish_key_revoked(st.nats.clone(), id, prefix).await;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete_key(State(st): State<AppState>, Path(id): Path<Uuid>) -> Api<StatusCode> {
    let affected = sqlx::query("DELETE FROM api_keys WHERE tenant_id = $1 AND id = $2")
        .bind(st.settings.tenant_id)
        .bind(id)
        .execute(&st.db)
        .await?
        .rows_affected();
    if affected == 0 {
        return Err(AppError::NotFound("key not found".into()));
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn fetch_key(st: &AppState, id: Uuid) -> Result<ApiKeyRow, AppError> {
    sqlx::query_as::<_, ApiKeyRow>(
        "SELECT k.id, k.tenant_id, k.developer_id, k.api_id, k.name, k.key_prefix, k.scopes,
                k.rate_limit_rpm, k.request_count, k.last_used_at, k.revoked_at, k.expires_at,
                k.created_at, d.name AS developer_name, a.name AS api_name
         FROM api_keys k
         JOIN developers d ON d.id = k.developer_id
         JOIN apis a ON a.id = k.api_id
         WHERE k.tenant_id = $1 AND k.id = $2",
    )
    .bind(st.settings.tenant_id)
    .bind(id)
    .fetch_optional(&st.db)
    .await?
    .ok_or_else(|| AppError::NotFound("key not found".into()))
}

async fn ensure_developer(st: &AppState, id: Uuid) -> Result<(), AppError> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM developers WHERE tenant_id = $1 AND id = $2)",
    )
    .bind(st.settings.tenant_id)
    .bind(id)
    .fetch_one(&st.db)
    .await?;
    if exists {
        Ok(())
    } else {
        Err(AppError::NotFound("developer not found".into()))
    }
}

// ---------------------------------------------------------------------------
// Subscriptions
// ---------------------------------------------------------------------------
pub async fn list_subscriptions(State(st): State<AppState>) -> Api<Json<Vec<SubscriptionRow>>> {
    let rows = sqlx::query_as::<_, SubscriptionRow>(
        "SELECT s.id, s.tenant_id, s.developer_id, s.api_id, s.plan, s.monthly_quota, s.created_at,
                a.name AS api_name, a.version AS api_version
         FROM subscriptions s JOIN apis a ON a.id = s.api_id
         WHERE s.tenant_id = $1 ORDER BY s.created_at DESC",
    )
    .bind(st.settings.tenant_id)
    .fetch_all(&st.db)
    .await?;
    Ok(Json(rows))
}

pub async fn create_subscription(
    State(st): State<AppState>,
    Json(req): Json<CreateSubscriptionRequest>,
) -> Api<(StatusCode, Json<SubscriptionRow>)> {
    ensure_developer(&st, req.developer_id).await?;
    ensure_api_exists(&st, req.api_id).await?;
    let quota = match req.plan.as_str() {
        "growth" => 5_000_000,
        "enterprise" => 0,
        _ => 100_000,
    };
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO subscriptions (id, tenant_id, developer_id, api_id, plan, monthly_quota)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id)
    .bind(st.settings.tenant_id)
    .bind(req.developer_id)
    .bind(req.api_id)
    .bind(&req.plan)
    .bind(quota)
    .execute(&st.db)
    .await
    .map_err(|e| map_unique(e, "developer is already subscribed to this API"))?;

    let row = sqlx::query_as::<_, SubscriptionRow>(
        "SELECT s.id, s.tenant_id, s.developer_id, s.api_id, s.plan, s.monthly_quota, s.created_at,
                a.name AS api_name, a.version AS api_version
         FROM subscriptions s JOIN apis a ON a.id = s.api_id WHERE s.id = $1",
    )
    .bind(id)
    .fetch_one(&st.db)
    .await?;
    Ok((StatusCode::CREATED, Json(row)))
}

pub async fn delete_subscription(State(st): State<AppState>, Path(id): Path<Uuid>) -> Api<StatusCode> {
    let affected = sqlx::query("DELETE FROM subscriptions WHERE tenant_id = $1 AND id = $2")
        .bind(st.settings.tenant_id)
        .bind(id)
        .execute(&st.db)
        .await?
        .rows_affected();
    if affected == 0 {
        return Err(AppError::NotFound("subscription not found".into()));
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Config lifecycle
// ---------------------------------------------------------------------------
pub async fn publish_config(State(st): State<AppState>) -> Api<Json<PublishResponse>> {
    // Local MVP: the publishing principal is the tenant itself. Production
    // would carry an authenticated admin subject here.
    let snapshot = config_compiler::compile_and_publish(&st, st.settings.tenant_id).await?;
    Ok(Json(PublishResponse {
        config_version: snapshot.config_version,
        published_at: snapshot.timestamp,
        routes: snapshot.routes.len(),
        api_keys: snapshot.api_keys.len(),
    }))
}

pub async fn config_status(State(st): State<AppState>) -> Api<Json<ConfigStatusResponse>> {
    let latest: Option<(i64, chrono::DateTime<Utc>, Uuid)> = sqlx::query_as(
        "SELECT version, published_at, published_by FROM config_versions
         WHERE tenant_id = $1 ORDER BY version DESC LIMIT 1",
    )
    .bind(st.settings.tenant_id)
    .fetch_optional(&st.db)
    .await?;

    let route_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM routes WHERE tenant_id = $1")
        .bind(st.settings.tenant_id)
        .fetch_one(&st.db)
        .await?;

    let stale_drafts: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM apis WHERE tenant_id = $1 AND status = 'draft')",
    )
    .bind(st.settings.tenant_id)
    .fetch_one(&st.db)
    .await?;

    Ok(Json(ConfigStatusResponse {
        latest_version: latest.as_ref().map(|l| l.0).unwrap_or(0),
        published_at: latest.as_ref().map(|l| l.1),
        published_by: latest.map(|l| l.2),
        stale_drafts,
        route_count,
    }))
}

/// Internal endpoint consumed by the data plane at startup/reconnect.
pub async fn bootstrap_snapshot(State(st): State<AppState>) -> Api<Json<serde_json::Value>> {
    let row: Option<(serde_json::Value,)> = sqlx::query_as(
        "SELECT snapshot FROM config_versions WHERE tenant_id = $1
         ORDER BY version DESC LIMIT 1",
    )
    .bind(st.settings.tenant_id)
    .fetch_optional(&st.db)
    .await?;

    match row {
        Some((snapshot,)) => Ok(Json(snapshot)),
        None => Err(AppError::NotFound("no configuration published yet".into())),
    }
}

// ---------------------------------------------------------------------------
// Validation helpers
// ---------------------------------------------------------------------------
fn validate_slug(slug: &str) -> Result<(), AppError> {
    let ok = !slug.is_empty()
        && slug.len() <= 64
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(AppError::BadRequest(
            "slug must be lowercase alphanumeric with dashes (max 64 chars)".into(),
        ))
    }
}

fn validate_base_path(path: &str) -> Result<(), AppError> {
    if !path.starts_with('/') || path.contains("..") || path.contains(' ') {
        return Err(AppError::BadRequest(
            "base_path must start with '/' and contain no spaces or '..'".into(),
        ));
    }
    Ok(())
}

fn normalize_base_path(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

fn normalize_path_pattern(pattern: &str) -> String {
    let trimmed = pattern.trim().trim_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        format!("/{trimmed}")
    }
}

// ---------------------------------------------------------------------------
// Query params
// ---------------------------------------------------------------------------
#[derive(Debug, Deserialize)]
pub struct WaitQuery {
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

#[allow(dead_code)]
pub type HeaderMapResult = BTreeMap<String, String>;
