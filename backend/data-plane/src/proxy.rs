//! The hot path: a `hyper` service executing the ordered gateway pipeline.
//!
//! 1. Telemetry & request id
//! 2. Route match
//! 3. IP allow/deny
//! 4. Auth (API key / JWT)
//! 5. Distributed rate limit
//! 6. Response cache (GET)
//! 7. Header transform -> circuit breaker -> proxy

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use fluxgate_shared::HeaderTransform;
use http::{HeaderMap, HeaderValue, Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper_util::client::legacy::Client;
use percent_encoding::percent_decode_str;

use crate::metrics::Metrics;
use crate::redis_store::{self, CachedResponse};
use crate::security::{self, AuthOutcome, IpRule};
use crate::state::{AppState, CompiledRoute};
use crate::upstream::UpstreamLease;

/// Body type shared by all responses. Proxied bodies are buffered so we can
/// cache, transform and safely strip headers; for the local MVP this trades
/// streaming for correctness (documented production limitation).
pub type ResBody = Full<Bytes>;

pub struct Gateway {
    state: Arc<AppState>,
    pepper: String,
    peer_ip: std::net::IpAddr,
    request_id: String,
}

impl Gateway {
    pub fn new(state: Arc<AppState>, pepper: String, peer: SocketAddr) -> Self {
        let request_id = uuid::Uuid::now_v7().to_string();
        Self {
            state,
            pepper,
            peer_ip: peer.ip(),
            request_id,
        }
    }

    pub async fn handle(self, req: Request<Incoming>) -> Response<ResBody> {
        let started = Instant::now();
        let metrics = self.state.metrics.clone();
        metrics.active_requests.inc();

        let config = self.state.snapshot();
        let method = req.method().clone();
        let path = req.uri().path().to_string();
        let query = req.uri().query().map(str::to_string);
        let host = req
            .headers()
            .get(http::header::HOST)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);

        let Some(route) = config.match_route(host.as_deref(), &path, &method) else {
            let resp = error_response(StatusCode::NOT_FOUND, "no route matches this request", &self.request_id);
            self.observe(&metrics, None, &method, resp.status(), started, &path);
            return resp;
        };

        let tenant = route.cfg.tenant_id;
        let labels = (
            tenant.to_string(),
            route.cfg.api_name.clone(),
            route.cfg.route_id.to_string(),
        );

        // --- 3. IP access control ------------------------------------------
        let client_ip = security::resolve_client_ip(self.peer_ip, req.headers());
        let rule = security::ip_allowed(route, client_ip);
        if rule != IpRule::Allowed || self.state.overlays.is_blocked(tenant, client_ip) {
            let reason = if rule == IpRule::Allowed { "blocklist" } else { rule.reason() };
            metrics
                .ip_rejected
                .with_label_values(&[labels.0.as_str(), labels.2.as_str(), reason])
                .inc();
            let resp = error_response(StatusCode::FORBIDDEN, "client IP is not permitted", &self.request_id);
            self.observe(&metrics, Some(route), &method, resp.status(), started, &path);
            return resp;
        }

        // --- 4. Authentication ---------------------------------------------
        let auth = security::authenticate(route, &config, req.headers(), &self.pepper, &self.state.overlays);
        let (subject, api_key) = match auth {
            AuthOutcome::Ok { subject, key } => (subject, key),
            AuthOutcome::Anonymous => (format!("ip:{client_ip}"), None),
            AuthOutcome::Rejected { scheme, message } => {
                metrics
                    .auth_failures
                    .with_label_values(&[labels.0.as_str(), labels.2.as_str(), scheme])
                    .inc();
                let resp = error_response(StatusCode::UNAUTHORIZED, message, &self.request_id)
                    .with_www_authenticate(scheme);
                self.observe(&metrics, Some(route), &method, resp.status(), started, &path);
                return resp;
            }
        };

        // --- 5. Distributed rate limit --------------------------------------
        let rpm = api_key
            .as_ref()
            .and_then(|k| k.rate_limit_rpm)
            .unwrap_or(route.cfg.rate_limit.requests_per_minute);
        let rate_result = self
            .enforce_rate_limit(route, tenant, &subject, rpm, route.cfg.rate_limit.burst)
            .await;
        match rate_result {
            Ok(decision) if !decision.allowed => {
                metrics
                    .rate_limit_rejected
                    .with_label_values(&[labels.0.as_str(), labels.2.as_str(), "quota_exceeded"])
                    .inc();
                let mut resp = error_response(StatusCode::TOO_MANY_REQUESTS, "rate limit exceeded", &self.request_id);
                let headers = resp.headers_mut();
                headers.insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
                if let Ok(v) = HeaderValue::from_str(&decision.retry_after_secs.to_string()) {
                    headers.insert("retry-after", v);
                }
                self.observe(&metrics, Some(route), &method, resp.status(), started, &path);
                return resp;
            }
            Ok(_) => {}
            Err(reason) => {
                metrics
                    .rate_limit_rejected
                    .with_label_values(&[labels.0.as_str(), labels.2.as_str(), reason])
                    .inc();
                if route.cfg.rate_limit.fail_closed {
                    let resp = error_response(StatusCode::SERVICE_UNAVAILABLE, "rate limiter unavailable", &self.request_id);
                    self.observe(&metrics, Some(route), &method, resp.status(), started, &path);
                    return resp;
                }
                tracing::warn!(%reason, "rate limiter unavailable, failing open per route policy");
            }
        }

        // --- 6. Response cache (GET only) -----------------------------------
        let cache_key = route.cfg.cache.enabled.then(|| {
            let vary = req
                .headers()
                .get("accept")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            redis_store::cache_key(tenant, route.cfg.route_id, method.as_str(), &path, query.as_deref(), &subject, vary)
        });

        if let (Some(key), Some(mut conn)) = (cache_key.as_ref(), self.redis().await) {
            match redis_store::cache_get(&mut conn, key).await {
                Ok(Some(cached)) => {
                    metrics
                        .cache_events
                        .with_label_values(&[labels.0.as_str(), labels.2.as_str(), "hit"])
                        .inc();
                    let resp = rebuild_cached(cached, &self.request_id, route);
                    self.observe(&metrics, Some(route), &method, resp.status(), started, &path);
                    return resp;
                }
                Ok(None) => metrics
                    .cache_events
                    .with_label_values(&[labels.0.as_str(), labels.2.as_str(), "miss"])
                    .inc(),
                Err(e) => tracing::warn!(error = %e, "cache lookup failed"),
            }
        }

        // --- 7. Proxy -------------------------------------------------------
        let (parts, body) = req.into_parts();
        let body_bytes = match body.collect().await {
            Ok(collected) => collected.to_bytes(),
            Err(e) => {
                let resp = error_response(StatusCode::BAD_REQUEST, &format!("failed to read request body: {e}"), &self.request_id);
                self.observe(&metrics, Some(route), &method, resp.status(), started, &path);
                return resp;
            }
        };

        let upstream_path = route.upstream_path(&path);
        let lease = match self.state.upstreams.select(
            route.cfg.route_id,
            &route.cfg.upstreams,
            route.cfg.lb_algorithm,
            &route.cfg.circuit_breaker,
        ) {
            Ok(lease) => lease,
            Err(reason) => {
                metrics
                    .upstream_errors
                    .with_label_values(&[labels.2.as_str(), reason.as_str()])
                    .inc();
                let resp = error_response(StatusCode::SERVICE_UNAVAILABLE, "no healthy upstream available", &self.request_id);
                self.observe(&metrics, Some(route), &method, resp.status(), started, &path);
                return resp;
            }
        };

        // Defense-in-depth SSRF guard (the control plane already validates at
        // configuration time; this protects against an out-of-band snapshot).
        if !self.state.allow_private_upstreams {
            if let Err(msg) = self.state.upstreams.ensure_allowed(&lease.uri, false).await {
                metrics
                    .upstream_errors
                    .with_label_values(&[lease.target.url.as_str(), "ssrf_blocked"])
                    .inc();
                let resp = error_response(StatusCode::BAD_GATEWAY, &msg, &self.request_id);
                drop(lease);
                self.observe(&metrics, Some(route), &method, resp.status(), started, &path);
                return resp;
            }
        }

        let outbound = match build_upstream_request(
            &method,
            &lease,
            &upstream_path,
            query.as_deref(),
            &parts.headers,
            body_bytes,
            route,
            &subject,
            &self.request_id,
            &route.cfg.request_transform,
        ) {
            Ok(req) => req,
            Err(msg) => {
                lease.record_failure(&route.cfg.circuit_breaker, "invalid_request");
                let resp = error_response(StatusCode::BAD_GATEWAY, &msg, &self.request_id);
                self.observe(&metrics, Some(route), &method, resp.status(), started, &path);
                return resp;
            }
        };

        let client: &Client<_, Full<Bytes>> = self.state.upstreams.client();
        let upstream_result = client.request(outbound).await;

        let response = match upstream_result {
            Ok(resp) => {
                let status = resp.status();
                if status.is_server_error() {
                    lease.record_failure(&route.cfg.circuit_breaker, "upstream_5xx");
                    metrics
                        .upstream_errors
                        .with_label_values(&[lease.target.url.as_str(), "upstream_5xx"])
                        .inc();
                } else {
                    lease.record_success(&route.cfg.circuit_breaker);
                }

                let (resp_parts, resp_body) = resp.into_parts();
                let bytes = match resp_body.collect().await {
                    Ok(c) => c.to_bytes(),
                    Err(e) => {
                        let resp = error_response(StatusCode::BAD_GATEWAY, &format!("upstream body error: {e}"), &self.request_id);
                        self.observe(&metrics, Some(route), &method, resp.status(), started, &path);
                        drop(lease);
                        return resp;
                    }
                };

                let mut headers = security::sanitize_response_headers(&resp_parts.headers);
                apply_transform(&mut headers, &route.cfg.response_transform);
                headers.insert("x-fluxgate-config-version", HeaderValue::from_str(&config.version.to_string()).unwrap_or_else(|_| HeaderValue::from_static("0")));
                headers.insert("x-request-id", HeaderValue::from_str(&self.request_id).unwrap_or_else(|_| HeaderValue::from_static("unknown")));
                headers.insert("x-fluxgate-upstream", HeaderValue::from_str(&lease.target.url).unwrap_or_else(|_| HeaderValue::from_static("unknown")));
                headers.remove(http::header::CONTENT_LENGTH);

                // Store in cache when eligible.
                if let (Some(key), Some(mut conn), Some(_)) = (cache_key.as_ref(), self.redis().await, Some(())) {
                    if route.cfg.cache.enabled
                        && method == Method::GET
                        && status == StatusCode::OK
                        && bytes.len() <= 512 * 1024
                    {
                        let cache_entry = CachedResponse {
                            status: status.as_u16(),
                            headers: headers
                                .iter()
                                .filter_map(|(n, v)| v.to_str().ok().map(|v| (n.to_string(), v.to_string())))
                                .collect(),
                            body_b64: base64_encode(&bytes),
                            stored_at: chrono::Utc::now().timestamp(),
                        };
                        let ttl = Duration::from_secs(route.cfg.cache.ttl_seconds.max(1));
                        if let Err(e) = redis_store::cache_put(&mut conn, key, &cache_entry, ttl).await {
                            tracing::warn!(error = %e, "cache store failed");
                        } else {
                            metrics
                                .cache_events
                                .with_label_values(&[labels.0.as_str(), labels.2.as_str(), "store"])
                                .inc();
                        }
                    }
                }

                let mut response = Response::new(Full::new(bytes));
                *response.status_mut() = status;
                *response.headers_mut() = headers;
                response
            }
            Err(e) => {
                lease.record_failure(&route.cfg.circuit_breaker, "upstream_unreachable");
                metrics
                    .upstream_errors
                    .with_label_values(&[lease.target.url.as_str(), "upstream_unreachable"])
                    .inc();
                let (status, message) = if is_timeout_error(&e) {
                    (StatusCode::GATEWAY_TIMEOUT, "upstream timed out")
                } else {
                    (StatusCode::BAD_GATEWAY, "upstream unreachable")
                };
                error_response(status, message, &self.request_id)
            }
        };

        drop(lease);
        self.observe(&metrics, Some(route), &method, response.status(), started, &path);
        response
    }

    async fn redis(&self) -> Option<redis::aio::ConnectionManager> {
        self.state.redis_conn().await
    }

    async fn enforce_rate_limit(
        &self,
        route: &CompiledRoute,
        tenant: uuid::Uuid,
        subject: &str,
        rpm: u32,
        burst: u32,
    ) -> Result<redis_store::RateDecision, &'static str> {
        // A limit of 0 disables rate limiting for the route.
        if rpm == 0 {
            return Ok(redis_store::RateDecision {
                allowed: true,
                remaining: u32::MAX,
                retry_after_secs: 0,
            });
        }
        let Some(mut conn) = self.redis().await else {
            return Err("redis_unavailable");
        };
        let key = redis_store::rate_key(tenant, route.cfg.route_id, subject);
        redis_store::check_rate_limit(&mut conn, &key, rpm, burst)
            .await
            .map_err(|e| {
                tracing::warn!(error = %e, "rate limiter call failed");
                "redis_unavailable"
            })
    }

    fn observe(
        &self,
        metrics: &Metrics,
        route: Option<&CompiledRoute>,
        method: &Method,
        status: StatusCode,
        started: Instant,
        _path: &str,
    ) {
        metrics.active_requests.dec();
        let elapsed = started.elapsed().as_secs_f64();
        let method_str = method.as_str();
        let code = status.as_u16().to_string();
        match route {
            Some(r) => {
                let tenant = r.cfg.tenant_id.to_string();
                let api = r.cfg.api_name.clone();
                let route_id = r.cfg.route_id.to_string();
                metrics
                    .requests_total
                    .with_label_values(&[&tenant, &api, &route_id, method_str, &code])
                    .inc();
                metrics
                    .duration
                    .with_label_values(&[&tenant, &api, &route_id])
                    .observe(elapsed);
            }
            None => {
                metrics
                    .requests_total
                    .with_label_values(&["-", "-", "-", method_str, &code])
                    .inc();
            }
        }
    }
}

