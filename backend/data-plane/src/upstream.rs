//! Upstream connection pool, load balancing and circuit breaking.

use std::net::IpAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dashmap::DashMap;
use fluxgate_shared::{CircuitBreakerPolicy, LbAlgorithm};
use http::Uri;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;

pub type HttpClient = Client<HttpConnector, http_body_util::Full<bytes::Bytes>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakerState {
    Closed,
    HalfOpen,
    Open,
}

impl BreakerState {
    pub fn as_gauge(self) -> f64 {
        match self {
            BreakerState::Closed => 0.0,
            BreakerState::HalfOpen => 1.0,
            BreakerState::Open => 2.0,
        }
    }
}

struct BreakerInner {
    state: BreakerState,
    consecutive_failures: u32,
    opened_at: Option<Instant>,
    half_open_inflight: u32,
}

/// Per-upstream-URL health + concurrency tracker. Keyed by URL (not route) so
/// breaker state is shared across routes that point at the same service and is
/// preserved across configuration swaps.
pub struct UpstreamTarget {
    pub url: String,
    pub uri: Uri,
    pub active_conns: AtomicUsize,
    breaker: std::sync::Mutex<BreakerInner>,
    pub last_failure: std::sync::Mutex<Option<String>>,
}

impl UpstreamTarget {
    fn new(url: String, uri: Uri) -> Self {
        Self {
            url,
            uri,
            active_conns: AtomicUsize::new(0),
            breaker: std::sync::Mutex::new(BreakerInner {
                state: BreakerState::Closed,
                consecutive_failures: 0,
                opened_at: None,
                half_open_inflight: 0,
            }),
            last_failure: std::sync::Mutex::new(None),
        }
    }

    /// Decide whether this target may receive a request right now.
    ///
    /// Returns `Ok(counted)` where `counted` means the caller reserved one of
    /// the limited half-open probe slots and must hand it back on completion.
    pub fn try_acquire(&self, policy: &CircuitBreakerPolicy) -> Result<bool, BreakerRejection> {
        if !policy.enabled {
            return Ok(false);
        }
        let mut inner = self.breaker.lock().expect("breaker mutex poisoned");
        match inner.state {
            BreakerState::Closed => {}
            BreakerState::Open => {
                let cooldown = Duration::from_secs(policy.open_cooldown_seconds);
                let elapsed = inner.opened_at.map(|t| t.elapsed()).unwrap_or_default();
                if elapsed < cooldown {
                    return Err(BreakerRejection::Open);
                }
                inner.state = BreakerState::HalfOpen;
                inner.half_open_inflight = 0;
                tracing::info!(upstream = %self.url, "circuit breaker entering half-open");
            }
            BreakerState::HalfOpen => {}
        }
        if inner.state == BreakerState::HalfOpen {
            if inner.half_open_inflight >= policy.half_open_max_probes.max(1) {
                return Err(BreakerRejection::HalfOpenSaturated);
            }
            inner.half_open_inflight += 1;
            return Ok(true);
        }
        Ok(false)
    }

    pub fn record_success(&self, policy: &CircuitBreakerPolicy) {
        if !policy.enabled {
            return;
        }
        let mut inner = self.breaker.lock().expect("breaker mutex poisoned");
        inner.consecutive_failures = 0;
        if inner.state != BreakerState::Closed {
            tracing::info!(upstream = %self.url, "circuit breaker closed");
        }
        inner.state = BreakerState::Closed;
        inner.opened_at = None;
        inner.half_open_inflight = 0;
    }

    pub fn record_failure(&self, policy: &CircuitBreakerPolicy, reason: &str) {
        *self.last_failure.lock().expect("breaker mutex poisoned") = Some(reason.to_string());
        if !policy.enabled {
            return;
        }
        let mut inner = self.breaker.lock().expect("breaker mutex poisoned");
        inner.consecutive_failures = inner.consecutive_failures.saturating_add(1);
        let threshold = policy.failure_threshold.max(1);
        let should_open = inner.consecutive_failures >= threshold
            || (inner.state == BreakerState::HalfOpen);
        if should_open {
            tracing::warn!(
                upstream = %self.url,
                failures = inner.consecutive_failures,
                "circuit breaker opened"
            );
            inner.state = BreakerState::Open;
            inner.opened_at = Some(Instant::now());
            inner.half_open_inflight = 0;
        }
    }

