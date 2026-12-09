//! API key generation/verification helpers.
//!
//! Format: `fg_live_<8-char-prefix>_<32-char-secret>`
//! Storage: only `key_prefix` + `HMAC-SHA256(pepper, raw_key)` (lowercase hex).
//! The pepper is an environment secret and is never persisted.

use hmac::{Hmac, Mac};
use sha2::Sha256;

pub const API_KEY_PREFIX: &str = "fg_live_";

/// Returns the 8-character lookup prefix of a raw API key, if the shape is
/// valid. The prefix is safe to store/display.
pub fn api_key_lookup_prefix(raw: &str) -> Option<&str> {
    let mut parts = raw.split('_');
    match (parts.next(), parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some("fg"), Some("live"), Some(prefix), Some(secret), None)
            if prefix.len() == 8 && secret.len() == 32 =>
        {
            Some(prefix)
        }
        _ => None,
    }
}

/// HMAC-SHA256 digest of the raw key, hex encoded.
pub fn hash_api_key(pepper: &str, raw_key: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(pepper.as_bytes())
        .expect("HMAC accepts keys of any size");
    mac.update(raw_key.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// Constant-time verification of a presented key against a stored digest.
pub fn verify_api_key(pepper: &str, raw_key: &str, expected_hash: &str) -> bool {
    use subtle::ConstantTimeEq;
    let actual = hash_api_key(pepper, raw_key);
    let actual = actual.as_bytes();
    let expected = expected_hash.as_bytes();
    if actual.len() != expected.len() {
        return false;
    }
    actual.ct_eq(expected).into()
}