fn build_upstream_request(
    method: &Method,
    lease: &UpstreamLease,
    upstream_path: &str,
    query: Option<&str>,
    original_headers: &HeaderMap,
    body: Bytes,
    route: &CompiledRoute,
    subject: &str,
    request_id: &str,
    transform: &HeaderTransform,
) -> Result<Request<Full<Bytes>>, String> {
    let mut headers = security::sanitize_request_headers(original_headers);
    // Reconstruct an absolute URI against the selected upstream target.
    let authority = lease.uri.authority().ok_or("upstream URL missing authority")?;
    let scheme = lease.uri.scheme_str().unwrap_or("http");
    let decoded_path = percent_decode_str(upstream_path)
        .decode_utf8()
        .map(|c| c.into_owned())
        .unwrap_or_else(|_| upstream_path.to_string());
    let path_and_query = match query {
        Some(q) => format!("{}?{}", decoded_path, q),
        None => decoded_path,
    };
    let uri: http::Uri = format!("{}://{}{}", scheme, authority, path_and_query)
        .parse()
        .map_err(|e| format!("invalid upstream URI: {e}"))?;

    headers.insert(
        http::header::HOST,
        HeaderValue::from_str(authority.as_str()).map_err(|_| "invalid authority")?,
    );
    if let Some(v) = HeaderValue::from_str(&body.len().to_string()).ok() {
        headers.insert(http::header::CONTENT_LENGTH, v);
    }

    // Injected identity: only these trusted values reach the upstream.
    insert_header(&mut headers, "x-fluxgate-request-id", request_id);
    insert_header(&mut headers, "x-fluxgate-route", &route.cfg.route_id.to_string());
    insert_header(&mut headers, "x-fluxgate-tenant", &route.cfg.tenant_id.to_string());
    insert_header(&mut headers, "x-fluxgate-api", &route.cfg.api_id.to_string());
    insert_header(&mut headers, "x-consumer-id", subject);

    apply_transform(&mut headers, transform);

    let mut request = Request::builder()
        .method(method.clone())
        .uri(uri)
        .body(Full::new(body))
        .map_err(|e| format!("failed to build upstream request: {e}"))?;
    *request.headers_mut() = headers;
    Ok(request)
}

