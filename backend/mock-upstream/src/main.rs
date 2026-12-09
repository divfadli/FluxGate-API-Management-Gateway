//! Minimal, deterministic mock upstream for local gateway testing.
//!
//! - `PORT`                listen port (default 9001)
//! - `SERVICE_NAME`        identifier echoed in responses
//! - `SLOW_MS`             artificial latency per request
//! - `FAIL_RATE_PERCENT`   random 5xx injection for circuit-breaker tests
//!
//! Routes:
//! - `GET|POST /`          echoes method, path, query, injected headers, body
//! - `GET /health`         liveness
//! - `GET /work`           latency + failure simulation endpoint

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use bytes::Bytes;
use http::{HeaderValue, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as ConnBuilder;
use rand::Rng;
use tokio::net::TcpListener;

struct MockConfig {
    name: String,
    slow_ms: u64,
    fail_rate_percent: u64,
    started: chrono::DateTime<chrono::Utc>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_target(false)
        .init();

    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(9001);
    let cfg = Arc::new(MockConfig {
        name: std::env::var("SERVICE_NAME").unwrap_or_else(|_| format!("mock-{port}")),
        slow_ms: std::env::var("SLOW_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0),
        fail_rate_percent: std::env::var("FAIL_RATE_PERCENT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0),
        started: chrono::Utc::now(),
    });
    let counter = Arc::new(AtomicU64::new(0));

    let addr: SocketAddr = format!("0.0.0.0:{port}").parse()?;
    let listener = TcpListener::bind(addr)
        .await
        .with_context(|| format!("bind {addr}"))?;
    tracing::info!(port, name = %cfg.name, "mock upstream listening");

    loop {
        let (stream, _peer) = match listener.accept().await {
            Ok(p) => p,
            Err(_) => continue,
        };
        let cfg = cfg.clone();
        let counter = counter.clone();
        tokio::spawn(async move {
            let io = TokioIo::new(stream);
            let service = service_fn(move |req: Request<Incoming>| {
                let cfg = cfg.clone();
                let counter = counter.clone();
                async move { Ok::<_, hyper::Error>(handle(cfg, counter, req).await) }
            });
            let _ = ConnBuilder::new(TokioExecutor::new())
                .serve_connection(io, service)
                .await;
        });
    }
}

async fn handle(
    cfg: Arc<MockConfig>,
    counter: Arc<AtomicU64>,
    req: Request<Incoming>,
) -> Response<Full<Bytes>> {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let query = req.uri().query().unwrap_or("").to_string();
    let seq = counter.fetch_add(1, Ordering::Relaxed) + 1;

    if path == "/health" {
        return json(StatusCode::OK, serde_json::json!({"status": "ok", "service": cfg.name}));
    }

    if path == "/work" || path == "/slow" {
        if cfg.slow_ms > 0 {
            tokio::time::sleep(Duration::from_millis(cfg.slow_ms)).await;
        }
        if cfg.fail_rate_percent > 0 && rand::thread_rng().gen_range(0..100) < cfg.fail_rate_percent {
            return json(
                StatusCode::INTERNAL_SERVER_ERROR,
                serde_json::json!({"error": "injected failure", "service": cfg.name}),
            );
        }
    }

    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    for (name, value) in req.headers() {
        if let Ok(v) = value.to_str() {
            headers.insert(name.as_str().to_string(), v.to_string());
        }
    }
    let (parts, body) = req.into_parts();
    let body_bytes = body.collect().await.map(|c| c.to_bytes()).unwrap_or_default();
    let body_text = String::from_utf8_lossy(&body_bytes).to_string();

    let payload = serde_json::json!({
        "service": cfg.name,
        "sequence": seq,
        "method": method.as_str(),
        "path": path,
        "query": query,
        "received_headers": headers,
        "body": body_text,
        "uptime_seconds": (chrono::Utc::now() - cfg.started).num_seconds(),
    });

    let mut resp = json(StatusCode::OK, payload);
    if let Ok(v) = HeaderValue::from_str(&cfg.name) {
        resp.headers_mut().insert("x-mock-service", v);
    }
    resp.headers_mut()
        .insert("x-mock-sequence", HeaderValue::from_str(&seq.to_string()).unwrap_or_else(|_| HeaderValue::from_static("0")));
    let _ = parts;
    resp
}

fn json(status: StatusCode, value: serde_json::Value) -> Response<Full<Bytes>> {
    let bytes = serde_json::to_vec(&value).unwrap_or_default();
    let mut resp = Response::new(Full::new(Bytes::from(bytes)));
    *resp.status_mut() = status;
    resp.headers_mut()
        .insert(http::header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    resp
}
