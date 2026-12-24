// SPDX-License-Identifier: AGPL-3.0-or-later
//! Centralized Valkey/Redis connection and Sentinel HA primary-resolution layer.
//!
//! All server and CLI Redis consumers obtain command connections and dedicated
//! Pub/Sub connections through [`RedisConnector`], ensuring:
//! - Custom `additional_ca` trust is combined with the native root store across
//!   both direct `rediss://` links and Sentinel-discovered primaries.
//! - Direct single-endpoint deployments preserve existing behavior verbatim.
//! - Sentinel HA deployments re-resolve the active primary automatically on
//!   connection loss, `READONLY` responses after demotion, or Pub/Sub reconnects.

use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use redis::sentinel::{SentinelClient, SentinelClientBuilder, SentinelServerType};
use redis::{
  Client, ConnectionAddr, ErrorKind, IntoConnectionInfo, RedisError, RedisResult, Role, ServerErrorKind,
  TlsCertificates, TlsMode,
};
use tokio::sync::{Mutex, RwLock};
use tracing::{debug, info, warn};

use super::ValidatedCaBundle;

/// Sentinel HA configuration for one Redis role (or all roles by default).
#[derive(Clone, PartialEq, Eq)]
pub struct RedisSentinelEndpoint {
  /// Monitored primary service name (for example `"mymaster"`).
  pub master_name: String,
  /// Sentinel node URLs (`redis://host:26379` or `rediss://host:26379`).
  pub nodes: Vec<String>,
  /// Logical database index selected on resolved Redis primaries.
  pub db: i64,
  /// Optional Redis ACL username for resolved primaries.
  pub username: Option<String>,
  /// Optional Redis password for resolved primaries. Redacted in `Debug`.
  pub password: Option<String>,
  /// Connect to Sentinel-resolved Redis primaries over verified TLS.
  pub tls: bool,
  /// Optional Sentinel ACL username.
  pub sentinel_username: Option<String>,
  /// Optional Sentinel authentication password. Redacted in `Debug`.
  pub sentinel_password: Option<String>,
}

impl fmt::Debug for RedisSentinelEndpoint {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.debug_struct("RedisSentinelEndpoint")
      .field("master_name", &self.master_name)
      .field("node_count", &self.nodes.len())
      .field("db", &self.db)
      .field("username", &self.username.as_ref().map(|_| "[SET]"))
      .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
      .field("tls", &self.tls)
      .field("sentinel_username", &self.sentinel_username.as_ref().map(|_| "[SET]"))
      .field(
        "sentinel_password",
        &self.sentinel_password.as_ref().map(|_| "[REDACTED]"),
      )
      .finish()
  }
}

/// Configured Redis transport target for one role.
#[derive(Clone, Debug)]
pub enum RedisEndpoint {
  /// Traditional single-endpoint URL (`redis://` or `rediss://`).
  Direct(String),
  /// Valkey/Redis Sentinel HA primary discovery.
  Sentinel(RedisSentinelEndpoint),
}

/// Build combined native + optional `additional_ca` TLS roots for `redis-rs`.
///
/// `redis-rs`'s `root_cert` replaces the default root store rather than
/// extending it; loading native certs first preserves public CA trust while
/// adding operator-supplied private anchors.
fn build_tls_certificates(bundle: &ValidatedCaBundle) -> Result<TlsCertificates, String> {
  let native = rustls_native_certs_redis::load_native_certs();
  if !native.errors.is_empty() {
    return Err("Redis native trust store could not be loaded".to_string());
  }
  let mut roots = Vec::new();
  for der in native.certs {
    roots.extend_from_slice(pem::encode(&pem::Pem::new("CERTIFICATE", der.as_ref())).as_bytes());
  }
  roots.extend_from_slice(bundle.pem());
  Ok(TlsCertificates {
    client_tls: None,
    root_cert: Some(roots),
  })
}

/// Build one reusable direct client for a Redis role. Plaintext URLs are
/// unchanged; `rediss://` keeps certificate and hostname verification enabled.
pub fn client(url: &str, bundle: Option<&ValidatedCaBundle>) -> Result<Client, String> {
  let info = url
    .into_connection_info()
    .map_err(|_| "invalid redis url".to_string())?;
  match info.addr() {
    ConnectionAddr::TcpTls { insecure: true, .. } => {
      return Err("insecure Redis TLS is not supported".into());
    }
    ConnectionAddr::TcpTls { .. } => {}
    _ => return Client::open(info).map_err(|_| "invalid redis configuration".into()),
  }
  let Some(bundle) = bundle else {
    return Client::open(info).map_err(|_| "invalid Redis TLS configuration".into());
  };
  let certs = build_tls_certificates(bundle)?;
  Client::build_with_tls(info, certs).map_err(|_| "Redis TLS client initialization failed".to_string())
}

