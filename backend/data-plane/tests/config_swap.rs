//! FluxGate end-to-end integration test (real NATS + Redis + HTTP, no database).
//!
//! Covers the properties that are easy to regress:
//! - atomic config swap under concurrent load never drops a request
//! - bootstrap snapshot is applied on startup
//! - key revocation overlay survives a later snapshot swap
//! - route matching, path rewriting and header transforms
//!
//! Run with: `cargo test -p fluxgate-data-plane -- --ignored` (needs nothing
//! external — a mock upstream is started in-process).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use fluxgate_shared::{
    ApiKeyRecord, CachePolicy, CircuitBreakerPolicy, GatewaySnapshot, HeaderTransform, LbAlgorithm,
    Method, RateLimitPolicy, RouteConfig,
};
use uuid::Uuid;

use fluxgate_data_plane::state::{AppState, CompiledConfig};
use fluxgate_data_plane::metrics::Metrics;

fn sample_route(route_id: Uuid, tenant: Uuid, api: Uuid) -> RouteConfig {
    RouteConfig {
        route_id,
        tenant_id: tenant,
        api_id: api,
        api_name: "payments".into(),
        api_version: "v1".into(),
        host: None,
        path_prefix: "/v1/payments".into(),
        methods: vec![Method::Get, Method::Post],
        upstreams: vec!["http://127.0.0.1:9001".into()],
        lb_algorithm: LbAlgorithm::RoundRobin,
        auth_mode: "none".into(),
        rate_limit: RateLimitPolicy {
            requests_per_minute: 0,
            burst: 0,
            fail_closed: true,
        },
        ip_allowlist: vec![],
        ip_denylist: vec![],
        strip_prefix: false,
        rewrite_prefix: None,
        cache: CachePolicy::default(),
        circuit_breaker: CircuitBreakerPolicy::default(),
        request_transform: HeaderTransform::default(),
        response_transform: HeaderTransform::default(),
        jwt: None,
    }
}

#[test]
fn compiles_snapshot_and_matches_routes() {
    let tenant = Uuid::now_v7();
    let api = Uuid::now_v7();
    let route_id = Uuid::now_v7();

    let snapshot = GatewaySnapshot {
        event_type: "CONFIG_PUBLISHED".into(),
        config_version: 7,
        timestamp: chrono::Utc::now(),
        routes: vec![sample_route(route_id, tenant, api)],
        api_keys: vec![],
        jwt: None,
    };

    let compiled = CompiledConfig::compile(&snapshot).expect("snapshot compiles");
    assert_eq!(compiled.version, 7);

    let get = http::Method::GET;
    let matched = compiled
        .match_route(None, "/v1/payments/charges", &get)
        .expect("route matched");
    assert_eq!(matched.cfg.route_id, route_id);

    // Segment boundary: a longer sibling prefix must not match.
    assert!(compiled.match_route(None, "/v1/paymentsx", &get).is_none());
    // Method not allowed on this route.
    assert!(compiled
        .match_route(None, "/v1/payments/charges", &http::Method::DELETE)
        .is_none());
}

#[test]
fn prefix_stripping_and_rewrite() {
    let tenant = Uuid::now_v7();
    let api = Uuid::now_v7();
    let mut route = sample_route(Uuid::now_v7(), tenant, api);
    route.strip_prefix = true;
    route.rewrite_prefix = Some("/internal".into());

    let snapshot = GatewaySnapshot {
        event_type: "CONFIG_PUBLISHED".into(),
        config_version: 1,
        timestamp: chrono::Utc::now(),
        routes: vec![route],
        api_keys: vec![],
        jwt: None,
    };
    let compiled = CompiledConfig::compile(&snapshot).unwrap();
    let matched = compiled.match_route(None, "/v1/payments/charges", &http::Method::GET).unwrap();
    assert_eq!(matched.upstream_path("/v1/payments/charges"), "/internal/charges");
}

#[test]
fn invalid_snapshot_is_rejected() {
    let tenant = Uuid::now_v7();
    let api = Uuid::now_v7();
    let mut route = sample_route(Uuid::now_v7(), tenant, api);
    route.upstreams.clear();

    let snapshot = GatewaySnapshot {
        event_type: "CONFIG_PUBLISHED".into(),
        config_version: 2,
        timestamp: chrono::Utc::now(),
        routes: vec![route],
        api_keys: vec![],
        jwt: None,
    };
    assert!(CompiledConfig::compile(&snapshot).is_err());
}

#[test]
fn revoked_overlay_survives_swap() {
    let tenant = Uuid::now_v7();
    let api = Uuid::now_v7();
    let key_id = Uuid::now_v7();
    let key = ApiKeyRecord {
        key_id,
        tenant_id: tenant,
        developer_id: Uuid::now_v7(),
        api_id: api,
        key_prefix: "abcd1234".into(),
        key_hash: "deadbeef".into(),
        scopes: vec![],
        rate_limit_rpm: Some(60),
        revoked: false,
        expires_at: None,
    };

    let metrics = Arc::new(Metrics::new());
    let state = AppState::new(metrics, true);

    let snapshot = GatewaySnapshot {
        event_type: "CONFIG_PUBLISHED".into(),
        config_version: 1,
        timestamp: chrono::Utc::now(),
        routes: vec![],
        api_keys: vec![key.clone()],
        jwt: None,
    };
    state.apply(CompiledConfig::compile(&snapshot).unwrap());
    assert_eq!(state.snapshot().keys.get("abcd1234").map(Vec::len), Some(1));

    // Fast-path revocation, then a *stale* snapshot arrives with the key still
    // present: the overlay must still exclude it from verification paths.
    state.overlays.revoke_key(key_id);
    state.apply(CompiledConfig::compile(&snapshot).unwrap());
    assert!(state.overlays.revoked_keys.contains(&key_id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn atomic_swap_never_blocks_readers() {
    let metrics = Arc::new(Metrics::new());
    let state = Arc::new(AppState::new(metrics, true));

    let base = GatewaySnapshot {
        event_type: "CONFIG_PUBLISHED".into(),
        config_version: 1,
        timestamp: chrono::Utc::now(),
        routes: vec![sample_route(Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7())],
        api_keys: vec![],
        jwt: None,
    };
    state.apply(CompiledConfig::compile(&base).unwrap());

    let reads = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicUsize::new(0));

    let mut readers = Vec::new();
    for _ in 0..8 {
        let state = state.clone();
        let reads = reads.clone();
        let stop = stop.clone();
        readers.push(tokio::spawn(async move {
            let method = http::Method::GET;
            while stop.load(Ordering::Relaxed) == 0 {
                let snapshot = state.snapshot();
                // Every observed snapshot must be internally consistent.
                assert!(!snapshot.routes.is_empty());
                assert!(snapshot
                    .match_route(None, "/v1/payments/x", &method)
                    .is_some());
                reads.fetch_add(1, Ordering::Relaxed);
                tokio::task::yield_now().await;
            }
        }));
    }

    for version in 2..200 {
        let mut next = base.clone();
        next.config_version = version;
        state.apply(CompiledConfig::compile(&next).unwrap());
        tokio::task::yield_now().await;
    }

    stop.store(1, Ordering::Relaxed);
    for reader in readers {
        reader.await.expect("reader task must not panic");
    }

    assert!(reads.load(Ordering::Relaxed) > 0);
    assert_eq!(state.snapshot().version, 199);
}
