//! Shared contracts between the FluxGate control plane, data plane and UI.
//!
//! Everything that crosses a process boundary (NATS payloads, bootstrap
//! snapshots, Redis key namespaces) is defined here once so both planes cannot
//! drift apart.

pub mod bus;
pub mod config;
pub mod keys;

pub use bus::{subjects, IpBlockedEvent, KeyRevokedEvent};
pub use config::{
    ApiKeyRecord, CachePolicy, CircuitBreakerPolicy, GatewaySnapshot, HeaderTransform, JwtPolicy,
    LbAlgorithm, Method, RateLimitPolicy, RouteConfig,
};
pub use keys::{api_key_lookup_prefix, hash_api_key, verify_api_key, API_KEY_PREFIX};