struct CachedManager {
  generation: u64,
  manager: redis::aio::ConnectionManager,
}

enum ConnectorBackend {
  Direct {
    client: Client,
    target_summary: String,
  },
  Sentinel {
    sentinel: Mutex<SentinelClient>,
    target_summary: String,
  },
}

/// Single centralized connector for direct and Sentinel-backed Redis roles.
///
/// Owns a shared multiplexed [`redis::aio::ConnectionManager`] for commands
/// (re-resolved single-flight via Sentinel on failover/disconnect/`READONLY`)
/// and opens dedicated Pub/Sub connections against the current primary.
pub struct RedisConnector {
  backend: ConnectorBackend,
  cached_manager: RwLock<Option<CachedManager>>,
  refresh_lock: Mutex<()>,
  generation: AtomicU64,
}

impl fmt::Debug for RedisConnector {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.debug_struct("RedisConnector")
      .field("mode", &if self.is_sentinel() { "sentinel" } else { "direct" })
      .field("target", &self.describe_target())
      .finish_non_exhaustive()
  }
}

impl RedisConnector {
  /// Build a connector from a [`RedisEndpoint`] and optional startup CA bundle.
  pub fn new(endpoint: RedisEndpoint, bundle: Option<&ValidatedCaBundle>) -> Result<Self, String> {
    match endpoint {
      RedisEndpoint::Direct(url) => {
        let direct_client = client(&url, bundle)?;
        Ok(Self::from_client(direct_client))
      }
      RedisEndpoint::Sentinel(spec) => Self::from_sentinel(spec, bundle),
    }
  }

  /// Wrap an already constructed direct `redis::Client` in a connector.
  pub fn from_client(client: Client) -> Self {
    // ConnectionAddr excludes authentication; never format raw URLs or credentials.
    let target_summary = format!(
      "target={} db={}",
      client.get_connection_info().addr(),
      client.get_connection_info().redis_settings().db()
    );
    Self {
      backend: ConnectorBackend::Direct { client, target_summary },
      cached_manager: RwLock::new(None),
      refresh_lock: Mutex::new(()),
      generation: AtomicU64::new(0),
    }
  }

