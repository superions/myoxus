// SPDX-License-Identifier: AGPL-3.0-or-later
//! Redis connection, role routing, session cache, and document/metadata cache configuration.

use serde::{Deserialize, Serialize};

/// Redis connection and role configuration.
/// Redis is a hard dependency — the server will refuse to start if Redis is unreachable.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RedisConfig {
  /// Default Redis URL used for all roles unless overridden per-role.
  pub url: Option<String>,
  /// Key prefix for all Redis keys. Override per role via `roles.*`.
  #[serde(default = "default_redis_namespace")]
  pub namespace: String,
  /// Per-role URL and namespace overrides. Use when each Redis role (cache, session, queue, socket, lock)
  /// has a separate Redis instance or database.
  #[serde(default)]
  pub roles: RedisRolesConfig,
  /// Session snapshot cache settings. Caching session data reduces DB load on every authenticated request.
  #[serde(default)]
  pub session_cache: RedisSessionCacheConfig,
  /// TTL (seconds) for cached workspace quota values. Default: 300 (5 min).
  #[serde(default = "default_cache_ttl_quota_seconds")]
  pub cache_ttl_quota_seconds: u64,
  /// TTL (seconds) for cached workspace usage values. Default: 60 (1 min).
  #[serde(default = "default_cache_ttl_usage_seconds")]
  pub cache_ttl_usage_seconds: u64,
  /// TTL (seconds) for cached git sync status values. Default: 120 (2 min).
  #[serde(default = "default_cache_ttl_git_status_seconds")]
  pub cache_ttl_git_status_seconds: u64,

  // ── P102-CACHE-06: Doc Snapshot Cache ────────────────────────────────────
  /// Enable Redis-backed doc snapshot cache. Default: true.
  #[serde(default = "default_doc_snapshot_cache_enabled")]
  pub doc_snapshot_cache_enabled: bool,
  /// TTL (seconds) for cached doc snapshots. Default: 120 (2 min).
  #[serde(default = "default_cache_ttl_doc_snapshot_seconds")]
  pub cache_ttl_doc_snapshot_seconds: u64,
  /// Maximum size (MB) of a snapshot eligible for caching. Snapshots larger than this
  /// are served from DB to avoid filling Redis with huge payloads. Default: 10 MB.
  #[serde(default = "default_doc_snapshot_cache_max_size_mb")]
  pub doc_snapshot_cache_max_size_mb: u64,

  // ── P102-CACHE-06: Doc Metadata Cache ────────────────────────────────────
  /// Enable Redis-backed doc metadata cache. Default: true.
  #[serde(default = "default_doc_metadata_cache_enabled")]
  pub doc_metadata_cache_enabled: bool,
  /// TTL (seconds) for cached doc metadata. Default: 60 (1 min).
  #[serde(default = "default_cache_ttl_doc_metadata_seconds")]
  pub cache_ttl_doc_metadata_seconds: u64,
  /// Enable Redis-backed canonical document metadata projection cache. Default: true.
  #[serde(default = "default_doc_metadata_projection_cache_enabled")]
  pub doc_metadata_projection_cache_enabled: bool,
  /// TTL (seconds) for cached canonical document metadata projections. Default: 60 (1 min).
  #[serde(default = "default_cache_ttl_doc_metadata_projection_seconds")]
  pub cache_ttl_doc_metadata_projection_seconds: u64,
  /// Enable the versioned workspace document-index cache. Default: true.
  #[serde(default = "default_document_metadata_index_cache_enabled")]
  pub document_metadata_index_cache_enabled: bool,
  /// TTL for versioned document-index entries. Applied on restart. Default: 60 seconds.
  #[serde(default = "default_cache_ttl_document_metadata_index_seconds")]
  pub cache_ttl_document_metadata_index_seconds: u64,
  /// Maximum serialized document-index entry size. Applied on restart. Default: 2 MB.
  #[serde(default = "default_document_metadata_index_cache_max_size_mb")]
  pub document_metadata_index_cache_max_size_mb: u64,

  // ── P102-CACHE-06: Doc View Dedup ────────────────────────────────────────
  /// Enable Redis-backed doc view deduplication (replaces in-process DashSet). Default: true.
  #[serde(default = "default_doc_view_dedup_enabled")]
  pub doc_view_dedup_enabled: bool,

  // ── P102-CACHE-06: Compaction Lock ───────────────────────────────────────
  /// Enable Redis-backed distributed compaction lock. Default: true.
  #[serde(default = "default_compaction_lock_enabled")]
  pub compaction_lock_enabled: bool,
  /// TTL (seconds) for the compaction lock. Default: 60 (1 min).
  #[serde(default = "default_compaction_lock_ttl_seconds")]
  pub compaction_lock_ttl_seconds: u64,

  // ── P102-CACHE-06: Timestamps Cache ──────────────────────────────────────
  /// Enable Redis-backed doc timestamps cache. Default: true.
  #[serde(default = "default_doc_timestamps_cache_enabled")]
  pub doc_timestamps_cache_enabled: bool,
  /// TTL (seconds) for cached doc timestamps. Default: 30 s.
  #[serde(default = "default_cache_ttl_doc_timestamps_seconds")]
  pub cache_ttl_doc_timestamps_seconds: u64,
  /// Maximum number of workspace timestamp maps to keep in cache. Default: 1000.
  #[serde(default = "default_doc_timestamps_cache_max_docs")]
  pub doc_timestamps_cache_max_docs: u64,

  // ── P103-A-03: Compaction thresholds ──────────────────────────────────────
  /// Number of pending updates before auto-compaction for regular docs. Default: 500.
  #[serde(default = "default_compaction_threshold_default")]
  pub compaction_threshold_default: u64,
  /// Number of pending updates before auto-compaction for the root/workspace doc. Default: 50.
  /// Root docs receive more frequent compaction because they are read on every workspace open.
  #[serde(default = "default_compaction_threshold_root_doc")]
  pub compaction_threshold_root_doc: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RedisRole {
  Cache,
  Session,
  Queue,
  Socket,
  Lock,
}

