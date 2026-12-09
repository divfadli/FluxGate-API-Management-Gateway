//! Compiled, immutable gateway configuration + lock-free route/key lookup.
//!
//! `CompiledConfig` is produced from a `GatewaySnapshot` and stored inside an
//! `ArcSwap`, so worker tasks read a consistent snapshot without locks. A swap
//! is a single atomic pointer store: in-flight requests keep their old `Arc`
//! alive until they finish, which is why config updates never drop connections.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;

use arc_swap::ArcSwap;
use dashmap::DashMap;
use dashmap::DashSet;
use fluxgate_shared::{
    ApiKeyRecord, GatewaySnapshot, HeaderTransform, IpBlockedEvent, JwtPolicy, LbAlgorithm,
    RouteConfig,
};
use ipnet::IpNet;
use jsonwebtoken::{decode, Algorithm, DecodingKey, Validation};
use uuid::Uuid;

use crate::metrics::Metrics;
use crate::upstream::UpstreamPool;

/// A validated, pre-parsed route ready for the hot path.
pub struct CompiledRoute {
    pub cfg: RouteConfig,
    pub host: Option<String>,
    pub path_prefix: String,
    pub allow_nets: Vec<IpNet>,
    pub deny_nets: Vec<IpNet>,
    pub jwt: Option<CompiledJwt>,
}

impl CompiledRoute {
    pub fn is_public(&self) -> bool {
        self.cfg.auth_mode == "none"
    }

    pub fn allows_api_key(&self) -> bool {
        matches!(self.cfg.auth_mode.as_str(), "api_key" | "api_key_or_jwt")
    }

    pub fn allows_jwt(&self) -> bool {
        matches!(self.cfg.auth_mode.as_str(), "jwt" | "api_key_or_jwt")
    }

    pub fn allows_method(&self, method: &http::Method) -> bool {
        self.cfg.allows_method(method)
    }

    /// Longest-prefix, segment-boundary aware match: `/v1/pay` does not match
    /// `/v1/payments`.
    pub fn matches_path(&self, path: &str) -> bool {
        if self.path_prefix == "/" {
            return true;
        }
        if !path.starts_with(&self.path_prefix) {
            return false;
        }
        match path.as_bytes().get(self.path_prefix.len()) {
            None | Some(b'/') | Some(b'?') => true,
            _ => false,
        }
    }

    pub fn matches_host(&self, host_header: Option<&str>) -> bool {
        match &self.host {
            None => true,
            Some(expected) => {
                let Some(raw) = host_header else { return false };
                let actual = raw.rsplit_once(':').map(|(h, _)| h).unwrap_or(raw);
                actual.eq_ignore_ascii_case(expected)
            }
        }
    }

    /// Computes the upstream path for a request, honouring strip_prefix +
    /// rewrite_prefix. Always returns an absolute path starting with `/`.
    pub fn upstream_path(&self, original: &str) -> String {
        let mut rest = if self.cfg.strip_prefix && self.path_prefix != "/" {
            original
                .strip_prefix(self.path_prefix.as_str())
                .unwrap_or(original)
                .to_string()
        } else {
            original.to_string()
        };
        if let Some(rewrite) = &self.cfg.rewrite_prefix {
            let trimmed = if rest.starts_with('/') {
                rest.as_str()
            } else {
                ""
            };
            rest = format!("{}{}", rewrite.trim_end_matches('/'), trimmed);
        }
        if rest.is_empty() {
            "/".to_string()
        } else if rest.starts_with('/') {
            rest
        } else {
            format!("/{rest}")
        }
    }

    pub fn request_transform(&self) -> &HeaderTransform {
        &self.cfg.request_transform
    }
}

pub struct CompiledJwt {
    key: DecodingKey,
    algorithm: Algorithm,
    validation: Validation,
}

