// SPDX-License-Identifier: AGPL-3.0-or-later
//! Git Sync policy configuration and HTTPS CA-bundle validation/materialization.

use std::path::Path;

use config::ConfigError;
use serde::{Deserialize, Serialize};

use myoxus_application::git_sync::{HttpsCertificatePolicy, SshHostKeyPolicy};
use myoxus_contracts::runtime_config::resolve_server_config_paths;
use myoxus_domain::git_sync::{OfficeSyncMode, StandaloneFileMode};

use super::AppConfig;

/// Global Git Sync policy configuration managed by the server administrator.
///
/// Controls which Git Sync features are available to workspace users.
/// The web frontend reads these policies to restrict the profile form
/// (P21-13b direction switches, P21-14c feature flags).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GitSyncPolicyConfig {
  /// Terminal SQL history age, in days. Operational identity and unfinished
  /// recovery never expire merely because this cutoff has passed.
  pub retention_days: u32,
  /// Master switch: when false, Git Sync is completely hidden from all users.
  pub enabled: bool,
  /// Allowed sync directions. Users can only select from these options.
  /// Values: "bidirectional", "myoxus_to_git", "git_to_myoxus"
  pub allowed_directions: Vec<String>,
  /// Allowed authentication methods. Users can only use these.
  /// Values: "https_token", "https_password", "ssh_key"
  pub allowed_auth_methods: Vec<String>,
  /// Allowed Git hosts. Empty list = all hosts allowed.
  /// Example: ["github.com", "gitlab.com", "git.company.de"]
  pub allowed_hosts: Vec<String>,
  /// Default branch name pre-filled in the profile form.
  pub default_branch: String,
  /// Whether automatic (polling/webhook) sync is allowed.
  pub auto_sync_allowed: bool,
  /// Whether webhook-triggered sync is allowed.
  pub webhook_allowed: bool,
  /// SSH host-key verification mode for git2 SSH transports.
  #[serde(default)]
  pub ssh_host_key_policy: SshHostKeyPolicy,
  /// HTTPS X509 verification mode for git2 HTTPS transports.
  #[serde(default)]
  pub https_certificate_policy: HttpsCertificatePolicy,
  /// Optional CA bundle path relative to the active runtime-config directory.
  ///
  /// The bundle is materialized once during startup because libgit2 exposes
  /// its CA location as a process-global option.
  #[serde(default)]
  pub https_ca_bundle_path: Option<String>,
  /// Shared HMAC secret for Git-Sync webhooks.
  ///
  /// This is intentionally YAML/ENV-only and skipped during serialization so it
  /// never appears in admin config export/API responses. Set via
  /// `MYOXUS__GIT_SYNC__WEBHOOK_SECRET`.
  #[serde(default, skip_serializing)]
  pub webhook_secret: Option<String>,
  /// Timeout in seconds for git network operations (clone, fetch, push). Default: 120.
  #[serde(default = "default_git_network_timeout_secs")]
  pub network_timeout_secs: u64,
  /// Timeout in seconds for git local operations (checkout, commit). Default: 30.
  #[serde(default = "default_git_local_timeout_secs")]
  pub local_timeout_secs: u64,
  /// Base directory for cloned repositories. Default: system temp dir.
  #[serde(default = "default_git_repo_base_dir")]
  pub repo_base_dir: String,
  /// Maximum number of docs to load per sync run. 0 = unlimited.
  /// Prevents OOM on workspaces with thousands of large documents.
  #[serde(default = "default_git_max_docs_per_sync")]
  pub max_docs_per_sync: usize,
  /// Shallow clone/fetch depth. Default: 1. Must be positive; full clones are
  /// intentionally not exposed by runtime config because mirror growth is an
  /// operational safety concern.
  #[serde(default = "default_git_clone_depth")]
  pub clone_depth: u32,
  /// Maximum push retry attempts before failing. Default: 1.
  #[serde(default = "default_git_push_max_retries")]
  pub push_max_retries: u32,
  /// Git commit author name for sync commits. Default: "Myoxus Sync".
  #[serde(default = "default_git_commit_author_name")]
  pub commit_author_name: String,
  /// Git commit author email for sync commits. Default: "sync@myoxus.local".
  #[serde(default = "default_git_commit_author_email")]
  pub commit_author_email: String,
  /// Number of docs above which Yjs conversion switches to parallel mode. Default: 10.
  #[serde(default = "default_git_parallel_conversion_threshold")]
  pub parallel_conversion_threshold: usize,
  /// Maximum total size in MB for all local git mirror repos. Default: 1024 (1 GB).
  /// Set to 0 for unlimited. Pre-flight check before clone/fetch.
  #[serde(default = "default_git_max_mirror_storage_mb")]
  pub max_mirror_storage_mb: u64,
  /// Minimum free disk space in MB required before clone/fetch. Default: 500.
  #[serde(default = "default_git_min_free_disk_mb")]
  pub min_free_disk_mb: u64,
  /// TTL in seconds for the per-profile distributed sync lock (Redis SETNX).
  /// Default: 300 (5 minutes).
  ///
  /// Must be greater than the maximum expected sync duration: if a lock
  /// expires while the holder is still syncing, another instance can
  /// acquire the lock and run a concurrent sync against the same
  /// remote, leading to push collisions and divergent state. Operators
  /// running large workspaces (high `max_docs_per_sync`, large
  /// repositories) should increase this value to safely cover the
  /// 99th-percentile sync wall-clock time. ROB-26.
  #[serde(default = "default_git_lock_ttl_seconds")]
  pub lock_ttl_seconds: u64,
  /// Default Office sync mode inherited by workspace profiles whose
  /// `office_sync_mode` is `None`.
  #[serde(default)]
  pub default_office_sync_mode: OfficeSyncMode,
  /// Default standalone non-Markdown file handling mode inherited by workspace
  /// profiles whose `standalone_file_mode` is `None`.
  #[serde(default)]
  pub default_standalone_file_mode: StandaloneFileMode,
  /// Whether workspace owners may set explicit per-profile `office_sync_mode`
  /// or `standalone_file_mode` overrides. When `false`, the server enforces the
  /// live Admin defaults on every sync run and rejects new explicit overrides.
  #[serde(default = "default_git_allow_workspace_file_handling_override")]
  pub allow_workspace_file_handling_override: bool,
  /// Admin-managed MIME type allowlist for git-sync file uploads.
  /// Files with MIME types not on this list are subject to the validation mode.
  /// Supports wildcards (e.g. "image/*").
  #[serde(default = "default_git_mime_allowlist_admin")]
  pub mime_allowlist_admin: Vec<String>,
  /// Admin-managed MIME type blocklist for git-sync file uploads.
  /// Blocklist takes priority over allowlist.
  #[serde(default)]
  pub mime_blocklist_admin: Vec<String>,
  /// MIME validation enforcement mode. "strict" = deny disallowed types, "warn" = allow but log.
  #[serde(default = "default_git_mime_validation_mode")]
  pub mime_validation_mode: String,
}

