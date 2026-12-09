//! FluxGate control plane: management REST API + config distribution.

mod api_keys;
mod config_compiler;
mod handlers;
mod models;
mod ssrf;
mod state;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use axum::http::{header, Method};
use axum::routing::{delete, get, post, put};
use axum::Router;
use sqlx::postgres::PgPoolOptions;
use tokio::net::TcpListener;
use tokio::sync::RwLock;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::trace::TraceLayer;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};
use uuid::Uuid;

use crate::state::{AppState, Settings};

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "fluxgate_control_plane=info,tower_http=info,info".into());
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_target(false))
        .try_init();
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_tracing();

    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://fluxgate:fluxgate@localhost:5432/fluxgate".into());
    let listen: SocketAddr = std::env::var("CP_LISTEN")
        .unwrap_or_else(|_| "0.0.0.0:8081".into())
        .parse()
        .context("CP_LISTEN must be a socket address")?;
    let nats_url = std::env::var("NATS_URL").unwrap_or_else(|_| "nats://localhost:4222".into());
    let api_key_pepper = std::env::var("API_KEY_PEPPER").unwrap_or_else(|_| {
        tracing::warn!("API_KEY_PEPPER unset; using insecure local default");
        "dev-pepper-change-me".to_string()
    });
    let data_plane_url =
        std::env::var("DATA_PLANE_URL").unwrap_or_else(|_| "http://localhost:8080".into());
    let allow_private_upstreams = std::env::var("LOCAL_DEV_ALLOW_PRIVATE_UPSTREAMS")
        .map(|v| v == "true" || v == "1")
        .unwrap_or(true);
    let cors_allow_origin =
        std::env::var("CORS_ALLOW_ORIGIN").unwrap_or_else(|_| "http://localhost:3000".into());

    // ---- Database --------------------------------------------------------
    let db = connect_with_retry(&database_url).await?;
    sqlx::migrate!("./migrations")
        .run(&db)
        .await
        .context("failed to run migrations")?;
    tracing::info!("database ready, migrations applied");

    let tenant_id = ensure_local_tenant(&db).await?;
    tracing::info!(%tenant_id, "local tenant ready");

    // ---- NATS (optional at boot; retried in background) ------------------
    let nats: Arc<RwLock<Option<async_nats::Client>>> = Arc::new(RwLock::new(None));
    spawn_nats_connector(nats.clone(), nats_url.clone());

    let settings = Arc::new(Settings {
        tenant_id,
        api_key_pepper,
        nats_url,
        data_plane_url,
        allow_private_upstreams,
        cors_allow_origin: cors_allow_origin.clone(),
    });

    let state = AppState { db, nats, settings };

    // ---- Router ----------------------------------------------------------
    let cors = build_cors(&cors_allow_origin);
    let app = Router::new()
        .route("/healthz", get(healthz))
        .route("/api/v1/tenant", get(handlers::get_tenant))
        .route("/api/v1/overview", get(handlers::overview))
        .route("/api/v1/apis", get(handlers::list_apis).post(handlers::create_api))
        .route(
            "/api/v1/apis/:id",
            get(handlers::get_api)
                .put(handlers::update_api)
                .patch(handlers::update_api)
                .delete(handlers::delete_api),
        )
        .route("/api/v1/apis/:id/routes", post(handlers::create_route))
        .route("/api/v1/routes", get(handlers::list_routes))
        .route(
            "/api/v1/routes/:id",
            put(handlers::update_route)
                .patch(handlers::update_route)
                .delete(handlers::delete_route),
        )
        .route(
            "/api/v1/developers",
            get(handlers::list_developers).post(handlers::create_developer),
        )
        .route("/api/v1/keys", get(handlers::list_keys).post(handlers::create_key))
        .route("/api/v1/keys/:id", delete(handlers::delete_key))
        .route("/api/v1/keys/:id/revoke", post(handlers::revoke_key))
        .route("/api/v1/keys/:id/rotate", post(handlers::rotate_key))
        .route(
            "/api/v1/subscriptions",
            get(handlers::list_subscriptions).post(handlers::create_subscription),
        )
        .route(
            "/api/v1/subscriptions/:id",
            delete(handlers::delete_subscription),
        )
        .route("/api/v1/config/publish", post(handlers::publish_config))
        .route("/api/v1/config/status", get(handlers::config_status))
        .route("/api/v1/bootstrap-snapshot", get(handlers::bootstrap_snapshot))
        .fallback(not_found)
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state);

    let listener = TcpListener::bind(listen)
        .await
        .with_context(|| format!("failed to bind {listen}"))?;
    tracing::info!(%listen, "FluxGate control plane listening");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("server error")?;
    Ok(())
}

