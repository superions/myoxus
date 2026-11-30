// SPDX-License-Identifier: AGPL-3.0-or-later
//! On-demand HTTPS Client ID Metadata Document (CIMD) resolver with bounded
//! SSRF protection, strict TLS, manual redirect validation, and response-size
//! limits.

use async_trait::async_trait;
use futures_util::StreamExt;
use moka::future::Cache;
use myoxus_application::mcp_oauth::{
  CimdClientResolver, McpOAuthError, VerifiedCimdClient, is_loopback_url, oauth_api_key_name,
};
use reqwest::StatusCode;
use reqwest::Url;
use reqwest::header::LOCATION;
use serde::Deserialize;
use std::error::Error as StdError;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tracing::{debug, instrument, warn};

use crate::tls::{ValidatedCaBundle, build_http_client_with_resolver};

const MAX_CIMD_RESPONSE_BYTES: usize = 64 * 1024;
const MAX_CIMD_REDIRECTS: usize = 3;
const CIMD_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const CIMD_TOTAL_TIMEOUT: Duration = Duration::from_secs(10);
const CIMD_CACHE_MAX_CAPACITY: u64 = 256;
const CIMD_CACHE_TTL: Duration = Duration::from_secs(300);

#[derive(Debug)]
struct BlockedAddressError(String);

impl fmt::Display for BlockedAddressError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(&self.0)
  }
}

impl StdError for BlockedAddressError {}

/// DNS resolver that rejects any non-public IP address at connection time so
/// initial requests, redirects, and DNS rebinding can never reach loopback,
/// RFC1918, link-local, CGNAT, or ULA destinations.
#[derive(Clone, Copy)]
struct CimdDnsResolver {
  allow_loopback_for_tests: bool,
}

impl reqwest::dns::Resolve for CimdDnsResolver {
  fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
    let hostname = name.as_str().to_owned();
    let allow_loopback = self.allow_loopback_for_tests;
    Box::pin(async move {
      let resolved: Vec<SocketAddr> = tokio::net::lookup_host((hostname.as_str(), 0))
        .await
        .map_err(|err| {
          Box::new(BlockedAddressError(format!("DNS lookup failed: {err}"))) as Box<dyn StdError + Send + Sync>
        })?
        .collect();
      if resolved.is_empty() {
        return Err(
          Box::new(BlockedAddressError("DNS lookup returned no addresses".into())) as Box<dyn StdError + Send + Sync>
        );
      }
      for addr in &resolved {
        if !is_allowed_cimd_ip(addr.ip(), allow_loopback) {
          return Err(Box::new(BlockedAddressError(
            "CIMD destination resolves to a non-public address".into(),
          )) as Box<dyn StdError + Send + Sync>);
        }
      }
      Ok(Box::new(resolved.into_iter()) as reqwest::dns::Addrs)
    })
  }
}

fn is_allowed_cimd_ip(ip: IpAddr, allow_loopback: bool) -> bool {
  if allow_loopback && ip.is_loopback() {
    return true;
  }
  !is_non_public_ip(ip)
}

fn is_non_public_ip(address: IpAddr) -> bool {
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

#[derive(Debug, Deserialize)]
struct RawCimdDocument {
  client_id: String,
  #[serde(default)]
  client_name: Option<String>,
  #[serde(default)]
  redirect_uris: Vec<String>,
  #[serde(default)]
  grant_types: Option<Vec<String>>,
  #[serde(default)]
  response_types: Option<Vec<String>>,
  #[serde(default)]
  token_endpoint_auth_method: Option<String>,
}

/// Validates and parses an HTTPS CIMD URL prior to network resolution.
pub fn validate_cimd_url(raw: &str, allow_loopback: bool) -> Result<Url, McpOAuthError> {
  if raw.is_empty() || raw.len() > 2048 {
    return Err(McpOAuthError::InvalidClient(
      "client_id must be a bounded HTTPS metadata URL".into(),
    ));
  }
  let url = Url::parse(raw).map_err(|_| McpOAuthError::InvalidClient("client_id is not a valid URL".into()))?;
  if url.scheme() != "https" {
    return Err(McpOAuthError::InvalidClient(
      "CIMD client_id must use the https scheme".into(),
    ));
  }
  if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
    return Err(McpOAuthError::InvalidClient(
      "CIMD client_id must not contain credentials or fragments".into(),
    ));
  }
  if url.path().is_empty() || url.path() == "/" {
    return Err(McpOAuthError::InvalidClient(
      "CIMD client_id must include a non-root path".into(),
    ));
  }
  let host = url
    .host_str()
    .ok_or_else(|| McpOAuthError::InvalidClient("CIMD client_id is missing host".into()))?;
  let stripped_host = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
  if !allow_loopback && (stripped_host.eq_ignore_ascii_case("localhost") || stripped_host.ends_with(".localhost")) {
    return Err(McpOAuthError::InvalidClient(
      "CIMD host must not target localhost".into(),
    ));
  }
  if let Ok(ip) = stripped_host.parse::<IpAddr>()
    && !is_allowed_cimd_ip(ip, allow_loopback)
  {
    return Err(McpOAuthError::InvalidClient(
      "CIMD host must not target a non-public IP address".into(),
    ));
  }
  Ok(url)
}

