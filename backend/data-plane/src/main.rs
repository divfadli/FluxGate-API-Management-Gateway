//! FluxGate data plane: reverse proxy, policy enforcement, Prometheus metrics.
//!
//! Endpoints:
//! - `GET /metrics`  (Prometheus text exposition, never proxied)
//! - `GET /healthz`  (liveness + config version)
//! - everything else is routed through the gateway pipeline

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use bytes::Bytes;
use http::{HeaderValue, Request, Response, StatusCode};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as ConnBuilder;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

use fluxgate_data_plane::config_sync::{self as config_sync_mod, ConfigSync, ConfigSyncConfig};
use fluxgate_data_plane::metrics::Metrics;
use fluxgate_data_plane::proxy::{Gateway, ResBody};
use fluxgate_data_plane::state::AppState;

#[derive(Clone)]
struct Settings {
    listen: SocketAddr,
    control_plane_url: String,
    nats_url: String,
    redis_url: String,
    api_key_pepper: String,
    allow_private_upstreams: bool,
    cors_allow_origin: String,
}

impl Settings {
    fn from_env() -> anyhow::Result<Self> {
        let listen = std::env::var("DP_LISTEN")
            .unwrap_or_else(|_| "0.0.0.0:8080".into())
            .parse()
            .context("DP_LISTEN must be a socket address")?;
        let control_plane_url = std::env::var("CONTROL_PLANE_URL")
            .unwrap_or_else(|_| "http://localhost:8081".into());
        let nats_url = std::env::var("NATS_URL").unwrap_or_else(|_| "nats://localhost:4222".into());
        let redis_url =
            std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://localhost:6379".into());
        let api_key_pepper = std::env::var("API_KEY_PEPPER").unwrap_or_else(|_| {
            tracing::warn!("API_KEY_PEPPER unset; using insecure local default");
            "dev-pepper-change-me".to_string()
        });
        let allow_private_upstreams = std::env::var("LOCAL_DEV_ALLOW_PRIVATE_UPSTREAMS")
            .map(|v| v == "true" || v == "1")
            .unwrap_or(true);
        let cors_allow_origin = std::env::var("CORS_ALLOW_ORIGIN")
            .unwrap_or_else(|_| "http://localhost:3000".into());
        Ok(Self {
            listen,
            control_plane_url,
            nats_url,
            redis_url,
            api_key_pepper,
            allow_private_upstreams,
            cors_allow_origin,
        })
    }
}

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "fluxgate_data_plane=info,info".into());
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_target(false))
        .try_init();
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_tracing();
    let settings = Settings::from_env()?;

    if !settings.allow_private_upstreams {
        tracing::info!("LOCAL_DEV_ALLOW_PRIVATE_UPSTREAMS disabled: private upstream targets rejected");
    }

    let metrics = Arc::new(Metrics::new());
    metrics.preinitialise();
    let state = Arc::new(AppState::new(metrics.clone(), settings.allow_private_upstreams));

    // ---- Redis connection (rate limiting + cache) -------------------------
    spawn_redis_connector(state.clone(), settings.redis_url.clone());

    // ---- NATS config sync + bootstrap reconcile ---------------------------
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let sync = Arc::new(ConfigSync::new(
        ConfigSyncConfig {
            bootstrap_url: format!("{}/api/v1/bootstrap-snapshot", settings.control_plane_url.trim_end_matches('/')),
            nats_url: settings.nats_url.clone(),
            pepper: settings.api_key_pepper.clone(),
            interval: Duration::from_secs(5),
        },
        state.clone(),
    ));
    {
        let sync = sync.clone();
        let rx = shutdown_rx.clone();
        tokio::spawn(async move { sync.run(rx).await; });
    }
    {
        let st = state.clone();
        let rx = shutdown_rx.clone();
        tokio::spawn(async move { config_sync_mod::run_gauge_refresher(st, rx).await; });
    }

    // ---- HTTP server ------------------------------------------------------
    let listener = TcpListener::bind(settings.listen)
        .await
        .with_context(|| format!("failed to bind {}", settings.listen))?;
    tracing::info!(addr = %settings.listen, "FluxGate data plane listening");

    let pepper = settings.api_key_pepper.clone();
    let allow_origin = Arc::new(settings.cors_allow_origin.clone());
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(pair) => pair,
            Err(e) => {
                tracing::warn!(error = %e, "accept failed");
                continue;
            }
        };
        let state = state.clone();
        let pepper = pepper.clone();
        let allow_origin = allow_origin.clone();
        tokio::spawn(async move {
            let io = TokioIo::new(stream);
            let service = service_fn(move |req: Request<Incoming>| {
                let state = state.clone();
                let pepper = pepper.clone();
                let allow_origin = allow_origin.clone();
                async move {
                    let response = dispatch(state, pepper, peer, allow_origin, req).await;
                    Ok::<_, hyper::Error>(response)
                }
            });
            // Connection upgrades (h2/h1) auto-negotiated; a failed connection
            // only affects the client that opened it.
            if let Err(e) = ConnBuilder::new(TokioExecutor::new())
                .serve_connection_with_upgrades(io, service)
                .await
            {
                tracing::debug!(error = %e, "connection closed with error");
            }
        });
    }

    #[allow(unreachable_code)]
    {
        let _ = shutdown_tx.send(true);
        Ok(())
    }
}

