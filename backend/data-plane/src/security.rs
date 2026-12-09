//! Edge security: header sanitization, IP resolution and authentication.

use std::net::IpAddr;

use fluxgate_shared::{verify_api_key, ApiKeyRecord};
use http::{HeaderMap, HeaderName, HeaderValue};
use ipnet::IpNet;

use crate::state::{CompiledConfig, CompiledRoute};

/// Hop-by-hop headers that must never be forwarded (RFC 7230 §6.1) plus
/// infrastructure headers that leak internal topology.
pub const STRIPPED_REQUEST_HEADERS: &[&str] = &[
    "connection",
    "proxy-connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "host",
    "content-length",
    // Identity / internal-trust headers: an external client must never be able
    // to assert who it is or what scopes it holds.
    "x-tenant-id",
    "x-consumer-id",
    "x-authenticated-scopes",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-forwarded-proto",
    "x-real-ip",
    "x-fluxgate-internal",
    // The credential itself is consumed at the edge.
    "x-api-key",
];

pub const STRIPPED_RESPONSE_HEADERS: &[&str] = &[
    "connection",
    "proxy-connection",
    "keep-alive",
    "transfer-encoding",
    "upgrade",
    "server",
    "x-powered-by",
];

/// Extract the client IP. Only trusts `X-Forwarded-For` when the immediate peer
/// is itself loopback/private (i.e. behind the local proxy/load balancer), which
/// keeps the header spoofable-proof on the public path.
pub fn resolve_client_ip(peer: IpAddr, headers: &HeaderMap) -> IpAddr {
    let peer_trusted = peer.is_loopback() || crate::upstream::is_private_or_reserved_ip(peer);
    if !peer_trusted {
        return peer;
    }
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|list| list.split(',').next())
        .and_then(|first| first.trim().parse::<IpAddr>().ok())
        .unwrap_or(peer)
}

/// IP allow/deny evaluation. Deny always wins; an empty allowlist allows all.
pub fn ip_allowed(route: &CompiledRoute, ip: IpAddr) -> IpRule {
    if route.deny_nets.iter().any(|n: &IpNet| n.contains(&ip)) {
        return IpRule::Denied;
    }
    if !route.allow_nets.is_empty() && !route.allow_nets.iter().any(|n| n.contains(&ip)) {
        return IpRule::NotAllowed;
    }
    IpRule::Allowed
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpRule {
    Allowed,
    Denied,
    NotAllowed,
}

impl IpRule {
    pub fn reason(&self) -> &'static str {
        match self {
            IpRule::Allowed => "allowed",
            IpRule::Denied => "denylist",
            IpRule::NotAllowed => "allowlist",
        }
    }
}

pub enum AuthOutcome {
    /// Authenticated: subject used for rate-limit/cache partitioning.
    Ok {
        subject: String,
        key: Option<ApiKeyRecord>,
    },
    /// Route is public.
    Anonymous,
    Rejected {
        scheme: &'static str,
        message: &'static str,
    },
}

/// Authenticate a request against the route's policy.
///
/// - `api_key*` modes require `X-API-Key`
/// - `jwt*` modes require `Authorization: Bearer <jwt>`
/// - `api_key_or_jwt` accepts whichever is present
pub fn authenticate(
    route: &CompiledRoute,
    config: &CompiledConfig,
    headers: &HeaderMap,
    pepper: &str,
    overlays: &crate::state::Overlays,
) -> AuthOutcome {
    if route.is_public() {
        return AuthOutcome::Anonymous;
    }

    let api_key = headers.get("x-api-key").and_then(|v| v.to_str().ok());
    let bearer = headers
        .get(http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")));

    let want_key = route.allows_api_key();
    let want_jwt = route.allows_jwt();

    // --- API key path -------------------------------------------------------
    if want_key {
        if let Some(raw) = api_key {
            match lookup_api_key(config, headers, raw, pepper, overlays, route) {
                Ok(record) => {
                    return AuthOutcome::Ok {
                        subject: format!("key:{}", record.key_id),
                        key: Some(record),
                    }
                }
                Err(msg) => {
                    if want_jwt && bearer.is_some() {
                        // fall through to JWT attempt
                    } else {
                        return AuthOutcome::Rejected {
                            scheme: "api_key",
                            message: msg,
                        };
                    }
                }
            }
        } else if !want_jwt {
            return AuthOutcome::Rejected {
                scheme: "api_key",
                message: "missing X-API-Key header",
            };
        }
    }

    // --- JWT path -----------------------------------------------------------
    if want_jwt {
        let Some(token) = bearer else {
            return AuthOutcome::Rejected {
                scheme: "jwt",
                message: "missing bearer token",
            };
        };
        let compiled = route
            .jwt
            .as_ref()
            .or(config.jwt_default.as_deref());
        let Some(jwt) = compiled else {
            return AuthOutcome::Rejected {
                scheme: "jwt",
                message: "route has no JWT verification key configured",
            };
        };
        if jwt.verify(token) {
            return AuthOutcome::Ok {
                subject: format!("jwt:{}", short_hash(token)),
                key: None,
            };
        }
        return AuthOutcome::Rejected {
            scheme: "jwt",
            message: "invalid, expired or unverifiable token",
        };
    }

    AuthOutcome::Rejected {
        scheme: "none",
        message: "no acceptable credential supplied",
    }
}

fn lookup_api_key(
    config: &CompiledConfig,
    _headers: &HeaderMap,
    raw: &str,
    pepper: &str,
    overlays: &crate::state::Overlays,
    route: &CompiledRoute,
) -> Result<ApiKeyRecord, &'static str> {
    let prefix = fluxgate_shared::api_key_lookup_prefix(raw).ok_or("malformed API key")?;
    let candidates = config
        .keys
        .get(prefix)
        .ok_or("unknown or revoked API key")?;

    for record in candidates {
        if record.tenant_id != route.cfg.tenant_id {
            continue;
        }
        if record.api_id != route.cfg.api_id {
            continue;
        }
        if overlays.revoked_keys.contains(&record.key_id) {
            continue;
        }
        if let Some(exp) = record.expires_at {
            if exp <= chrono::Utc::now() {
                continue;
            }
        }
        if verify_api_key(pepper, raw, &record.key_hash) {
            return Ok((**record).clone());
        }
    }
    Err("unknown or revoked API key")
}

fn short_hash(token: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(token.as_bytes());
    hex::encode(&digest[..8])
}

/// Remove hop-by-hop + spoofable headers before forwarding to the upstream.
pub fn sanitize_request_headers(headers: &HeaderMap) -> HeaderMap {
    let mut out = HeaderMap::with_capacity(headers.len());
    for (name, value) in headers.iter() {
        if STRIPPED_REQUEST_HEADERS
            .iter()
            .any(|s| name.as_str().eq_ignore_ascii_case(s))
        {
            continue;
        }
        out.append(name.clone(), value.clone());
    }
    out
}

/// Build sanitized response headers for the client.
pub fn sanitize_response_headers(headers: &HeaderMap) -> HeaderMap {
    let mut out = HeaderMap::with_capacity(headers.len());
    for (name, value) in headers.iter() {
        if STRIPPED_RESPONSE_HEADERS
            .iter()
            .any(|s| name.as_str().eq_ignore_ascii_case(s))
        {
            continue;
        }
        out.append(name.clone(), value.clone());
    }
    out
}

pub fn header_name(raw: &str) -> Option<HeaderName> {
    HeaderName::try_from(raw).ok()
}

pub fn header_value(raw: &str) -> Option<HeaderValue> {
    HeaderValue::try_from(raw).ok()
}