/// Validates a parsed CIMD JSON payload against `expected_client_id` and
/// Myoxus's public-client + redirect rules.
pub fn validate_cimd_document(expected_client_id: &str, bytes: &[u8]) -> Result<VerifiedCimdClient, McpOAuthError> {
  let doc: RawCimdDocument =
    serde_json::from_slice(bytes).map_err(|_| McpOAuthError::InvalidClient("CIMD payload is not valid JSON".into()))?;

  if doc.client_id != expected_client_id {
    return Err(McpOAuthError::InvalidClient(
      "CIMD client_id does not match requested client_id".into(),
    ));
  }

  let auth_method = doc.token_endpoint_auth_method.as_deref().unwrap_or("");
  if auth_method != "none" {
    return Err(McpOAuthError::InvalidClient(
      "CIMD token_endpoint_auth_method must be 'none'".into(),
    ));
  }

  if doc.redirect_uris.is_empty() || doc.redirect_uris.len() > 32 {
    return Err(McpOAuthError::InvalidClient(
      "CIMD must declare between 1 and 32 redirect_uris".into(),
    ));
  }

  let mut validated_redirects = Vec::with_capacity(doc.redirect_uris.len());
  for uri in &doc.redirect_uris {
    if uri.is_empty() || uri.contains('*') {
      return Err(McpOAuthError::InvalidRedirectUri(
        "CIMD redirect_uri must not be empty or contain wildcards".into(),
      ));
    }
    let parsed = Url::parse(uri)
      .map_err(|_| McpOAuthError::InvalidRedirectUri("CIMD contains a malformed redirect_uri".into()))?;
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.fragment().is_some() {
      return Err(McpOAuthError::InvalidRedirectUri(
        "CIMD redirect_uri must not contain userinfo or fragments".into(),
      ));
    }
    match parsed.scheme() {
      "https" => {}
      "http" if is_loopback_url(&parsed) => {}
      _ => {
        return Err(McpOAuthError::InvalidRedirectUri(
          "CIMD redirect_uri must be https or http loopback".into(),
        ));
      }
    }
    validated_redirects.push(uri.clone());
  }

  let grant_types = doc
    .grant_types
    .unwrap_or_else(|| vec!["authorization_code".to_string()]);
  if !grant_types.iter().any(|g| g == "authorization_code") {
    return Err(McpOAuthError::InvalidClient(
      "CIMD grant_types must include authorization_code".into(),
    ));
  }

  if let Some(response_types) = doc.response_types
    && !response_types.iter().any(|rt| rt == "code")
  {
    return Err(McpOAuthError::InvalidClient(
      "CIMD response_types must include code".into(),
    ));
  }

  let parsed_id =
    Url::parse(&doc.client_id).map_err(|_| McpOAuthError::InvalidClient("CIMD client_id is invalid".into()))?;
  let client_origin = parsed_id.origin().ascii_serialization();
  let fallback_name = parsed_id.host_str().unwrap_or("MCP OAuth Client");
  let client_name = oauth_api_key_name(doc.client_name.as_deref().unwrap_or(fallback_name));

  Ok(VerifiedCimdClient {
    client_id: doc.client_id,
    client_name,
    client_origin,
    redirect_uris: validated_redirects,
    grant_types,
    token_endpoint_auth_method: "none".to_string(),
  })
}