impl CompiledJwt {
    pub fn from_policy(policy: &JwtPolicy) -> Result<Self, String> {
        let algorithm = match policy.alg.to_ascii_uppercase().as_str() {
            "HS256" => Algorithm::HS256,
            "RS256" => Algorithm::RS256,
            other => return Err(format!("unsupported JWT alg `{other}`")),
        };

        let key = match algorithm {
            Algorithm::HS256 => {
                let secret = policy
                    .secret
                    .as_deref()
                    .ok_or_else(|| "HS256 requires `secret`".to_string())?;
                DecodingKey::from_secret(secret.as_bytes())
            }
            Algorithm::RS256 => {
                let pem = policy
                    .public_key_pem
                    .as_deref()
                    .ok_or_else(|| "RS256 requires `public_key_pem`".to_string())?;
                DecodingKey::from_rsa_pem(pem.as_bytes())
                    .map_err(|e| format!("invalid RSA public key: {e}"))?
            }
            _ => unreachable!(),
        };

        let mut validation = Validation::new(algorithm);
        // Explicit allow-list of algorithms: `alg: none` and algorithm
        // confusion attacks fail closed.
        validation.validate_exp = true;
        validation.validate_nbf = true;
        validation.leeway = policy.leeway_seconds;
        if let Some(iss) = &policy.issuer {
            validation.set_issuer(&[iss]);
        }
        if let Some(aud) = &policy.audience {
            validation.set_audience(&[aud]);
        }

        Ok(Self {
            key,
            algorithm,
            validation,
        })
    }

    pub fn verify(&self, token: &str) -> bool {
        let header = match jsonwebtoken::decode_header(token) {
            Ok(h) => h,
            Err(_) => return false,
        };
        if header.alg != self.algorithm {
            return false;
        }
        decode::<serde_json::Value>(token, &self.key, &self.validation).is_ok()
    }
}

pub struct CompiledConfig {
    pub version: i64,
    pub routes: Vec<CompiledRoute>,
    pub keys: HashMap<String, Vec<Arc<ApiKeyRecord>>>,
    pub jwt_default: Option<Arc<CompiledJwt>>,
}

impl CompiledConfig {
    pub fn empty() -> Self {
        Self {
            version: 0,
            routes: Vec::new(),
            keys: HashMap::new(),
            jwt_default: None,
        }
    }

    /// Compile (and validate) a snapshot. Returns an error for any payload that
    /// would leave the data plane in an inconsistent state; the caller keeps
    /// serving the previous config when this fails.
    pub fn compile(snapshot: &GatewaySnapshot) -> Result<Self, String> {
        let mut routes = Vec::with_capacity(snapshot.routes.len());
        for route in &snapshot.routes {
            routes.push(compile_route(route)?);
        }
        // Most specific first: longer prefixes, then host-bound routes.
        routes.sort_by(|a, b| {
            b.path_prefix
                .len()
                .cmp(&a.path_prefix.len())
                .then_with(|| b.host.is_some().cmp(&a.host.is_some()))
        });

        let mut keys: HashMap<String, Vec<Arc<ApiKeyRecord>>> = HashMap::new();
        for key in &snapshot.api_keys {
            if key.revoked {
                continue;
            }
            if let Some(exp) = key.expires_at {
                if exp <= chrono::Utc::now() {
                    continue;
                }
            }
            keys.entry(key.key_prefix.clone())
                .or_default()
                .push(Arc::new(key.clone()));
        }

        let jwt_default = match &snapshot.jwt {
            Some(policy) => Some(Arc::new(CompiledJwt::from_policy(policy)?)),
            None => None,
        };

        Ok(Self {
            version: snapshot.config_version,
            routes,
            keys,
            jwt_default,
        })
    }

    pub fn match_route(&self, host: Option<&str>, path: &str, method: &http::Method) -> Option<&CompiledRoute> {
        self.routes
            .iter()
            .find(|r| r.matches_host(host) && r.matches_path(path) && r.allows_method(method))
    }
}