pub(super) fn default_git_max_docs_per_sync() -> usize {
  0 // unlimited
}

pub(super) fn default_git_clone_depth() -> u32 {
  1
}

pub(super) fn default_git_push_max_retries() -> u32 {
  1
}

pub(super) fn default_git_commit_author_name() -> String {
  "Myoxus Sync".to_string()
}

pub(super) fn default_git_commit_author_email() -> String {
  "sync@myoxus.local".to_string()
}

pub(super) fn default_git_parallel_conversion_threshold() -> usize {
  10
}

pub(super) fn default_git_max_mirror_storage_mb() -> u64 {
  1024
}

pub(super) fn default_git_min_free_disk_mb() -> u64 {
  500
}

/// Default per-profile distributed sync lock TTL (5 minutes). ROB-26.
///
/// Matches the previous hardcoded `REDIS_LOCK_TTL_SECS` constant in
/// `crates/api/src/git_sync_engine/locking.rs`. Operators running long
/// syncs (large repositories, high `max_docs_per_sync`) should
/// override this in YAML / admin GUI to cover their 99th-percentile
/// sync wall-clock — otherwise a long-running sync can lose its lock
/// mid-flight and another instance starts a concurrent run against
/// the same remote.
pub(super) fn default_git_lock_ttl_seconds() -> u64 {
  300
}

