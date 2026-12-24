// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shared SSRF protection for outbound HTTP adapters (CIMD, SIEM webhooks,
//! Workspace Automation webhooks, and SAML IdP metadata fetches).
//!
//! Enforces both pre-request URL validation (scheme, userinfo, fragment,
//! metadata/loopback hostnames, literal non-public IPs) and connection-time DNS
//! IP filtering via [`PublicIpDnsResolver`] with redirects disabled so DNS
//! rebinding and HTTP 3xx hops can never reach loopback, RFC1918, link-local,
//! CGNAT, or ULA addresses.

use std::error::Error as StdError;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use super::{ValidatedCaBundle, build_http_client_with_resolver};

/// Maximum permitted length for SSRF-guarded outbound HTTP URLs.
pub const MAX_SSRF_GUARDED_URL_LEN: usize = 2048;

/// Error surfaced inside reqwest's error chain when [`PublicIpDnsResolver`]
/// blocks a destination resolving to a non-public IP address.
#[derive(Debug)]
pub struct BlockedSsrfAddressError(pub String);

impl fmt::Display for BlockedSsrfAddressError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(&self.0)
  }
}

impl StdError for BlockedSsrfAddressError {}

/// Returns `true` when `error` (or any source in its chain) originated from
/// [`BlockedSsrfAddressError`].
pub fn is_blocked_ssrf_error(error: &(dyn StdError + 'static)) -> bool {
  let mut current: Option<&(dyn StdError + 'static)> = Some(error);
  while let Some(err) = current {
    if err.is::<BlockedSsrfAddressError>() {
      return true;
    }
    current = err.source();
  }
  false
}

/// DNS resolver that rejects any non-public IP address at connection time so
/// initial requests, redirects, and DNS rebinding can never reach loopback,
/// RFC1918, link-local, CGNAT, or ULA destinations.
#[derive(Debug, Clone, Copy)]
pub struct PublicIpDnsResolver {
  allow_loopback: bool,
}

impl PublicIpDnsResolver {
  pub const fn new(allow_loopback: bool) -> Self {
    Self { allow_loopback }
  }
}

impl reqwest::dns::Resolve for PublicIpDnsResolver {
  fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
    let host = name.as_str().to_owned();
    let allow_loopback = self.allow_loopback;
    Box::pin(async move {
      let resolved: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
        .await
        .map_err(|err| {
          Box::new(BlockedSsrfAddressError(format!("DNS resolution failed: {err}"))) as Box<dyn StdError + Send + Sync>
        })?
        .collect();
      if resolved.is_empty() {
        return Err(
          Box::new(BlockedSsrfAddressError("DNS lookup returned no addresses".into()))
            as Box<dyn StdError + Send + Sync>,
        );
      }
      for addr in &resolved {
        if !is_allowed_public_ip(addr.ip(), allow_loopback) {
          return Err(Box::new(BlockedSsrfAddressError(
            "outbound destination resolves to a non-public address".into(),
          )) as Box<dyn StdError + Send + Sync>);
        }
      }
      Ok(Box::new(resolved.into_iter()) as reqwest::dns::Addrs)
    })
  }
}

/// Returns `true` when `ip` is permitted by the public-only SSRF policy.
pub fn is_allowed_public_ip(ip: IpAddr, allow_loopback: bool) -> bool {
  if allow_loopback && ip.is_loopback() {
    return true;
  }
  !is_non_public_ip(ip)
}

/// Returns `true` for any IP address outside publicly routable unicast ranges.
pub fn is_non_public_ip(address: IpAddr) -> bool {
  match address {
    IpAddr::V4(v4) => is_non_public_ipv4(v4),
    IpAddr::V6(v6) => {
      v6.is_loopback()
        || v6.is_unspecified()
        || v6.to_ipv4_mapped().is_some_and(is_non_public_ipv4)
        || v6.is_unique_local()
        || v6.is_unicast_link_local()
        || v6.is_multicast()
        || v6.segments()[0..2] == [0x2001, 0x0db8]
    }
  }
}

fn is_non_public_ipv4(address: Ipv4Addr) -> bool {
  let [first, second, third, _] = address.octets();
  address.is_loopback()
    || address.is_unspecified()
    || address.is_private()
    || address.is_link_local()
    || address.is_multicast()
    || address.is_broadcast()
    || address.is_documentation()
    || (first == 100 && (64..=127).contains(&second))
    || (first == 192 && second == 0 && third == 0)
    || (first == 198 && matches!(second, 18 | 19))
    || first >= 240
}

/// Validates and parses an outbound HTTP(S) URL against static SSRF rules before
/// network resolution.
pub fn validate_public_http_url(raw: &str, allow_http: bool, allow_loopback: bool) -> Result<reqwest::Url, String> {
  let trimmed = raw.trim();
  if trimmed.is_empty() || trimmed.len() > MAX_SSRF_GUARDED_URL_LEN {
    return Err("outbound URL must be a bounded HTTP(S) URL".into());
  }
  let url = reqwest::Url::parse(trimmed).map_err(|_| "outbound URL is not a valid URL".to_string())?;
  let scheme_ok = if allow_http {
    matches!(url.scheme(), "http" | "https")
  } else {
    url.scheme() == "https"
  };
  if !scheme_ok {
    return Err(if allow_http {
      "outbound URL must use http or https scheme".into()
    } else {
      "outbound URL must use https scheme".into()
    });
  }
  if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
    return Err("outbound URL must not contain credentials or fragments".into());
  }
  let host = url
    .host_str()
    .ok_or_else(|| "outbound URL is missing host".to_string())?;
  let stripped = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
  if stripped.eq_ignore_ascii_case("metadata.google.internal")
    || stripped.eq_ignore_ascii_case("metadata.goog")
    || stripped.ends_with(".internal")
  {
    return Err("outbound URL must not target internal metadata hosts".into());
  }
  if !allow_loopback && (stripped.eq_ignore_ascii_case("localhost") || stripped.ends_with(".localhost")) {
    return Err("outbound URL must not target localhost".into());
  }
  if let Ok(ip) = stripped.parse::<IpAddr>()
    && !is_allowed_public_ip(ip, allow_loopback)
  {
    return Err("outbound URL must not target non-public IP ranges".into());
  }
  Ok(url)
}