fn compile_route(route: &RouteConfig) -> Result<CompiledRoute, String> {
    if route.upstreams.is_empty() {
        return Err(format!("route {} has no upstreams", route.route_id));
    }
    let allow_nets = parse_nets(&route.ip_allowlist)?;
    let deny_nets = parse_nets(&route.ip_denylist)?;
    let jwt = match &route.jwt {
        Some(policy) => Some(CompiledJwt::from_policy(policy)?),
        None => None,
    };
    Ok(CompiledRoute {
        host: route.host.as_ref().map(|h| h.to_ascii_lowercase()),
        path_prefix: normalize_prefix(&route.path_prefix),
        allow_nets,
        deny_nets,
        jwt,
        cfg: route.clone(),
    })
}

fn parse_nets(entries: &[String]) -> Result<Vec<IpNet>, String> {
    entries
        .iter()
        .map(|raw| {
            raw.parse::<IpNet>()
                .or_else(|_| raw.parse::<IpAddr>().map(IpNet::from))
                .map_err(|_| format!("invalid CIDR/IP `{raw}`"))
        })
        .collect()
}

fn normalize_prefix(prefix: &str) -> String {
    let trimmed = prefix.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else if trimmed.starts_with('/') {
        trimmed.to_string()
    } else {
        format!("/{trimmed}")
    }
}

/// Fast-path overlays applied on top of the versioned snapshot. They survive
/// snapshot swaps (a revocation is never undone by a stale config publish).
#[derive(Default)]
pub struct Overlays {
    pub revoked_keys: DashSet<Uuid>,
    pub blocked_ips: DashMap<Uuid, Vec<IpNet>>,
}

impl Overlays {
    pub fn revoke_key(&self, key_id: Uuid) {
        self.revoked_keys.insert(key_id);
    }

    pub fn block_ip(&self, event: &IpBlockedEvent) {
        if let Ok(net) = event.ip.parse::<IpNet>() {
            self.blocked_ips.entry(event.tenant_id).or_default().push(net);
        }
    }

    pub fn is_blocked(&self, tenant_id: Uuid, ip: IpAddr) -> bool {
        self.blocked_ips
            .get(&tenant_id)
            .map(|nets| nets.iter().any(|n| n.contains(&ip)))
            .unwrap_or(false)
    }
}

/// Shared state handed to every request task.
pub struct AppState {
    pub config: ArcSwap<CompiledConfig>,
    pub metrics: Arc<Metrics>,
    pub overlays: Overlays,
    pub upstreams: UpstreamPool,
    pub redis: tokio::sync::RwLock<Option<redis::aio::ConnectionManager>>,
    pub nats_connected: std::sync::atomic::AtomicBool,
    pub allow_private_upstreams: bool,
}

impl AppState {
    pub fn new(metrics: Arc<Metrics>, allow_private_upstreams: bool) -> Self {
        Self {
            config: ArcSwap::from_pointee(CompiledConfig::empty()),
            metrics,
            overlays: Overlays::default(),
            upstreams: UpstreamPool::new(),
            redis: tokio::sync::RwLock::new(None),
            nats_connected: std::sync::atomic::AtomicBool::new(false),
            allow_private_upstreams,
        }
    }

    pub fn snapshot(&self) -> Arc<CompiledConfig> {
        self.config.load_full()
    }

    /// Best-effort accessor for the shared Redis connection manager.
    pub async fn redis_conn(&self) -> Option<redis::aio::ConnectionManager> {
        self.redis.read().await.clone()
    }

    pub async fn set_redis(&self, conn: redis::aio::ConnectionManager) {
        *self.redis.write().await = Some(conn);
    }

    /// Atomically swap in a new compiled config. Old snapshots are dropped when
    /// the last in-flight request holding them completes.
    pub fn apply(&self, next: CompiledConfig) {
        let version = next.version;
        self.config.store(Arc::new(next));
        self.metrics.config_version.set(version as f64);
        self.metrics.config_reloads.inc();
    }
}

pub fn lb_algorithm_str(alg: LbAlgorithm) -> &'static str {
    match alg {
        LbAlgorithm::RoundRobin => "round_robin",
        LbAlgorithm::LeastConn => "least_conn",
    }
}