  fn from_sentinel(spec: RedisSentinelEndpoint, bundle: Option<&ValidatedCaBundle>) -> Result<Self, String> {
    let master_name = spec.master_name.trim();
    if master_name.is_empty() {
      return Err("redis.sentinel.master_name must not be empty".to_string());
    }
    if spec.nodes.is_empty() {
      return Err("redis.sentinel.nodes must contain at least one sentinel URL".to_string());
    }
    if spec.db < 0 {
      return Err("redis.sentinel.db must be >= 0".to_string());
    }

    let mut sentinel_addrs = Vec::with_capacity(spec.nodes.len());
    let mut sentinel_tls: Option<bool> = None;
    let mut derived_sentinel_username = spec.sentinel_username.clone();
    let mut derived_sentinel_password = spec.sentinel_password.clone();

    for raw_node in &spec.nodes {
      let trimmed = raw_node.trim();
      if trimmed.is_empty() {
        return Err("redis.sentinel.nodes must not contain empty entries".to_string());
      }
      let info = trimmed
        .into_connection_info()
        .map_err(|_| "invalid redis sentinel node URL".to_string())?;
      let is_tls = match info.addr() {
        ConnectionAddr::TcpTls { insecure: true, .. } => {
          return Err("insecure Redis Sentinel TLS is not supported".to_string());
        }
        ConnectionAddr::TcpTls { .. } => true,
        ConnectionAddr::Tcp(_, _) => false,
        _ => return Err("redis sentinel nodes must use TCP or TLS URLs".to_string()),
      };
      if let Some(prev_tls) = sentinel_tls
        && prev_tls != is_tls
      {
        return Err("redis.sentinel.nodes must not mix redis:// and rediss:// schemes".to_string());
      }
      sentinel_tls = Some(is_tls);

      let settings = info.redis_settings();
      if derived_sentinel_username.is_none()
        && let Some(user) = settings.username()
      {
        derived_sentinel_username = Some(user.to_string());
      }
      if derived_sentinel_password.is_none()
        && let Some(pass) = settings.password()
      {
        derived_sentinel_password = Some(pass.to_string());
      }
      sentinel_addrs.push(info.addr().clone());
    }

    let sentinel_uses_tls = sentinel_tls.unwrap_or(false);
    let mut builder = SentinelClientBuilder::new(sentinel_addrs, master_name, SentinelServerType::Master)
      .map_err(|_| "invalid Redis Sentinel configuration".to_string())?;

    builder = builder.set_client_to_redis_db(spec.db);
    if let Some(username) = spec.username.as_deref().filter(|s| !s.is_empty()) {
      builder = builder.set_client_to_redis_username(username);
    }
    if let Some(password) = spec.password.as_deref().filter(|s| !s.is_empty()) {
      builder = builder.set_client_to_redis_password(password);
    }
    if spec.tls {
      builder = builder.set_client_to_redis_tls_mode(TlsMode::Secure);
      if let Some(bundle) = bundle {
        builder = builder.set_client_to_redis_certificates(build_tls_certificates(bundle)?);
      }
    }

    if let Some(username) = derived_sentinel_username.as_deref().filter(|s| !s.is_empty()) {
      builder = builder.set_client_to_sentinel_username(username);
    }
    if let Some(password) = derived_sentinel_password.as_deref().filter(|s| !s.is_empty()) {
      builder = builder.set_client_to_sentinel_password(password);
    }
    if sentinel_uses_tls {
      builder = builder.set_client_to_sentinel_tls_mode(TlsMode::Secure);
      if let Some(bundle) = bundle {
        builder = builder.set_client_to_sentinel_certificates(build_tls_certificates(bundle)?);
      }
    }

    let sentinel_client = builder
      .build()
      .map_err(|_| "Redis Sentinel client initialization failed".to_string())?;

    let target_summary = format!(
      "sentinel={master_name} nodes={} db={} tls={}",
      spec.nodes.len(),
      spec.db,
      spec.tls
    );

    Ok(Self {
      backend: ConnectorBackend::Sentinel {
        sentinel: Mutex::new(sentinel_client),
        target_summary,
      },
      cached_manager: RwLock::new(None),
      refresh_lock: Mutex::new(()),
      generation: AtomicU64::new(0),
    })
  }

  /// Returns `true` when this connector resolves primaries through Redis Sentinel.
  pub fn is_sentinel(&self) -> bool {
    matches!(self.backend, ConnectorBackend::Sentinel { .. })
  }

  /// Return a sanitized human-readable target summary without credentials.
  pub fn describe_target(&self) -> &str {
    match &self.backend {
      ConnectorBackend::Direct { target_summary, .. } => target_summary,
      ConnectorBackend::Sentinel { target_summary, .. } => target_summary,
    }
  }

  /// Returns `true` if `err` indicates a primary disconnect, outage, or
  /// post-failover demotion (`READONLY`) that warrants Sentinel primary
  /// re-resolution.
  pub fn is_failover_error(err: &RedisError) -> bool {
    if matches!(
      err.kind(),
      ErrorKind::Server(
        ServerErrorKind::ReadOnly
          | ServerErrorKind::MasterDown
          | ServerErrorKind::TryAgain
          | ServerErrorKind::ClusterDown
      ) | ErrorKind::Io
    ) || err.is_connection_dropped()
      || err.is_connection_refusal()
      || err.is_io_error()
      || err.is_timeout()
    {
      return true;
    }
    let detail = err.to_string();
    detail.contains("READONLY")
      || detail.contains("MASTERDOWN")
      || detail.contains("Broken pipe")
      || detail.contains("Connection refused")
      || detail.contains("Connection reset")
  }

  /// Resolve a fresh `redis::Client` pointing at the current primary.
  async fn resolve_primary_client(&self) -> RedisResult<Client> {
    match &self.backend {
      ConnectorBackend::Direct { client, .. } => Ok(client.clone()),
      ConnectorBackend::Sentinel { sentinel, .. } => {
        let mut guard = sentinel.lock().await;
        let client = guard.async_get_client().await?;
        debug!(
          target = %client.get_connection_info().addr(),
          "resolved Redis primary from Sentinel"
        );
        Ok(client)
      }
    }
  }

