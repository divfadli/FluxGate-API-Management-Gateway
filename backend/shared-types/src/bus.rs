//! NATS subject names + fast-path invalidation events.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub mod subjects {
    /// Full versioned snapshot publish (Control Plane -> Data Plane).
    pub const CONFIG_UPDATED: &str = "fluxgate.config.updated";
    /// Fast-path API key revocation.
    pub const KEY_REVOKED: &str = "fluxgate.key.revoked";
    /// Fast-path IP block.
    pub const IP_BLOCKED: &str = "fluxgate.ip.blocked";
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyRevokedEvent {
    #[serde(default = "default_key_event")]
    pub event_type: String,
    pub key_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_prefix: Option<String>,
    pub timestamp: DateTime<Utc>,
}

fn default_key_event() -> String {
    "KEY_REVOKED".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpBlockedEvent {
    #[serde(default = "default_ip_event")]
    pub event_type: String,
    pub tenant_id: Uuid,
    /// Single IP or CIDR range.
    pub ip: String,
    pub timestamp: DateTime<Utc>,
}

fn default_ip_event() -> String {
    "IP_BLOCKED".to_string()
}
