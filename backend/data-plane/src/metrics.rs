//! Prometheus metrics registry for the data plane.

use prometheus::{
    register_gauge_vec_with_registry, register_gauge_with_registry,
    register_histogram_vec_with_registry, register_int_counter_vec_with_registry,
    register_int_counter_with_registry, register_int_gauge_with_registry, CounterVec, Encoder,
    Gauge, GaugeVec, HistogramVec, IntCounter, IntCounterVec, IntGauge, Registry, TextEncoder,
};

pub struct Metrics {
    pub registry: Registry,

    pub requests_total: IntCounterVec,
    pub duration: HistogramVec,
    pub active_requests: IntGauge,
    pub config_version: Gauge,
    pub config_reloads: IntCounter,
    pub config_reload_failures: IntCounter,
    pub nats_connected: Gauge,

    pub rate_limit_rejected: IntCounterVec,
    pub cache_events: IntCounterVec,
    pub upstream_errors: IntCounterVec,
    pub circuit_state: GaugeVec,
    pub ip_rejected: IntCounterVec,
    pub auth_failures: IntCounterVec,
}

impl Metrics {
    pub fn new() -> Self {
        let registry = Registry::new();

        let requests_total = register_int_counter_vec_with_registry!(
            "fluxgate_http_requests_total",
            "Total HTTP requests handled by the data plane.",
            &["tenant", "api", "route", "method", "status"],
            registry
        )
        .expect("metric registration");

        let duration = register_histogram_vec_with_registry!(
            "fluxgate_http_request_duration_seconds",
            "End-to-end request latency in seconds.",
            &["tenant", "api", "route"],
            // Dense low-end buckets so sub-millisecond gateway overhead is visible.
            vec![
                0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0,
                10.0
            ],
            registry
        )
        .expect("metric registration");

        let active_requests = register_int_gauge_with_registry!(
            "fluxgate_http_active_requests",
            "In-flight requests currently being processed.",
            registry
        )
        .expect("metric registration");

        let config_version = register_gauge_with_registry!(
            "fluxgate_config_version",
            "Currently applied configuration version.",
            registry
        )
        .expect("metric registration");

        let config_reloads = register_int_counter_with_registry!(
            "fluxgate_config_reloads_total",
            "Total successful atomic config swaps.",
            registry
        )
        .expect("metric registration");

        let config_reload_failures = register_int_counter_with_registry!(
            "fluxgate_config_reload_failures_total",
            "Total rejected/invalid config payloads.",
            registry
        )
        .expect("metric registration");

        let nats_connected = register_gauge_with_registry!(
            "fluxgate_nats_connected",
            "1 when the NATS subscription is live, 0 otherwise.",
            registry
        )
        .expect("metric registration");

        let rate_limit_rejected = register_int_counter_vec_with_registry!(
            "fluxgate_rate_limit_rejected_total",
            "Requests rejected by the distributed rate limiter.",
            &["tenant", "route", "reason"],
            registry
        )
        .expect("metric registration");

        let cache_events = register_int_counter_vec_with_registry!(
            "fluxgate_cache_events_total",
            "Response cache hit/miss/store outcomes.",
            &["tenant", "route", "result"],
            registry
        )
        .expect("metric registration");

        let upstream_errors = register_int_counter_vec_with_registry!(
            "fluxgate_upstream_errors_total",
            "Upstream failures by reason.",
            &["upstream", "reason"],
            registry
        )
        .expect("metric registration");

        let circuit_state = register_gauge_vec_with_registry!(
            "fluxgate_circuit_breaker_state",
            "Circuit breaker state: 0=closed, 1=half-open, 2=open.",
            &["upstream"],
            registry
        )
        .expect("metric registration");

        let ip_rejected = register_int_counter_vec_with_registry!(
            "fluxgate_ip_rejected_total",
            "Requests rejected by IP allow/deny rules.",
            &["tenant", "route", "rule"],
            registry
        )
        .expect("metric registration");

        let auth_failures = register_int_counter_vec_with_registry!(
            "fluxgate_auth_failures_total",
            "Authentication failures by scheme.",
            &["tenant", "route", "scheme"],
            registry
        )
        .expect("metric registration");

        Self {
            registry,
            requests_total,
            duration,
            active_requests,
            config_version,
            config_reloads,
            config_reload_failures,
            nats_connected,
            rate_limit_rejected,
            cache_events,
            upstream_errors,
            circuit_state,
            ip_rejected,
            auth_failures,
        }
    }

    /// Materialise the well-known label combinations so dashboards and alerting
    /// rules see the series at 0 from the first scrape instead of after the
    /// first event. Counters are monotonic; touching them with `inc_by(0)` is
    /// safe and leaves the value at 0.
    pub fn preinitialise(&self) {
        for reason in ["quota_exceeded", "redis_unavailable"] {
            self.rate_limit_rejected
                .with_label_values(&["-", "-", reason])
                .inc_by(0);
        }
        for result in ["hit", "miss", "store"] {
            self.cache_events.with_label_values(&["-", "-", result]).inc_by(0);
        }
        for rule in ["denylist", "allowlist", "blocklist"] {
            self.ip_rejected.with_label_values(&["-", "-", rule]).inc_by(0);
        }
        for scheme in ["api_key", "jwt", "none"] {
            self.auth_failures.with_label_values(&["-", "-", scheme]).inc_by(0);
        }
        for reason in ["upstream_5xx", "upstream_unreachable", "invalid_request", "ssrf_blocked"] {
            self.upstream_errors.with_label_values(&["-", reason]).inc_by(0);
        }
    }

    /// Render the whole registry in Prometheus text exposition format.
    pub fn render(&self) -> String {
        let mut buf = Vec::new();
        let encoder = TextEncoder::new();
        if encoder.encode(&self.registry.gather(), &mut buf).is_err() {
            return "# encoding error\n".to_string();
        }
        String::from_utf8(buf).unwrap_or_else(|_| "# non-utf8 metrics\n".to_string())
    }
}

/// Keep types referenced by consumers (avoids dead-code churn across cfg combos).
#[allow(dead_code)]
fn _assert_types(_: &CounterVec, _: &IntCounter, _: &Gauge) {}