impl RedisRole {
  pub const ALL: [Self; 5] = [Self::Cache, Self::Session, Self::Queue, Self::Socket, Self::Lock];

  pub fn as_str(self) -> &'static str {
    match self {
      Self::Cache => "cache",
      Self::Session => "session",
      Self::Queue => "queue",
      Self::Socket => "socket",
      Self::Lock => "lock",
    }
  }
}

#[derive(Debug, Clone, Deserialize, Default, Serialize)]
pub struct RedisRoleConfig {
  pub url: Option<String>,
  pub namespace: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default, Serialize)]
pub struct RedisRolesConfig {
  #[serde(default)]
  pub cache: RedisRoleConfig,
  #[serde(default)]
  pub session: RedisRoleConfig,
  #[serde(default)]
  pub queue: RedisRoleConfig,
  #[serde(default)]
  pub socket: RedisRoleConfig,
  #[serde(default)]
  pub lock: RedisRoleConfig,
}

/// Controls whether session snapshots are cached in Redis.
/// When enabled, the session is fetched from Redis on each request instead of PostgreSQL,
/// reducing DB load significantly under high authenticated traffic.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RedisSessionCacheConfig {
  /// Enable session caching in Redis. Requires Redis to be enabled.
  #[serde(default = "default_redis_session_cache_enabled")]
  pub enabled: bool,
  /// Time-to-live for cached session entries in seconds.
  /// Lower values mean fresher data but more DB reads; values above `session_ttl` are pointless.
  #[serde(default = "default_redis_session_cache_ttl_seconds")]
  pub ttl_seconds: u64,
}

pub(super) fn default_redis_namespace() -> String {
  "myoxus".to_string()
}

pub(super) fn default_cache_ttl_quota_seconds() -> u64 {
  300
}

pub(super) fn default_cache_ttl_usage_seconds() -> u64 {
  60
}

pub(super) fn default_cache_ttl_git_status_seconds() -> u64 {
  120
}

pub(super) fn default_redis_session_cache_enabled() -> bool {
  true
}

pub(super) fn default_redis_session_cache_ttl_seconds() -> u64 {
  300
}

// ── P102-CACHE-06: Doc cache defaults ────────────────────────────────────────

pub(super) fn default_doc_snapshot_cache_enabled() -> bool {
  true
}

pub(super) fn default_cache_ttl_doc_snapshot_seconds() -> u64 {
  120
}

pub(super) fn default_doc_snapshot_cache_max_size_mb() -> u64 {
  10
}

pub(super) fn default_doc_metadata_cache_enabled() -> bool {
  true
}

pub(super) fn default_cache_ttl_doc_metadata_seconds() -> u64 {
  60
}

pub(super) fn default_doc_metadata_projection_cache_enabled() -> bool {
  true
}

pub(super) fn default_cache_ttl_doc_metadata_projection_seconds() -> u64 {
  60
}