pub(super) fn default_git_allow_workspace_file_handling_override() -> bool {
  true
}

pub(super) fn default_git_mime_allowlist_admin() -> Vec<String> {
  vec![
    "image/png".to_string(),
    "image/jpeg".to_string(),
    "image/webp".to_string(),
    "image/gif".to_string(),
    "image/svg+xml".to_string(),
    "application/pdf".to_string(),
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document".to_string(),
    "application/vnd.openxmlformats-officedocument.wordprocessingml.template".to_string(),
    "application/vnd.openxmlformats-officedocument.presentationml.presentation".to_string(),
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet".to_string(),
    "application/vnd.oasis.opendocument.text".to_string(),
    "application/vnd.oasis.opendocument.text-flat-xml".to_string(),
    "application/vnd.oasis.opendocument.spreadsheet".to_string(),
    "application/vnd.oasis.opendocument.presentation".to_string(),
    "application/msword".to_string(),
    "application/vnd.ms-excel".to_string(),
    "application/vnd.ms-powerpoint".to_string(),
    "application/vnd.ms-outlook".to_string(),
    "message/rfc822".to_string(),
    "application/rtf".to_string(),
    "text/rtf".to_string(),
    "text/plain".to_string(),
    "text/markdown".to_string(),
    "text/csv".to_string(),
    "text/html".to_string(),
    "text/xml".to_string(),
    "application/xml".to_string(),
    "application/json".to_string(),
    "application/yaml".to_string(),
    "application/zip".to_string(),
    "audio/mpeg".to_string(),
    "audio/wav".to_string(),
    "audio/ogg".to_string(),
    "audio/mp4".to_string(),
    "audio/flac".to_string(),
    "audio/webm".to_string(),
    "audio/aac".to_string(),
    "audio/opus".to_string(),
    "video/mp4".to_string(),
    "video/webm".to_string(),
    "video/quicktime".to_string(),
    "video/ogg".to_string(),
  ]
}

pub(super) fn default_git_mime_validation_mode() -> String {
  "warn".to_string()
}

pub(super) fn default_git_network_timeout_secs() -> u64 {
  120
}

pub(super) fn default_git_local_timeout_secs() -> u64 {
  30
}

pub(super) fn default_git_repo_base_dir() -> String {
  "./storage/git-sync".to_string()
}