fn apply_transform(headers: &mut HeaderMap, transform: &HeaderTransform) {
    for name in &transform.remove {
        if let Some(name) = security::header_name(name) {
            headers.remove(name);
        }
    }
    for (name, value) in &transform.set {
        if let (Some(name), Some(value)) = (security::header_name(name), security::header_value(value)) {
            headers.insert(name, value);
        }
    }
}

fn insert_header(headers: &mut HeaderMap, name: &'static str, value: &str) {
    if let Ok(v) = HeaderValue::from_str(value) {
        headers.insert(http::HeaderName::from_static(name), v);
    }
}

fn rebuild_cached(cached: CachedResponse, request_id: &str, route: &CompiledRoute) -> Response<ResBody> {
    let body = base64_decode(&cached.body_b64);
    let mut response = Response::new(Full::new(Bytes::from(body)));
    *response.status_mut() = StatusCode::from_u16(cached.status).unwrap_or(StatusCode::OK);
    let headers = response.headers_mut();
    for (name, value) in cached.headers {
        if let (Ok(n), Ok(v)) = (http::header::HeaderName::try_from(name), HeaderValue::from_str(&value)) {
            headers.insert(n, v);
        }
    }
    headers.insert("x-cache", HeaderValue::from_static("HIT"));
    if let Ok(v) = HeaderValue::from_str(request_id) {
        headers.insert("x-request-id", v);
    }
    headers.insert(
        "x-fluxgate-route",
        HeaderValue::from_str(&route.cfg.route_id.to_string()).unwrap_or_else(|_| HeaderValue::from_static("-")),
    );
    response
}

