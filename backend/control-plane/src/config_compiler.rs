//! Snapshot compilation + NATS publishing.
//!
//! `publish` compiles every published API + route + active key for the tenant
//! into a `GatewaySnapshot`, persists it as a new `config_versions` row, then
//! broadcasts it. The data plane swaps in the new config atomically.

use std::sync::Arc;

use chrono::Utc;
use fluxgate_shared::{
    subjects, ApiKeyRecord, CachePolicy, CircuitBreakerPolicy, GatewaySnapshot, HeaderTransform,
    LbAlgorithm, Method, RateLimitPolicy, RouteConfig,
};
use sqlx::PgPool;
use uuid::Uuid;

use crate::models::{RoutePolicy, RouteRow};
use crate::state::{AppError, AppState, Settings};

struct ApiMeta {
    id: Uuid,
    name: String,
    version: String,
    base_path: String,
}

/// Compile the current database state into a gateway snapshot and persist it.
pub async fn compile_and_publish(
    state: &AppState,
    published_by: Uuid,
) -> Result<GatewaySnapshot, AppError> {
    let tenant_id = state.settings.tenant_id;
    let snapshot = compile_snapshot(&state.db, &state.settings, tenant_id).await?;

    sqlx::query(
        "INSERT INTO config_versions (tenant_id, snapshot, published_by) VALUES ($1, $2, $3)",
    )
    .bind(tenant_id)
    .bind(serde_json::to_value(&snapshot).map_err(|e| AppError::Internal(e.to_string()))?)
    .bind(published_by)
    .execute(&state.db)
    .await?;

    // Fire-and-forget publish; NATS outages don't fail the API call because the
    // snapshot is already durable and the data plane reconciles via bootstrap.
    publish_snapshot(state.nats.clone(), &snapshot).await;

    Ok(snapshot)
}

async fn compile_snapshot(
    db: &PgPool,
    settings: &Arc<Settings>,
    tenant_id: Uuid,
) -> Result<GatewaySnapshot, AppError> {
    let apis: Vec<ApiMeta> = sqlx::query_as::<_, (Uuid, String, String, String)>(
        "SELECT id, name, version, base_path FROM apis
         WHERE tenant_id = $1 AND status = 'published'",
    )
    .bind(tenant_id)
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|(id, name, version, base_path)| ApiMeta { id, name, version, base_path })
    .collect();

    let api_index: std::collections::HashMap<Uuid, &ApiMeta> =
        apis.iter().map(|a| (a.id, a)).collect();

    let routes: Vec<RouteRow> = sqlx::query_as::<_, RouteRow>(
        "SELECT id, tenant_id, api_id, path_pattern, methods, upstream_urls, lb_algorithm,
                policy_config, created_at
         FROM routes WHERE tenant_id = $1",
    )
    .bind(tenant_id)
    .fetch_all(db)
    .await?;

    let mut compiled_routes = Vec::new();
    for row in routes {
        let Some(api) = api_index.get(&row.api_id) else {
            // Route belongs to a draft/deprecated API — not served.
            continue;
        };
        let policy: RoutePolicy = serde_json::from_value(row.policy_config.clone())
            .unwrap_or_default();
        let path_pattern = row.path_pattern.trim();
        let path_pattern = if path_pattern.is_empty() || path_pattern == "/" {
            String::new()
        } else {
            format!("/{}", path_pattern.trim_matches('/'))
        };
        let base = api.base_path.trim_end_matches('/');
        let path_prefix = format!("{}{}", base, path_pattern);

        let methods = row
            .methods
            .iter()
            .filter_map(|m| parse_method(m))
            .collect::<Vec<_>>();
        if methods.is_empty() {
            continue;
        }

        compiled_routes.push(RouteConfig {
            route_id: row.id,
            tenant_id,
            api_id: row.api_id,
            api_name: api.name.clone(),
            api_version: api.version.clone(),
            host: None,
            path_prefix,
            methods,
            upstreams: row.upstream_urls,
            lb_algorithm: parse_lb(&row.lb_algorithm),
            auth_mode: policy.auth_mode,
            rate_limit: RateLimitPolicy {
                requests_per_minute: policy.requests_per_minute,
                burst: policy.burst,
                fail_closed: policy.fail_closed,
            },
            ip_allowlist: policy.ip_allowlist,
            ip_denylist: policy.ip_denylist,
            strip_prefix: policy.strip_prefix,
            rewrite_prefix: policy.rewrite_prefix,
            cache: CachePolicy {
                enabled: policy.cache_enabled,
                ttl_seconds: policy.cache_ttl_seconds,
            },
            circuit_breaker: CircuitBreakerPolicy {
                failure_threshold: policy.cb_failure_threshold,
                open_cooldown_seconds: policy.cb_cooldown_seconds,
                half_open_max_probes: 2,
                enabled: policy.circuit_breaker_enabled,
            },
            request_transform: HeaderTransform {
                set: policy.request_set_headers,
                remove: policy.request_remove_headers,
            },
            response_transform: HeaderTransform {
                set: policy.response_set_headers,
                remove: Vec::new(),
            },
            jwt: policy.jwt,
        });
    }

    let keys: Vec<ApiKeyRecord> = sqlx::query_as::<_, (Uuid, Uuid, Uuid, Uuid, String, String, Vec<String>, i32, Option<chrono::DateTime<Utc>>)>(
        "SELECT id, tenant_id, developer_id, api_id, key_prefix, key_hash, scopes,
                rate_limit_rpm, expires_at
         FROM api_keys WHERE tenant_id = $1 AND revoked_at IS NULL",
    )
    .bind(tenant_id)
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|(id, tenant_id, developer_id, api_id, key_prefix, key_hash, scopes, rpm, expires_at)| {
        ApiKeyRecord {
            key_id: id,
            tenant_id,
            developer_id,
            api_id,
            key_prefix,
            key_hash,
            scopes,
            rate_limit_rpm: Some(rpm.max(0) as u32),
            revoked: false,
            expires_at,
        }
    })
    .collect();

    let latest: i64 = sqlx::query_scalar::<_, i64>(
        "SELECT COALESCE(MAX(version), 0) FROM config_versions WHERE tenant_id = $1",
    )
    .bind(tenant_id)
    .fetch_one(db)
    .await?;

    let _ = &settings.api_key_pepper; // pepper is applied at issuance; hashes travel as-is

    Ok(GatewaySnapshot {
        event_type: "CONFIG_PUBLISHED".to_string(),
        config_version: latest + 1,
        timestamp: Utc::now(),
        routes: compiled_routes,
        api_keys: keys,
        jwt: None,
    })
}