    /// Explicitly trip the breaker (used by the failover test when a target is
    /// administratively marked down).
    pub fn force_open(&self) {
        let mut inner = self.breaker.lock().expect("breaker mutex poisoned");
        inner.state = BreakerState::Open;
        inner.opened_at = Some(Instant::now());
    }

    pub fn state(&self) -> BreakerState {
        self.breaker.lock().expect("breaker mutex poisoned").state
    }

    pub fn release(&self) {
        self.active_conns.fetch_sub(1, Ordering::Relaxed);
    }

    /// Hand back a reserved half-open probe slot.
    pub fn release_probe(&self) {
        let mut inner = self.breaker.lock().expect("breaker mutex poisoned");
        inner.half_open_inflight = inner.half_open_inflight.saturating_sub(1);
    }

    pub fn snapshot_state(&self) -> (usize, BreakerState) {
        (self.active_conns.load(Ordering::Relaxed), self.state())
    }
}

pub enum BreakerRejection {
    Open,
    HalfOpenSaturated,
}

impl BreakerRejection {
    pub fn reason(&self) -> &'static str {
        match self {
            BreakerRejection::Open => "circuit_open",
            BreakerRejection::HalfOpenSaturated => "half_open_saturated",
        }
    }
}

/// RAII lease over a selected upstream. Dropping it (on success, error or
/// client-disconnect cancellation) releases the active-connection counter and
/// any reserved half-open probe slot.
pub struct UpstreamLease {
    pub target: Arc<UpstreamTarget>,
    pub uri: Uri,
    probe: bool,
}

impl UpstreamLease {
    pub fn record_success(&self, policy: &CircuitBreakerPolicy) {
        self.target.record_success(policy);
    }

    pub fn record_failure(&self, policy: &CircuitBreakerPolicy, reason: &str) {
        self.target.record_failure(policy, reason);
    }
}

impl Drop for UpstreamLease {
    fn drop(&mut self) {
        if self.probe {
            self.target.release_probe();
        }
        self.target.release();
    }
}

pub struct UpstreamPool {
    targets: DashMap<String, Arc<UpstreamTarget>>,
    round_robin: DashMap<uuid::Uuid, AtomicUsize>,
    /// Hostname -> allowed (private range check performed once per host).
    ssrf_cache: DashMap<String, bool>,
    client: HttpClient,
}

impl Default for UpstreamPool {
    fn default() -> Self {
        Self::new()
    }
}

impl UpstreamPool {
    pub fn new() -> Self {
        let mut connector = HttpConnector::new();
        connector.set_keepalive(Some(Duration::from_secs(30)));
        connector.set_nodelay(true);
        let client = Client::builder(TokioExecutor::new())
            .pool_idle_timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(64)
            .build::<_, http_body_util::Full<bytes::Bytes>>(connector);
        Self {
            targets: DashMap::new(),
            round_robin: DashMap::new(),
            ssrf_cache: DashMap::new(),
            client,
        }
    }

    /// SSRF defense-in-depth: refuse to talk to loopback/link-local/RFC1918
    /// addresses unless the gateway is explicitly running in local mode.
    pub async fn ensure_allowed(&self, uri: &Uri, allow_private: bool) -> Result<(), String> {
        if allow_private {
            return Ok(());
        }
        let host = uri.host().ok_or_else(|| "upstream URL has no host".to_string())?;
        if let Some(cached) = self.ssrf_cache.get(host) {
            return if *cached {
                Ok(())
            } else {
                Err(format!("upstream host `{host}` resolves to a private address"))
            };
        }
        let port = uri.port_u16().unwrap_or(80);
        let addrs: Vec<IpAddr> = if let Ok(ip) = host.parse::<IpAddr>() {
            vec![ip]
        } else {
            match tokio::net::lookup_host((host, port)).await {
                Ok(iter) => iter.map(|s| s.ip()).collect(),
                Err(e) => {
                    return Err(format!("cannot resolve upstream host `{host}`: {e}"));
                }
            }
        };
        let blocked = addrs.iter().any(|ip| is_private_or_reserved(*ip));
        self.ssrf_cache.insert(host.to_string(), !blocked);
        if blocked {
            Err(format!("upstream host `{host}` resolves to a private address"))
        } else {
            Ok(())
        }
    }

    pub fn client(&self) -> &HttpClient {
        &self.client
    }