fn is_timeout_error(err: &hyper_util::client::legacy::Error) -> bool {
    use std::error::Error as StdError;
    // hyper-util surfaces connection timeouts through the source chain.
    let mut source: Option<&(dyn StdError + 'static)> = Some(err);
    while let Some(e) = source {
        let text = e.to_string().to_ascii_lowercase();
        if text.contains("timeout") || text.contains("timed out") {
            return true;
        }
        source = e.source();
    }
    false
}

trait WithWww {
    fn with_www_authenticate(self, scheme: &str) -> Self;
}

impl WithWww for Response<ResBody> {
    fn with_www_authenticate(mut self, scheme: &str) -> Self {
        let challenge = match scheme {
            "jwt" => "Bearer",
            _ => "ApiKey",
        };
        if let Ok(v) = HeaderValue::from_str(&format!("{challenge} realm=\"fluxgate\"")) {
            self.headers_mut().insert(http::header::WWW_AUTHENTICATE, v);
        }
        self
    }
}

fn error_response(status: StatusCode, message: &str, request_id: &str) -> Response<ResBody> {    let body = serde_json::json!({
        "error": {
            "status": status.as_u16(),
            "message": message,
            "request_id": request_id,
        }
    });
    let bytes = Bytes::from(serde_json::to_vec(&body).unwrap_or_default());
    let mut response = Response::new(Full::new(bytes));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(http::header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    if let Ok(v) = HeaderValue::from_str(request_id) {
        response.headers_mut().insert("x-request-id", v);
    }
    response
}

fn base64_encode(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn base64_decode(raw: &str) -> Vec<u8> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(raw)
        .unwrap_or_default()
}