impl Default for GitSyncPolicyConfig {
  fn default() -> Self {
    Self {
      retention_days: 7,
      enabled: true,
      allowed_directions: vec![
        "bidirectional".to_string(),
        "myoxus_to_git".to_string(),
        "git_to_myoxus".to_string(),
      ],
      allowed_auth_methods: vec!["https_token".to_string(), "ssh_key".to_string()],
      allowed_hosts: vec![],
      default_branch: "main".to_string(),
      auto_sync_allowed: true,
      webhook_allowed: false,
      ssh_host_key_policy: SshHostKeyPolicy::AcceptNew,
      https_certificate_policy: HttpsCertificatePolicy::Strict,
      https_ca_bundle_path: None,
      webhook_secret: None,
      network_timeout_secs: default_git_network_timeout_secs(),
      local_timeout_secs: default_git_local_timeout_secs(),
      repo_base_dir: default_git_repo_base_dir(),
      max_docs_per_sync: default_git_max_docs_per_sync(),
      clone_depth: default_git_clone_depth(),
      push_max_retries: default_git_push_max_retries(),
      commit_author_name: default_git_commit_author_name(),
      commit_author_email: default_git_commit_author_email(),
      parallel_conversion_threshold: default_git_parallel_conversion_threshold(),
      max_mirror_storage_mb: default_git_max_mirror_storage_mb(),
      min_free_disk_mb: default_git_min_free_disk_mb(),
      lock_ttl_seconds: default_git_lock_ttl_seconds(),
      default_office_sync_mode: OfficeSyncMode::default(),
      default_standalone_file_mode: StandaloneFileMode::default(),
      allow_workspace_file_handling_override: default_git_allow_workspace_file_handling_override(),
      mime_allowlist_admin: default_git_mime_allowlist_admin(),
      mime_blocklist_admin: vec![],
      mime_validation_mode: default_git_mime_validation_mode(),
    }
  }
}

/// Validate the operator-provided CA bundle path without touching the
/// filesystem. The path is always relative to a server-owned config root.
pub fn validate_git_sync_ca_bundle_relative_path(path: &str) -> Result<(), String> {
  myoxus_infrastructure::tls::validate_relative_path(path)
}

pub type MaterializedGitSyncCaBundle = myoxus_infrastructure::tls::ValidatedCaBundle;

/// Load one immutable file/ENV trust snapshot before any network client exists.
pub fn load_global_ca_bundle(config: &AppConfig) -> Result<Option<MaterializedGitSyncCaBundle>, ConfigError> {
  let paths = resolve_server_config_paths();
  let root = paths
    .writeback_path
    .as_deref()
    .and_then(Path::parent)
    .unwrap_or(paths.base_path.as_path());
  myoxus_infrastructure::tls::load_bundle(
    root,
    config.tls.additional_ca_bundle_path.as_deref().unwrap_or_default(),
  )
  .map_err(ConfigError::Message)
}

#[cfg(test)]
pub(super) fn resolve_git_sync_ca_bundle_below_root(
  root: &Path,
  configured: &str,
) -> Result<std::path::PathBuf, ConfigError> {
  myoxus_infrastructure::tls::resolve_below_root(root, configured).map_err(ConfigError::Message)
}

#[cfg(test)]
pub(super) fn validate_git_sync_ca_bundle(path: &Path) -> Result<usize, ConfigError> {
  myoxus_infrastructure::tls::validate_bundle(path).map_err(ConfigError::Message)
}

/// Materialize the restart-bound Git-Sync CA bundle for libgit2 from the final
/// typed startup configuration. Relative paths are
/// resolved below the directory containing the active writeback YAML; when
/// writeback is disabled, the base config directory is used. Canonicalization
/// also prevents symlink escape from that operator-owned root.
pub fn materialize_git_sync_https_ca_bundle(
  config: &AppConfig,
) -> Result<Option<MaterializedGitSyncCaBundle>, ConfigError> {
  let configured = config
    .git_sync
    .https_ca_bundle_path
    .as_deref()
    .unwrap_or_default()
    .trim();
  if configured.is_empty() {
    return Ok(None);
  }

  let paths = resolve_server_config_paths();
  let root = paths
    .writeback_path
    .as_deref()
    .and_then(Path::parent)
    .unwrap_or(paths.base_path.as_path());
  myoxus_infrastructure::git_sync::ca_bundle::materialize(root, configured).map_err(ConfigError::Message)
}

#[cfg(test)]
mod tests {
  use super::default_git_mime_allowlist_admin;

  #[test]
  fn default_mime_allowlist_includes_eml_and_outlook_msg() {
    let list = default_git_mime_allowlist_admin();
    assert!(list.iter().any(|mime| mime == "message/rfc822"));
    assert!(list.iter().any(|mime| mime == "application/vnd.ms-outlook"));
  }
}