pub(super) fn default_document_metadata_index_cache_enabled() -> bool {
  true
}

pub(super) fn default_cache_ttl_document_metadata_index_seconds() -> u64 {
  60
}

pub(super) fn default_document_metadata_index_cache_max_size_mb() -> u64 {
  2
}

pub(super) fn default_doc_view_dedup_enabled() -> bool {
  true
}

pub(super) fn default_compaction_lock_enabled() -> bool {
  true
}

pub(super) fn default_compaction_lock_ttl_seconds() -> u64 {
  60
}

pub(super) fn default_doc_timestamps_cache_enabled() -> bool {
  true
}

pub(super) fn default_cache_ttl_doc_timestamps_seconds() -> u64 {
  30
}

pub(super) fn default_doc_timestamps_cache_max_docs() -> u64 {
  1000
}

pub(super) fn default_compaction_threshold_default() -> u64 {
  500
}

pub(super) fn default_compaction_threshold_root_doc() -> u64 {
  50
}

impl Default for RedisSessionCacheConfig {
  fn default() -> Self {
    Self {
      enabled: default_redis_session_cache_enabled(),
      ttl_seconds: default_redis_session_cache_ttl_seconds(),
    }
  }
}

impl Default for RedisConfig {
  fn default() -> Self {
    Self {
      url: None,
      namespace: default_redis_namespace(),
      roles: RedisRolesConfig::default(),
      session_cache: RedisSessionCacheConfig::default(),
      cache_ttl_quota_seconds: default_cache_ttl_quota_seconds(),
      cache_ttl_usage_seconds: default_cache_ttl_usage_seconds(),
      cache_ttl_git_status_seconds: default_cache_ttl_git_status_seconds(),
      // P102-CACHE-06: Doc cache fields
      doc_snapshot_cache_enabled: default_doc_snapshot_cache_enabled(),
      cache_ttl_doc_snapshot_seconds: default_cache_ttl_doc_snapshot_seconds(),
      doc_snapshot_cache_max_size_mb: default_doc_snapshot_cache_max_size_mb(),
      doc_metadata_cache_enabled: default_doc_metadata_cache_enabled(),
      cache_ttl_doc_metadata_seconds: default_cache_ttl_doc_metadata_seconds(),
      doc_metadata_projection_cache_enabled: default_doc_metadata_projection_cache_enabled(),
      cache_ttl_doc_metadata_projection_seconds: default_cache_ttl_doc_metadata_projection_seconds(),
      document_metadata_index_cache_enabled: default_document_metadata_index_cache_enabled(),
      cache_ttl_document_metadata_index_seconds: default_cache_ttl_document_metadata_index_seconds(),
      document_metadata_index_cache_max_size_mb: default_document_metadata_index_cache_max_size_mb(),
      doc_view_dedup_enabled: default_doc_view_dedup_enabled(),
      compaction_lock_enabled: default_compaction_lock_enabled(),
      compaction_lock_ttl_seconds: default_compaction_lock_ttl_seconds(),
      doc_timestamps_cache_enabled: default_doc_timestamps_cache_enabled(),
      cache_ttl_doc_timestamps_seconds: default_cache_ttl_doc_timestamps_seconds(),
      doc_timestamps_cache_max_docs: default_doc_timestamps_cache_max_docs(),
      compaction_threshold_default: default_compaction_threshold_default(),
      compaction_threshold_root_doc: default_compaction_threshold_root_doc(),
    }
  }
}

impl RedisConfig {
  fn role_config(&self, role: RedisRole) -> &RedisRoleConfig {
    match role {
      RedisRole::Cache => &self.roles.cache,
      RedisRole::Session => &self.roles.session,
      RedisRole::Queue => &self.roles.queue,
      RedisRole::Socket => &self.roles.socket,
      RedisRole::Lock => &self.roles.lock,
    }
  }

  pub fn role_url(&self, role: RedisRole) -> Option<String> {
    self
      .role_config(role)
      .url
      .as_ref()
      .cloned()
      .or_else(|| self.url.clone())
  }

  pub fn role_namespace(&self, role: RedisRole) -> String {
    self
      .role_config(role)
      .namespace
      .as_ref()
      .cloned()
      .unwrap_or_else(|| format!("{}:{}", self.namespace, role.as_str()))
  }

  pub fn has_url(&self) -> bool {
    self.url.is_some() || RedisRole::ALL.iter().copied().any(|role| self.role_url(role).is_some())
  }
}
