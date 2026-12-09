//! API key generation + hashing (control-plane side).
//!
//! Format: `fg_live_<8-char-prefix>_<32-char-secret>` using a CSPRNG.
//! Only the prefix and HMAC-SHA256(pepper, raw) are persisted.

use rand::RngCore;

pub const API_KEY_PREFIX: &str = "fg_live_";
const PREFIX_LEN: usize = 8;
const SECRET_LEN: usize = 32;
const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

pub struct GeneratedKey {
    /// Full secret; returned to the caller exactly once.
    pub raw: String,
    pub prefix: String,
    pub hash: String,
}

/// Generate a new API key using OS entropy.
pub fn generate_api_key(pepper: &str) -> GeneratedKey {
    let mut rng = rand::rngs::OsRng;
    let prefix = random_string(&mut rng, PREFIX_LEN);
    let secret = random_string(&mut rng, SECRET_LEN);
    let raw = format!("{API_KEY_PREFIX}{prefix}_{secret}");
    let hash = fluxgate_shared::hash_api_key(pepper, &raw);
    GeneratedKey { raw, prefix, hash }
}

fn random_string(rng: &mut impl RngCore, len: usize) -> String {
    let mut out = String::with_capacity(len);
    let mut buf = [0u8; 64];
    while out.len() < len {
        rng.fill_bytes(&mut buf);
        for b in buf {
            if out.len() == len {
                break;
            }
            // Rejection-free mapping is fine here; slight modulo bias on a
            // 62-char alphabet is negligible for a 32-char secret and the
            // prefix is non-secret anyway.
            out.push(ALPHABET[(b as usize) % ALPHABET.len()] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_keys_parse_and_verify() {
        let pepper = "test-pepper";
        let key = generate_api_key(pepper);
        assert!(key.raw.starts_with(API_KEY_PREFIX));
        let prefix = fluxgate_shared::api_key_lookup_prefix(&key.raw).expect("valid shape");
        assert_eq!(prefix, key.prefix);
        assert!(fluxgate_shared::verify_api_key(pepper, &key.raw, &key.hash));
        assert!(!fluxgate_shared::verify_api_key(pepper, &format!("{}x", key.raw), &key.hash));
    }
}