/// Production SSRF-bounded HTTPS CIMD resolver backed by `reqwest` + `moka`.
#[derive(Clone)]
pub struct ReqwestCimdClientResolver {
  client: reqwest::Client,
  cache: Cache<String, VerifiedCimdClient>,
  allow_loopback_for_tests: bool,
}

impl std::fmt::Debug for ReqwestCimdClientResolver {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("ReqwestCimdClientResolver")
      .field("allow_loopback_for_tests", &self.allow_loopback_for_tests)
      .finish_non_exhaustive()
  }
}

impl ReqwestCimdClientResolver {
  /// Constructs the production CIMD resolver enforcing HTTPS-only, strict TLS,
  /// manual redirect re-validation, bounded body size, and public-IP-only DNS.
  pub fn new(ca_bundle: Option<&ValidatedCaBundle>) -> Result<Self, String> {
    Self::build(ca_bundle, false)
  }

  /// Constructs a CIMD resolver permitting local loopback HTTPS test fixtures
  /// signed by an explicit test CA bundle. Never used in production `ApiState`.
  pub fn new_allowing_loopback_for_tests(ca_bundle: Option<&ValidatedCaBundle>) -> Result<Self, String> {
    Self::build(ca_bundle, true)
  }

  fn build(ca_bundle: Option<&ValidatedCaBundle>, allow_loopback_for_tests: bool) -> Result<Self, String> {
    let builder = reqwest::Client::builder()
      .https_only(true)
      .redirect(reqwest::redirect::Policy::none())
      .connect_timeout(CIMD_CONNECT_TIMEOUT)
      .timeout(CIMD_TOTAL_TIMEOUT)
      .user_agent("Myoxus-MCP-OAuth/1.0");
    let resolver = Arc::new(CimdDnsResolver {
      allow_loopback_for_tests,
    });
    let client = build_http_client_with_resolver(builder, ca_bundle, resolver)?;
    let cache = Cache::builder()
      .max_capacity(CIMD_CACHE_MAX_CAPACITY)
      .time_to_live(CIMD_CACHE_TTL)
      .build();
    Ok(Self {
      client,
      cache,
      allow_loopback_for_tests,
    })
  }

  async fn fetch_cimd_bytes(&self, initial_url: Url) -> Result<(Vec<u8>, bool), McpOAuthError> {
    let mut current_url = initial_url;
    for hop in 0..=MAX_CIMD_REDIRECTS {
      let response = self
        .client
        .get(current_url.clone())
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|err| {
          warn!(hop, reason = crate::tls::http_error::reason(&err), "CIMD fetch failed");
          McpOAuthError::InvalidClient("failed to fetch client metadata document".into())
        })?;

      let status = response.status();
      if status.is_redirection() {
        if hop == MAX_CIMD_REDIRECTS {
          return Err(McpOAuthError::InvalidClient("CIMD exceeded redirect limit".into()));
        }
        let location = response
          .headers()
          .get(LOCATION)
          .and_then(|v| v.to_str().ok())
          .ok_or_else(|| McpOAuthError::InvalidClient("CIMD redirect missing Location".into()))?;
        let next_url = current_url
          .join(location)
          .map_err(|_| McpOAuthError::InvalidClient("CIMD redirect Location is invalid".into()))?;
        validate_cimd_url(next_url.as_str(), self.allow_loopback_for_tests)?;
        current_url = next_url;
        continue;
      }

      if status != StatusCode::OK {
        return Err(McpOAuthError::InvalidClient(format!(
          "CIMD endpoint returned HTTP {}",
          status.as_u16()
        )));
      }

      if let Some(len) = response.content_length()
        && len as usize > MAX_CIMD_RESPONSE_BYTES
      {
        return Err(McpOAuthError::InvalidClient(
          "CIMD response exceeds 64 KiB limit".into(),
        ));
      }

      let cacheable = !response
        .headers()
        .get(reqwest::header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|cc| {
          let lower = cc.to_ascii_lowercase();
          lower.contains("no-store") || lower.contains("no-cache") || lower.contains("max-age=0")
        });

      let mut body = Vec::with_capacity(4096);
      let mut stream = response.bytes_stream();
      while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| McpOAuthError::InvalidClient("failed reading CIMD response body".into()))?;
        if body.len().saturating_add(chunk.len()) > MAX_CIMD_RESPONSE_BYTES {
          return Err(McpOAuthError::InvalidClient(
            "CIMD response exceeds 64 KiB limit".into(),
          ));
        }
        body.extend_from_slice(&chunk);
      }

      return Ok((body, cacheable));
    }

    Err(McpOAuthError::InvalidClient(
      "CIMD resolution exhausted redirects".into(),
    ))
  }
}