/// Build an SSRF-hardened `reqwest::Client` using the server's immutable startup
/// CA bundle, [`PublicIpDnsResolver`], and disabled automatic redirects.
pub fn build_public_ssrf_http_client(
  builder: reqwest::ClientBuilder,
  bundle: Option<&ValidatedCaBundle>,
  allow_loopback: bool,
) -> Result<reqwest::Client, String> {
  let builder = builder.redirect(reqwest::redirect::Policy::none());
  let resolver = Arc::new(PublicIpDnsResolver::new(allow_loopback));
  build_http_client_with_resolver(builder, bundle, resolver)
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::net::Ipv6Addr;

  #[test]
  fn non_public_ip_classifier_blocks_loopback_private_link_local_cgnat_and_ula() {
    for blocked in [
      IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
      IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
      IpAddr::V4(Ipv4Addr::new(172, 16, 0, 1)),
      IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)),
      IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
      IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)),
      IpAddr::V4(Ipv4Addr::new(0, 0, 0, 0)),
      IpAddr::V4(Ipv4Addr::new(224, 0, 0, 1)),
      IpAddr::V4(Ipv4Addr::new(240, 0, 0, 1)),
      IpAddr::V6(Ipv6Addr::LOCALHOST),
      IpAddr::V6(Ipv6Addr::UNSPECIFIED),
      IpAddr::V6("fc00::1".parse().expect("ula")),
      IpAddr::V6("fe80::1".parse().expect("link-local")),
      IpAddr::V6("::ffff:169.254.169.254".parse().expect("v4-mapped metadata")),
      IpAddr::V6("::ffff:127.0.0.1".parse().expect("v4-mapped loopback")),
    ] {
      assert!(is_non_public_ip(blocked), "expected blocked IP: {blocked}");
      assert!(!is_allowed_public_ip(blocked, false), "expected denied: {blocked}");
    }

    for public in [
      IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)),
      IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
      IpAddr::V6("2606:2800:220:1:248:1893:25c8:1946".parse().expect("public v6")),
    ] {
      assert!(!is_non_public_ip(public), "expected public IP: {public}");
      assert!(is_allowed_public_ip(public, false), "expected allowed: {public}");
    }
  }

  #[test]
  fn validate_public_http_url_rejects_ssrf_targets_and_credentials() {
    for bad in [
      "http://127.0.0.1:8080/hook",
      "https://localhost/meta",
      "https://sub.localhost/meta",
      "https://169.254.169.254/latest/meta-data/",
      "https://[::ffff:169.254.169.254]/latest",
      "https://10.1.2.3/internal",
      "https://metadata.google.internal/computeMetadata/v1/",
      "https://user:pass@hooks.example.com/hook",
      "https://hooks.example.com/hook#frag",
      "file:///etc/passwd",
    ] {
      assert!(
        validate_public_http_url(bad, true, false).is_err(),
        "expected SSRF URL rejection for {bad}"
      );
    }

    assert!(validate_public_http_url("http://hooks.example.com/hook", false, false).is_err());
    assert!(validate_public_http_url("https://hooks.example.com/hook", false, false).is_ok());
    assert!(validate_public_http_url("http://127.0.0.1:9999/hook", true, true).is_ok());
  }
}