async fn healthz() -> axum::Json<serde_json::Value> {
    axum::Json(serde_json::json!({ "status": "ok", "service": "fluxgate-control-plane" }))
}

async fn not_found(method: Method, uri: axum::http::Uri) -> (axum::http::StatusCode, axum::Json<serde_json::Value>) {
    (
        axum::http::StatusCode::NOT_FOUND,
        axum::Json(serde_json::json!({
            "error": { "code": "not_found", "message": format!("no route for {method} {}", uri.path()) }
        })),
    )
}

fn build_cors(allow_origin: &str) -> CorsLayer {
    let origin = allow_origin
        .parse::<axum::http::HeaderValue>()
        .unwrap_or_else(|_| axum::http::HeaderValue::from_static("http://localhost:3000"));
    CorsLayer::new()
        .allow_origin(AllowOrigin::list([origin]))
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([
            header::CONTENT_TYPE,
            header::AUTHORIZATION,
            header::ACCEPT,
        ])
        .allow_credentials(false)
}

async fn connect_with_retry(database_url: &str) -> anyhow::Result<sqlx::PgPool> {
    let mut backoff = Duration::from_millis(500);
    for attempt in 1..=30 {
        match PgPoolOptions::new()
            .max_connections(10)
            .acquire_timeout(Duration::from_secs(5))
            .connect(database_url)
            .await
        {
            Ok(pool) => return Ok(pool),
            Err(e) => {
                tracing::warn!(attempt, error = %e, "database not ready; retrying");
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(5));
            }
        }
    }
    anyhow::bail!("could not connect to database after retries")
}

/// Local MVP uses a single well-known tenant id so every plane agrees.
async fn ensure_local_tenant(db: &sqlx::PgPool) -> anyhow::Result<Uuid> {
    let tenant_id = std::env::var("TENANT_ID")
        .ok()
        .and_then(|v| Uuid::parse_str(&v).ok())
        .unwrap_or_else(|| Uuid::parse_str("11111111-2222-3333-4444-555555555555").unwrap());
    sqlx::query(
        "INSERT INTO tenants (id, name, plan_tier)
         VALUES ($1, 'FluxGate Local Dev', 'growth')
         ON CONFLICT (id) DO NOTHING",
    )
    .bind(tenant_id)
    .execute(db)
    .await?;
    Ok(tenant_id)
}

fn spawn_nats_connector(nats: Arc<RwLock<Option<async_nats::Client>>>, nats_url: String) {
    tokio::spawn(async move {
        let mut backoff = Duration::from_millis(500);
        loop {
            {
                let guard = nats.read().await;
                if guard.as_ref().map(|c| c.connection_state() == async_nats::connection::State::Connected).unwrap_or(false) {
                    drop(guard);
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    continue;
                }
            }
            match async_nats::connect(&nats_url).await {
                Ok(client) => {
                    tracing::info!(%nats_url, "connected to NATS");
                    *nats.write().await = Some(client);
                    backoff = Duration::from_millis(500);
                }
                Err(e) => {
                    tracing::warn!(error = %e, retry_in_ms = backoff.as_millis(), "NATS unavailable; retrying");
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(Duration::from_secs(10));
                }
            }
        }
    });
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("shutdown signal received");
}