async fn publish_snapshot(nats: Arc<tokio::sync::RwLock<Option<async_nats::Client>>>, snapshot: &GatewaySnapshot) {
    let guard = nats.read().await;
    let Some(client) = guard.as_ref() else {
        tracing::warn!("NATS not connected; snapshot persisted but not broadcast");
        return;
    };
    match serde_json::to_vec(snapshot) {
        Ok(payload) => {
            if let Err(e) = client
                .publish(subjects::CONFIG_UPDATED, payload.into())
                .await
            {
                tracing::error!(error = %e, "failed to publish config update");
            } else {
                tracing::info!(version = snapshot.config_version, "published config update");
            }
        }
        Err(e) => tracing::error!(error = %e, "failed to serialize snapshot"),
    }
}

pub async fn publish_key_revoked(
    nats: Arc<tokio::sync::RwLock<Option<async_nats::Client>>>,
    key_id: Uuid,
    key_prefix: String,
) {
    let event = fluxgate_shared::KeyRevokedEvent {
        event_type: "KEY_REVOKED".to_string(),
        key_id,
        key_prefix: Some(key_prefix),
        timestamp: Utc::now(),
    };
    let guard = nats.read().await;
    if let Some(client) = guard.as_ref() {
        if let Ok(payload) = serde_json::to_vec(&event) {
            if let Err(e) = client
                .publish(subjects::KEY_REVOKED, payload.into())
                .await
            {
                tracing::error!(error = %e, "failed to publish key revocation");
            }
        }
    }
}

pub async fn publish_ip_blocked(
    nats: Arc<tokio::sync::RwLock<Option<async_nats::Client>>>,
    tenant_id: Uuid,
    ip: String,
) {
    let event = fluxgate_shared::IpBlockedEvent {
        event_type: "IP_BLOCKED".to_string(),
        tenant_id,
        ip,
        timestamp: Utc::now(),
    };
    let guard = nats.read().await;
    if let Some(client) = guard.as_ref() {
        if let Ok(payload) = serde_json::to_vec(&event) {
            if let Err(e) = client
                .publish(subjects::IP_BLOCKED, payload.into())
                .await
            {
                tracing::error!(error = %e, "failed to publish ip block");
            }
        }
    }
}

fn parse_method(raw: &str) -> Option<Method> {
    match raw.trim().to_ascii_uppercase().as_str() {
        "GET" => Some(Method::Get),
        "POST" => Some(Method::Post),
        "PUT" => Some(Method::Put),
        "PATCH" => Some(Method::Patch),
        "DELETE" => Some(Method::Delete),
        "HEAD" => Some(Method::Head),
        "OPTIONS" => Some(Method::Options),
        _ => None,
    }
}

fn parse_lb(raw: &str) -> LbAlgorithm {
    match raw {
        "least_conn" => LbAlgorithm::LeastConn,
        _ => LbAlgorithm::RoundRobin,
    }
}