  async fn command_connection_with_generation(&self) -> RedisResult<(u64, redis::aio::ConnectionManager)> {
    {
      let guard = self.cached_manager.read().await;
      if let Some(cached) = guard.as_ref() {
        return Ok((cached.generation, cached.manager.clone()));
      }
    }
    self.refresh_command_connection(None).await
  }

  async fn refresh_command_connection(
    &self,
    stale_generation: Option<u64>,
  ) -> RedisResult<(u64, redis::aio::ConnectionManager)> {
    let _refresh_guard = self.refresh_lock.lock().await;
    {
      let guard = self.cached_manager.read().await;
      if let Some(cached) = guard.as_ref()
        && stale_generation.is_none_or(|stale| cached.generation != stale)
      {
        return Ok((cached.generation, cached.manager.clone()));
      }
    }

    let client = self.resolve_primary_client().await?;
    // Preserve fail-fast command semantics. In Direct mode ConnectionManager
    // reconnects transparently; in Sentinel mode failover re-resolves the new
    // primary explicitly instead of looping against a dead/demoted endpoint.
    let config = redis::aio::ConnectionManagerConfig::new().set_number_of_retries(0);
    let manager = client.get_connection_manager_with_config(config).await?;
    let next_generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
    let mut write_guard = self.cached_manager.write().await;
    *write_guard = Some(CachedManager {
      generation: next_generation,
      manager: manager.clone(),
    });
    if self.is_sentinel() {
      info!(
        generation = next_generation,
        primary = %client.get_connection_info().addr(),
        "connected Redis command manager to Sentinel primary"
      );
    }
    Ok((next_generation, manager))
  }

  /// Return a clone of the shared command connection to the current primary.
  pub async fn command_connection(&self) -> RedisResult<redis::aio::ConnectionManager> {
    let (_, manager) = self.command_connection_with_generation().await?;
    Ok(manager)
  }

  /// Clear any cached primary command connection if it still matches
  /// `stale_generation` (or unconditionally when `stale_generation` is `None`).
  pub async fn invalidate_connection(&self, stale_generation: Option<u64>) {
    let mut write_guard = self.cached_manager.write().await;
    if let Some(cached) = write_guard.as_ref()
      && stale_generation.is_none_or(|stale| cached.generation == stale)
    {
      *write_guard = None;
    }
  }

  /// Notify the connector that a command failed on a borrowed connection.
  ///
  /// In Sentinel mode, failover-class errors (`READONLY`, dropped/refused/I/O)
  /// immediately drop the cached primary handle so the next command resolves
  /// the newly promoted primary from Sentinel.
  pub async fn notify_connection_error(&self, err: &RedisError) {
    if self.is_sentinel() && Self::is_failover_error(err) {
      warn!(
        target = %self.describe_target(),
        error = %err,
        "invalidating cached Sentinel primary connection after failover-class error"
      );
      self.invalidate_connection(None).await;
    }
  }

  /// Execute an async Redis command closure with transparent Sentinel primary
  /// re-resolution and one retry on disconnect or `READONLY` error.
  pub async fn execute_with_failover<T, F, Fut>(&self, mut op: F) -> RedisResult<T>
  where
    F: FnMut(redis::aio::ConnectionManager) -> Fut,
    Fut: Future<Output = RedisResult<T>>,
  {
    let (generation, conn) = self.command_connection_with_generation().await?;
    match op(conn).await {
      Ok(value) => Ok(value),
      Err(err) if self.is_sentinel() && Self::is_failover_error(&err) => {
        warn!(
          target = %self.describe_target(),
          generation,
          error = %err,
          "re-resolving Sentinel primary after command error"
        );
        self.invalidate_connection(Some(generation)).await;
        let (_, fresh_conn) = self.refresh_command_connection(Some(generation)).await?;
        op(fresh_conn).await
      }
      Err(err) => Err(err),
    }
  }

  /// Verify that a Sentinel-managed connection still targets a writable primary
  /// (`ROLE` == `Primary`). Demoted replicas return a `ReadOnly` error so
  /// callers (including `/ready` probes) trigger immediate re-resolution.
  pub async fn verify_primary_role(&self, conn: &mut redis::aio::ConnectionManager) -> RedisResult<()> {
    if !self.is_sentinel() {
      return Ok(());
    }
    let role: Role = redis::cmd("ROLE").query_async(conn).await?;
    match role {
      Role::Primary { .. } => Ok(()),
      other => Err(RedisError::from((
        ErrorKind::Server(ServerErrorKind::ReadOnly),
        "READONLY connected Redis node is no longer Sentinel primary",
        format!("observed role: {other:?}"),
      ))),
    }
  }