async fn dispatch(
    state: Arc<AppState>,
    pepper: String,
    peer: SocketAddr,
    allow_origin: Arc<String>,
    req: Request<Incoming>,
) -> Response<ResBody> {
    let path = req.uri().path().to_string();

    // Local console (browser) reads /metrics and drives the playground, so the
    // gateway must speak CORS. Only the configured origin is allowed; credentials
    // travel as explicit headers, never as cookies.
    let origin = req
        .headers()
        .get(http::header::ORIGIN)
        .and_then(|v| v.to_str().ok());
    let cors_ok = origin.map(|o| o == allow_origin.as_str()).unwrap_or(false);

    if req.method() == http::Method::OPTIONS {
        let mut resp = Response::new(Full::new(Bytes::new()));
        *resp.status_mut() = StatusCode::NO_CONTENT;
        if cors_ok {
            apply_cors(resp.headers_mut(), allow_origin.as_str());
        }
        return resp;
    }

    let mut response = if path == "/metrics" {
        text_response(StatusCode::OK, state.metrics.render(), "text/plain; version=0.0.4")
    } else if path == "/healthz" || path == "/livez" {
        let body = serde_json::json!({
            "status": "ok",
            "config_version": state.snapshot().version,
            "nats_connected": state.metrics.nats_connected.get() > 0.5,
        });
        let mut resp = Response::new(Full::new(Bytes::from(body.to_string())));
        resp.headers_mut().insert(
            http::header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        resp
    } else {
        Gateway::new(state, pepper, peer).handle(req).await
    };

    if cors_ok {
        apply_cors(response.headers_mut(), allow_origin.as_str());
    }
    response
}

/// Append CORS response headers for the single allowed console origin.
fn apply_cors(headers: &mut http::HeaderMap, origin: &str) {
    if let Ok(v) = HeaderValue::from_str(origin) {
        headers.insert(http::header::ACCESS_CONTROL_ALLOW_ORIGIN, v);
    }
    headers.insert(
        http::header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET,POST,PUT,PATCH,DELETE,OPTIONS"),
    );
    headers.insert(
        http::header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("content-type,x-api-key,authorization,accept"),
    );
    headers.insert(
        http::header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static(
            "x-request-id,x-cache,x-ratelimit-remaining,retry-after,x-fluxgate-upstream,x-fluxgate-route,x-fluxgate-config-version",
        ),
    );
    headers.insert(
        http::header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static("600"),
    );
}

fn text_response(status: StatusCode, body: String, content_type: &str) -> Response<ResBody> {
    let mut resp = Response::new(Full::new(Bytes::from(body)));
    *resp.status_mut() = status;
    if let Ok(v) = HeaderValue::from_str(content_type) {
        resp.headers_mut().insert(http::header::CONTENT_TYPE, v);
    }
    resp
}

/// Continuously (re)connect Redis with capped backoff; the gateway fails
/// closed on rate-limit when the connection is absent.
fn spawn_redis_connector(state: Arc<AppState>, redis_url: String) {
    tokio::spawn(async move {
        let client = match redis::Client::open(redis_url.clone()) {
            Ok(c) => c,
            Err(e) => {
                tracing::error!(error = %e, "invalid REDIS_URL");
                return;
            }
        };
        let mut backoff = Duration::from_millis(500);
        loop {
            if state.redis_conn().await.is_some() {
                tokio::time::sleep(Duration::from_secs(30)).await;
                continue;
            }
            match client.get_connection_manager().await {
                Ok(mgr) => {
                    tracing::info!(url = %redis_url, "connected to Redis");
                    state.set_redis(mgr).await;
                    backoff = Duration::from_millis(500);
                }
                Err(e) => {
                    tracing::warn!(error = %e, retry_in_ms = backoff.as_millis(), "Redis unavailable; retrying");
                    tokio::time::sleep(backoff).await;
                    backoff = (backoff * 2).min(Duration::from_secs(10));
                }
            }
        }
    });
}

#[allow(dead_code)]
fn _unused() {}