    fn target(&self, url: &str, uri: Uri) -> Arc<UpstreamTarget> {
        if let Some(existing) = self.targets.get(url) {
            return existing.clone();
        }
        let target = Arc::new(UpstreamTarget::new(url.to_string(), uri));
        self.targets
            .entry(url.to_string())
            .or_insert_with(|| target.clone())
            .clone()
    }

    /// Pick a target according to the configured algorithm, honouring breakers.
    pub fn select(
        &self,
        route_id: uuid::Uuid,
        urls: &[String],
        algorithm: LbAlgorithm,
        policy: &CircuitBreakerPolicy,
    ) -> Result<UpstreamLease, String> {
        let mut candidates: Vec<(Arc<UpstreamTarget>, Uri)> = Vec::with_capacity(urls.len());
        for raw in urls {
            let uri = match raw.parse::<Uri>() {
                Ok(u) => u,
                Err(_) => continue,
            };
            if uri.scheme_str() != Some("http") && uri.scheme_str() != Some("https") {
                continue;
            }
            let target = self.target(raw, uri.clone());
            candidates.push((target, uri));
        }
        if candidates.is_empty() {
            return Err("route has no usable upstream URLs".to_string());
        }

        let mut last_reason = None;
        match algorithm {
            LbAlgorithm::RoundRobin => {
                let start = self
                    .round_robin
                    .entry(route_id)
                    .or_insert_with(|| AtomicUsize::new(0))
                    .fetch_add(1, Ordering::Relaxed);
                for i in 0..candidates.len() {
                    let (target, uri) = &candidates[(start + i) % candidates.len()];
                    if let Some(lease) = acquire(target, uri, policy) {
                        return Ok(lease);
                    }
                    last_reason = Some(target_skip_reason(target, policy));
                }
            }
            LbAlgorithm::LeastConn => {
                let mut order: Vec<&(Arc<UpstreamTarget>, Uri)> = candidates.iter().collect();
                order.sort_by_key(|(t, _)| t.active_conns.load(Ordering::Relaxed));
                for (target, uri) in order {
                    if let Some(lease) = acquire(target, uri, policy) {
                        return Ok(lease);
                    }
                    last_reason = Some(target_skip_reason(target, policy));
                }
            }
        }

        Err(last_reason.unwrap_or_else(|| "no_healthy_upstream".to_string()))
    }

    pub fn apply_breaker_gauge(&self, metrics: &crate::metrics::Metrics) {
        for entry in self.targets.iter() {
            metrics
                .circuit_state
                .with_label_values(&[entry.key().as_str()])
                .set(entry.value().state().as_gauge());
        }
    }
}

/// Reserve a target: try the breaker first, then bump the in-flight counter so
/// least-conn / gauges see it. Returns `None` when the breaker refuses.
fn acquire(
    target: &Arc<UpstreamTarget>,
    uri: &Uri,
    policy: &CircuitBreakerPolicy,
) -> Option<UpstreamLease> {
    let probe = target.try_acquire(policy).ok()?;
    target.active_conns.fetch_add(1, Ordering::Relaxed);
    Some(UpstreamLease {
        target: target.clone(),
        uri: uri.clone(),
        probe,
    })
}

fn target_skip_reason(target: &UpstreamTarget, policy: &CircuitBreakerPolicy) -> String {
    match target.try_acquire(policy) {
        Ok(probe) => {
            if probe {
                target.release_probe();
            }
            "no_healthy_upstream".to_string()
        }
        Err(rej) => rej.reason().to_string(),
    }
}

/// RFC1918 / loopback / link-local / CGNAT / reserved IP detection.
pub fn is_private_or_reserved_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4_private(&v4),
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_unique_local() // fc00::/7
                || v6.is_unicast_link_local() // fe80::/10
                || v6.to_ipv4_mapped().map(|v4| v4_private(&v4)).unwrap_or(false)
        }
    }
}

fn v4_private(v4: &std::net::Ipv4Addr) -> bool {
    v4.is_private()
        || v4.is_loopback()
        || v4.is_link_local()
        || v4.is_broadcast()
        || v4.is_documentation()
        || v4.is_unspecified()
        || (v4.octets()[0] == 100 && (64..128).contains(&v4.octets()[1])) // CGNAT 100.64/10
        || v4.octets()[0] == 0
}

/// Backwards-compatible alias used by SSRF checks.
pub fn is_private_or_reserved(ip: IpAddr) -> bool {
    is_private_or_reserved_ip(ip)
}