  /// Open a dedicated Pub/Sub connection against the current primary.
  ///
  /// In Sentinel mode this always queries Sentinel for the active primary so
  /// reconnecting subscribers follow failover immediately without process
  /// restart.
  pub async fn open_pubsub(&self) -> RedisResult<redis::aio::PubSub> {
    let client = self.resolve_primary_client().await?;
    client.get_async_pubsub().await
  }
}

/// Shareable handle to [`RedisConnector`].
pub type SharedRedisConnector = Arc<RedisConnector>;

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn plaintext_is_preserved_and_tls_verification_cannot_be_disabled() {
    let plain = client("redis://localhost:6379/2", None).expect("plaintext client");
    assert!(matches!(plain.get_connection_info().addr(), ConnectionAddr::Tcp(_, _)));
    assert_eq!(plain.get_connection_info().redis_settings().db(), 2);
    let tls = client("rediss://localhost:6380", None).expect("TLS client");
    assert!(matches!(
      tls.get_connection_info().addr(),
      ConnectionAddr::TcpTls { insecure: false, .. }
    ));
    assert!(client("rediss://localhost:6380/#insecure", None).is_err());
    let error = client("redis://user:secret@[invalid", None).expect_err("invalid URL");
    assert!(!error.contains("secret"));
  }

  #[test]
  fn sentinel_connector_validates_inputs_and_redacts_secrets() {
    let valid = RedisSentinelEndpoint {
      master_name: "mymaster".to_string(),
      nodes: vec![
        "redis://sentinel-1:26379".to_string(),
        "redis://sentinel-2:26379".to_string(),
      ],
      db: 1,
      username: Some("app".to_string()),
      password: Some("SUPER_SECRET_REDIS_PASS".to_string()),
      tls: false,
      sentinel_username: None,
      sentinel_password: Some("SUPER_SECRET_SENTINEL_PASS".to_string()),
    };
    let debug = format!("{valid:?}");
    assert!(!debug.contains("SUPER_SECRET_REDIS_PASS"));
    assert!(!debug.contains("SUPER_SECRET_SENTINEL_PASS"));
    assert!(debug.contains("[REDACTED]"));

    let connector =
      RedisConnector::new(RedisEndpoint::Sentinel(valid.clone()), None).expect("valid sentinel connector");
    assert!(connector.is_sentinel());
    assert_eq!(connector.describe_target(), "sentinel=mymaster nodes=2 db=1 tls=false");

    let tls_valid = RedisSentinelEndpoint {
      nodes: vec!["rediss://sentinel-1:26379".to_string()],
      tls: true,
      ..valid.clone()
    };
    let tls_connector =
      RedisConnector::new(RedisEndpoint::Sentinel(tls_valid), None).expect("valid TLS sentinel connector");
    assert!(tls_connector.is_sentinel());

    let insecure_sentinel = RedisSentinelEndpoint {
      nodes: vec!["rediss://sentinel-1:26379/#insecure".to_string()],
      ..valid.clone()
    };
    assert!(RedisConnector::new(RedisEndpoint::Sentinel(insecure_sentinel), None).is_err());

    let mixed_schemes = RedisSentinelEndpoint {
      nodes: vec![
        "redis://sentinel-1:26379".to_string(),
        "rediss://sentinel-2:26379".to_string(),
      ],
      ..valid.clone()
    };
    assert!(RedisConnector::new(RedisEndpoint::Sentinel(mixed_schemes), None).is_err());

    let empty_master = RedisSentinelEndpoint {
      master_name: "  ".to_string(),
      ..valid
    };
    assert!(RedisConnector::new(RedisEndpoint::Sentinel(empty_master), None).is_err());
  }

  #[test]
  fn failover_error_classifier_catches_readonly_and_io_errors() {
    let readonly = RedisError::from((
      ErrorKind::Server(ServerErrorKind::ReadOnly),
      "READONLY You can't write against a read only replica.",
    ));
    assert!(RedisConnector::is_failover_error(&readonly));
    let masterdown = RedisError::from((
      ErrorKind::Server(ServerErrorKind::MasterDown),
      "MASTERDOWN Link with MASTER is down",
    ));
    assert!(RedisConnector::is_failover_error(&masterdown));
    let type_err = RedisError::from((ErrorKind::Parse, "wrong type"));
    assert!(!RedisConnector::is_failover_error(&type_err));
  }
}
