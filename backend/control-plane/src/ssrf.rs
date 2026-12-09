//! Upstream URL validation — anti-SSRF enforcement at configuration time.

use std::net::IpAddr;

use ipnet::IpNet;

/// Ranges that are never acceptable as an upstream target in production.
pub fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local() // 169.254.0.0/16 incl. cloud metadata
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || (v4.octets()[0] == 100 && (64..128).contains(&v4.octets()[1])) // 100.64/10 CGNAT
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
                || v6.to_ipv4_mapped().map(|v4| {
                    v4.is_loopback() || v4.is_private() || v4.is_link_local()
                }).unwrap_or(false)
        }
    }
}

/// Validate one upstream URL. Resolves DNS and rejects private targets unless
/// `allow_private` is enabled (local dev).
pub async fn validate_upstream(url: &str, allow_private: bool) -> Result<(), String> {
    let parsed = url
        .parse::<http::Uri>()
        .map_err(|_| format!("`{url}` is not a valid absolute URL"))?;
    match parsed.scheme_str() {
        Some("http") | Some("https") => {}
        _ => return Err(format!("`{url}` must use http or https")),
    }
    let host = parsed.host().ok_or_else(|| format!("`{url}` is missing a host"))?;

    // Literal IP: check directly, no DNS.
    if let Ok(ip) = host.parse::<IpAddr>() {
        if is_forbidden_ip(ip) && !allow_private {
            return Err(format!(
                "`{url}` targets a private/reserved address ({ip}); set LOCAL_DEV_ALLOW_PRIVATE_UPSTREAMS=true for local testing"
            ));
        }
        return Ok(());
    }

    if allow_private {
        return Ok(());
    }

    let port = parsed.port_u16().unwrap_or(if parsed.scheme_str() == Some("https") { 443 } else { 80 });
    let addrs = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| format!("cannot resolve `{host}`: {e}"))?;
    let mut resolved = false;
    for addr in addrs {
        resolved = true;
        if is_forbidden_ip(addr.ip()) {
            return Err(format!(
                "`{url}` resolves to a private/reserved address ({}); blocked to prevent SSRF",
                addr.ip()
            ));
        }
    }
    if !resolved {
        return Err(format!("`{host}` did not resolve to any address"));
    }
    Ok(())
}

/// Validate a CIDR or single IP string.
pub fn validate_cidr(raw: &str) -> Result<(), String> {
    if raw.parse::<IpNet>().is_ok() || raw.parse::<IpAddr>().is_ok() {
        Ok(())
    } else {
        Err(format!("`{raw}` is not a valid IP or CIDR range"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_metadata_endpoint() {
        assert!(is_forbidden_ip("169.254.169.254".parse().unwrap()));
        assert!(is_forbidden_ip("127.0.0.1".parse().unwrap()));
        assert!(is_forbidden_ip("10.1.2.3".parse().unwrap()));
        assert!(!is_forbidden_ip("93.184.216.34".parse().unwrap()));
    }

    #[tokio::test]
    async fn blocks_private_upstream_without_flag() {
        let err = validate_upstream("http://127.0.0.1:9001", false).await.unwrap_err();
        assert!(err.contains("private"));
        assert!(validate_upstream("http://127.0.0.1:9001", true).await.is_ok());
    }
}