#[async_trait]
impl CimdClientResolver for ReqwestCimdClientResolver {
  #[instrument(skip(self), fields(client_id = %client_id))]
  async fn resolve_client(&self, client_id: &str) -> Result<VerifiedCimdClient, McpOAuthError> {
    let url = validate_cimd_url(client_id, self.allow_loopback_for_tests)?;
    if let Some(cached) = self.cache.get(client_id).await {
      debug!(client_id = %client_id, "resolved CIMD from cache");
      return Ok(cached);
    }

    let (bytes, cacheable) = self.fetch_cimd_bytes(url).await?;
    let verified = validate_cimd_document(client_id, &bytes)?;
    if cacheable {
      self.cache.insert(client_id.to_string(), verified.clone()).await;
    }
    Ok(verified)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn cimd_url_validation_blocks_http_localhost_and_private_ips() {
    assert!(validate_cimd_url("https://antigravity.google/oauth/client-metadata.json", false).is_ok());
    assert!(validate_cimd_url("http://antigravity.google/oauth/client-metadata.json", false).is_err());
    assert!(validate_cimd_url("https://antigravity.google/", false).is_err());
    assert!(validate_cimd_url("https://localhost/client.json", false).is_err());
    assert!(validate_cimd_url("https://127.0.0.1/client.json", false).is_err());
    assert!(validate_cimd_url("https://10.0.0.1/client.json", false).is_err());
    assert!(validate_cimd_url("https://169.254.169.254/latest/meta-data", false).is_err());
    assert!(validate_cimd_url("https://[fd00::1]/client.json", false).is_err());
    assert!(validate_cimd_url("https://user:pass@antigravity.google/client.json", false).is_err());
    assert!(validate_cimd_url("https://antigravity.google/client.json#frag", false).is_err());
  }

  #[test]
  fn cimd_document_validation_enforces_self_id_public_auth_and_redirect_hygiene() {
    let valid = serde_json::json!({
      "client_id": "https://antigravity.google/oauth/client-metadata.json",
      "client_name": "Google Antigravity",
      "redirect_uris": [
        "https://antigravity.google/oauth-callback",
        "http://127.0.0.1/callback"
      ],
      "grant_types": ["authorization_code", "refresh_token"],
      "response_types": ["code"],
      "token_endpoint_auth_method": "none"
    });
    let parsed = validate_cimd_document(
      "https://antigravity.google/oauth/client-metadata.json",
      valid.to_string().as_bytes(),
    )
    .unwrap();
    assert_eq!(parsed.client_name, "Google Antigravity");
    assert_eq!(parsed.client_origin, "https://antigravity.google");
    assert!(parsed.supports_refresh_token());

    // Mismatched client_id fails closed
    assert!(validate_cimd_document("https://other.example/client.json", valid.to_string().as_bytes()).is_err());

    // Confidential client auth method rejected
    let confidential = serde_json::json!({
      "client_id": "https://antigravity.google/oauth/client-metadata.json",
      "redirect_uris": ["https://antigravity.google/oauth-callback"],
      "token_endpoint_auth_method": "client_secret_basic"
    });
    assert!(
      validate_cimd_document(
        "https://antigravity.google/oauth/client-metadata.json",
        confidential.to_string().as_bytes()
      )
      .is_err()
    );

    // Wildcard & non-loopback http redirect rejected
    for bad_redirect in [
      "https://antigravity.google/*",
      "http://evil.example.com/callback",
      "https://antigravity.google/callback#frag",
    ] {
      let bad = serde_json::json!({
        "client_id": "https://antigravity.google/oauth/client-metadata.json",
        "redirect_uris": [bad_redirect],
        "token_endpoint_auth_method": "none"
      });
      assert!(
        validate_cimd_document(
          "https://antigravity.google/oauth/client-metadata.json",
          bad.to_string().as_bytes()
        )
        .is_err(),
        "expected {bad_redirect} to be rejected"
      );
    }
  }
}
