// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shared Git-Sync policy resolution.
//!
//! GraphQL mutations, the polling scheduler and the runner must evaluate the
//! same effective policy. Keeping this logic outside resolver code prevents a
//! profile that was valid at creation time from bypassing later admin changes.

use std::collections::HashSet;

use crate::config::GitSyncPolicyConfig;
use myoxus_application::git_sync::{HttpsCertificatePolicy, SshHostKeyPolicy};
use myoxus_application::mime_policy::MimePolicyConfig;
use myoxus_domain::git_sync::{GitSyncProfile, OfficeSyncMode, StandaloneFileMode};
use myoxus_infrastructure::mime_policy_config::{MimePolicyFallback, resolve_mime_policy_config};

/// Effective Git-Sync policy after YAML/ENV defaults and DB overrides.
#[derive(Debug, Clone)]
pub struct EffectiveGitSyncPolicy {
  pub enabled: bool,
  pub allowed_directions: HashSet<String>,
  pub allowed_auth_methods: HashSet<String>,
  pub allowed_hosts: HashSet<String>,
  pub default_branch: String,
  pub auto_sync_allowed: bool,
  pub webhook_allowed: bool,
  pub ssh_host_key_policy: SshHostKeyPolicy,
  pub https_certificate_policy: HttpsCertificatePolicy,
  pub max_mirror_storage_mb: u64,
  pub default_office_sync_mode: OfficeSyncMode,
  pub default_standalone_file_mode: StandaloneFileMode,
  pub allow_workspace_file_handling_override: bool,
  /// Live Admin-managed MIME policy shared across conflict resolution and API surfaces.
  pub mime_policy: MimePolicyConfig,
}

impl EffectiveGitSyncPolicy {
  /// Resolve the effective Office sync mode for `profile` under the live Admin
  /// policy. When workspace overrides are locked by Admin policy, the Admin
  /// default always wins gracefully without invalidating existing profiles.
  pub fn effective_office_sync_mode(&self, profile: &GitSyncProfile) -> OfficeSyncMode {
    if self.allow_workspace_file_handling_override {
      profile.office_sync_mode.unwrap_or(self.default_office_sync_mode)
    } else {
      self.default_office_sync_mode
    }
  }

  /// Resolve the effective standalone non-Markdown file handling mode for
  /// `profile` under the live Admin policy. When workspace overrides are locked
  /// by Admin policy, the Admin default always wins gracefully without
  /// invalidating existing profiles.
  pub fn effective_standalone_file_mode(&self, profile: &GitSyncProfile) -> StandaloneFileMode {
    if self.allow_workspace_file_handling_override {
      profile
        .standalone_file_mode
        .unwrap_or(self.default_standalone_file_mode)
    } else {
      self.default_standalone_file_mode
    }
  }

  pub fn lifecycle_policy(&self) -> myoxus_application::git_sync::GitSyncLifecyclePolicy {
    use myoxus_domain::git_sync::{AuthMethod, SyncDirection};

    let allowed_directions = [
      ("bidirectional", SyncDirection::Bidirectional),
      ("myoxus_to_git", SyncDirection::MyoxusToGit),
      ("git_to_myoxus", SyncDirection::GitToMyoxus),
    ]
    .into_iter()
    .filter_map(|(key, value)| self.allowed_directions.contains(key).then_some(value))
    .collect();
    let allowed_auth_methods = [
      ("https_token", AuthMethod::HttpsToken),
      ("https_password", AuthMethod::HttpsPassword),
      ("ssh_key", AuthMethod::SshKey),
    ]
    .into_iter()
    .filter_map(|(key, value)| self.allowed_auth_methods.contains(key).then_some(value))
    .collect();

    myoxus_application::git_sync::GitSyncLifecyclePolicy {
      enabled: self.enabled,
      allowed_directions,
      allowed_auth_methods,
      allowed_hosts: self.allowed_hosts.clone(),
      auto_sync_allowed: self.auto_sync_allowed,
      webhook_allowed: self.webhook_allowed,
      allow_workspace_file_handling_override: self.allow_workspace_file_handling_override,
    }
  }

  pub fn is_auth_method_allowed(&self, auth_method: myoxus_domain::git_sync::AuthMethod) -> bool {
    self.allowed_auth_methods.contains(auth_method_key(auth_method))
  }

  pub fn is_sync_direction_allowed(&self, direction: myoxus_domain::git_sync::SyncDirection) -> bool {
    self.allowed_directions.contains(sync_direction_key(direction))
  }

  pub fn is_repo_host_allowed(&self, repo_url: &str) -> bool {
    self.allowed_hosts.is_empty()
      || extract_git_repo_host(repo_url)
        .as_ref()
        .is_some_and(|host| self.allowed_hosts.contains(host))
  }

  /// Check whether `profile` violates a blocking Admin policy restriction.
  ///
  /// Note: `allow_workspace_file_handling_override = false` is intentionally
  /// NOT treated as a run-blocking violation — stored workspace overrides
  /// remain intact in PostgreSQL while [`Self::effective_office_sync_mode`] and
  /// [`Self::effective_standalone_file_mode`] gracefully enforce the live Admin
  /// defaults on every sync run.
  pub fn profile_violation(&self, profile: &myoxus_domain::git_sync::GitSyncProfile) -> Option<String> {
    if !self.enabled {
      return Some("Git Sync is disabled by administrator policy".to_string());
    }
    if !profile.enabled {
      return Some("Git Sync profile is disabled".to_string());
    }
    if !self.is_auth_method_allowed(profile.auth_method) {
      return Some("authentication method is not allowed by administrator policy".to_string());
    }
    if !self.is_sync_direction_allowed(profile.sync_direction) {
      return Some("sync direction is not allowed by administrator policy".to_string());
    }
    if !self.is_repo_host_allowed(&profile.repo_url) {
      return Some("repository host is not allowed by administrator policy".to_string());
    }
    None
  }
}

pub fn auth_method_key(auth_method: myoxus_domain::git_sync::AuthMethod) -> &'static str {
  match auth_method {
    myoxus_domain::git_sync::AuthMethod::HttpsToken => "https_token",
    myoxus_domain::git_sync::AuthMethod::HttpsPassword => "https_password",
    myoxus_domain::git_sync::AuthMethod::SshKey => "ssh_key",
  }
}

pub fn sync_direction_key(direction: myoxus_domain::git_sync::SyncDirection) -> &'static str {
  match direction {
    myoxus_domain::git_sync::SyncDirection::Bidirectional => "bidirectional",
    myoxus_domain::git_sync::SyncDirection::MyoxusToGit => "myoxus_to_git",
    myoxus_domain::git_sync::SyncDirection::GitToMyoxus => "git_to_myoxus",
  }
}

pub fn resolve_effective_git_sync_policy(
  effective: &crate::config_reload::EffectiveConfig,
) -> Result<EffectiveGitSyncPolicy, String> {
  resolve_git_sync_policy(&effective.base.git_sync, &effective.overrides.overrides)
}

/// Resolve Git-Sync policy from the typed startup baseline and the universal
/// live override snapshot. Worker paths use this form because they do not own
/// an [`ApiState`](crate::state::ApiState).
pub fn resolve_git_sync_policy(
  static_policy: &GitSyncPolicyConfig,
  overrides: &std::collections::HashMap<String, serde_json::Value>,
) -> Result<EffectiveGitSyncPolicy, String> {
  let normalize_list = |input: &[String]| {
    input
      .iter()
      .map(|entry| entry.trim().to_ascii_lowercase())
      .filter(|entry| !entry.is_empty())
      .collect::<Vec<_>>()
  };
  let list = |path: &str, fallback: &[String]| {
    overrides
      .get(path)
      .and_then(serde_json::Value::as_array)
      .map(|values| {
        values
          .iter()
          .filter_map(serde_json::Value::as_str)
          .map(ToOwned::to_owned)
          .collect::<Vec<_>>()
      })
      .map(|values| normalize_list(&values))
      .unwrap_or_else(|| normalize_list(fallback))
  };
  let string = |path: &str| overrides.get(path).and_then(serde_json::Value::as_str);
  let bool_value = |path: &str| overrides.get(path).and_then(serde_json::Value::as_bool);
  let ssh_host_key_policy = string("git_sync.ssh_host_key_policy")
    .and_then(SshHostKeyPolicy::parse)
    .unwrap_or(static_policy.ssh_host_key_policy);
  let https_certificate_policy = string("git_sync.https_certificate_policy")
    .and_then(HttpsCertificatePolicy::parse)
    .unwrap_or(static_policy.https_certificate_policy);
  let default_office_sync_mode = string("git_sync.default_office_sync_mode")
    .and_then(OfficeSyncMode::from_storage)
    .unwrap_or(static_policy.default_office_sync_mode);
  let default_standalone_file_mode = string("git_sync.default_standalone_file_mode")
    .and_then(StandaloneFileMode::from_storage)
    .unwrap_or(static_policy.default_standalone_file_mode);
  let allow_workspace_file_handling_override = bool_value("git_sync.allow_workspace_file_handling_override")
    .unwrap_or(static_policy.allow_workspace_file_handling_override);
  let mime_fallback = MimePolicyFallback {
    allowlist: &static_policy.mime_allowlist_admin,
    blocklist: &static_policy.mime_blocklist_admin,
    validation_mode: &static_policy.mime_validation_mode,
  };
  let mime_policy = resolve_mime_policy_config(overrides, &mime_fallback);
  Ok(EffectiveGitSyncPolicy {
    enabled: bool_value("git_sync.enabled").unwrap_or(static_policy.enabled),
    allowed_directions: list("git_sync.allowed_directions", &static_policy.allowed_directions)
      .into_iter()
      .collect(),
    allowed_auth_methods: list("git_sync.allowed_auth_methods", &static_policy.allowed_auth_methods)
      .into_iter()
      .collect(),
    allowed_hosts: list("git_sync.allowed_hosts", &static_policy.allowed_hosts)
      .into_iter()
      .collect(),
    default_branch: string("git_sync.default_branch")
      .filter(|value| !value.trim().is_empty())
      .map(ToOwned::to_owned)
      .unwrap_or_else(|| static_policy.default_branch.clone()),
    auto_sync_allowed: bool_value("git_sync.auto_sync_allowed").unwrap_or(static_policy.auto_sync_allowed),
    webhook_allowed: bool_value("git_sync.webhook_allowed").unwrap_or(static_policy.webhook_allowed),
    ssh_host_key_policy,
    https_certificate_policy,
    max_mirror_storage_mb: overrides
      .get("git_sync.max_mirror_storage_mb")
      .and_then(|value| value.as_u64())
      .unwrap_or(static_policy.max_mirror_storage_mb),
    default_office_sync_mode,
    default_standalone_file_mode,
    allow_workspace_file_handling_override,
    mime_policy,
  })
}

pub fn extract_git_repo_host(repo_url: &str) -> Option<String> {
  fn host_from_authority(authority: &str) -> Option<String> {
    let without_user = authority.rsplit('@').next().unwrap_or(authority).trim();
    let host = if let Some(rest) = without_user.strip_prefix('[') {
      let (ipv6, after) = rest.split_once(']')?;
      if !after.is_empty() && !after.starts_with(':') {
        return None;
      }
      ipv6.trim()
    } else {
      without_user.split(':').next().unwrap_or(without_user).trim()
    };
    if host.is_empty() {
      None
    } else {
      Some(host.to_ascii_lowercase())
    }
  }

  let repo_url = repo_url.trim();
  if let Some(rest) = repo_url
    .strip_prefix("https://")
    .or_else(|| repo_url.strip_prefix("http://"))
    .or_else(|| repo_url.strip_prefix("ssh://"))
  {
    let authority = rest.split('/').next().unwrap_or_default();
    return host_from_authority(authority);
  }

  // SCP-style SSH URL with bracketed IPv6 literal (`git@[::1]:org/repo.git`).
  if let Some((authority_prefix, _path)) = repo_url.split_once("]:")
    && authority_prefix.contains("@[")
    && !authority_prefix.contains('/')
  {
    return host_from_authority(&format!("{authority_prefix}]"));
  }

  if let Some((authority, _)) = repo_url.split_once(':')
    && authority.contains('@')
    && !authority.contains('/')
  {
    return host_from_authority(authority);
  }

  None
}

#[cfg(test)]
mod tests {
  use std::collections::HashMap;

  use chrono::Utc;
  use myoxus_domain::git_sync::{AuthMethod, SyncDirection, TriggerMode};
  use uuid::Uuid;

  use super::*;

  fn sample_profile(
    office_sync_mode: Option<OfficeSyncMode>,
    standalone_file_mode: Option<StandaloneFileMode>,
  ) -> GitSyncProfile {
    let now = Utc::now();
    GitSyncProfile {
      id: Uuid::new_v4(),
      workspace_id: Uuid::new_v4(),
      owner_id: Uuid::new_v4(),
      repo_url: "https://git.example.test/team/repo.git".to_string(),
      branch: "main".to_string(),
      root_path: "content/".to_string(),
      manifest_path: ".myoxus-git-sync-manifest.json".to_string(),
      scope_revision: 0,
      force_full_projection: false,
      sync_direction: SyncDirection::Bidirectional,
      trigger_mode: TriggerMode::Manual,
      polling_interval_secs: None,
      cron_expression: None,
      cron_timezone: None,
      cron_misfire_policy: None,
      cron_next_scheduled_at: None,
      cron_pending_misfire_scheduled_for: None,
      auth_method: AuthMethod::HttpsToken,
      credential_id: None,
      enabled: true,
      max_mirror_storage_mb: None,
      office_sync_mode,
      standalone_file_mode,
      created_at: now,
      updated_at: now,
    }
  }

  #[test]
  fn effective_modes_inherit_live_admin_defaults_and_respect_override_lock() {
    let static_policy = GitSyncPolicyConfig::default();
    let overrides = HashMap::from([
      (
        "git_sync.default_office_sync_mode".to_string(),
        serde_json::json!("convert_all"),
      ),
      (
        "git_sync.default_standalone_file_mode".to_string(),
        serde_json::json!("documents_only"),
      ),
      (
        "git_sync.allow_workspace_file_handling_override".to_string(),
        serde_json::json!(true),
      ),
    ]);
    let policy = resolve_git_sync_policy(&static_policy, &overrides).expect("resolve policy");
    assert!(policy.lifecycle_policy().allow_workspace_file_handling_override);

    let inheriting = sample_profile(None, None);
    assert_eq!(
      policy.effective_office_sync_mode(&inheriting),
      OfficeSyncMode::ConvertAll
    );
    assert_eq!(
      policy.effective_standalone_file_mode(&inheriting),
      StandaloneFileMode::DocumentsOnly
    );

    let overridden = sample_profile(Some(OfficeSyncMode::AttachmentPage), Some(StandaloneFileMode::RawFiles));
    assert_eq!(
      policy.effective_office_sync_mode(&overridden),
      OfficeSyncMode::AttachmentPage
    );
    assert_eq!(
      policy.effective_standalone_file_mode(&overridden),
      StandaloneFileMode::RawFiles
    );

    // Flipping override lock off enforces Admin defaults gracefully without failing existing profiles.
    let mut locked_overrides = overrides;
    locked_overrides.insert(
      "git_sync.allow_workspace_file_handling_override".to_string(),
      serde_json::json!(false),
    );
    let locked_policy = resolve_git_sync_policy(&static_policy, &locked_overrides).expect("resolve locked policy");
    assert!(!locked_policy.lifecycle_policy().allow_workspace_file_handling_override);
    assert_eq!(locked_policy.profile_violation(&overridden), None);
    assert_eq!(
      locked_policy.effective_office_sync_mode(&overridden),
      OfficeSyncMode::ConvertAll
    );
    assert_eq!(
      locked_policy.effective_standalone_file_mode(&overridden),
      StandaloneFileMode::DocumentsOnly
    );
  }

  #[test]
  fn resolve_git_sync_policy_projects_live_mime_policy_overrides() {
    use myoxus_application::mime_policy::MimeValidationMode;

    let static_policy = GitSyncPolicyConfig::default();
    let baseline = resolve_git_sync_policy(&static_policy, &HashMap::new()).expect("baseline policy");
    assert_eq!(baseline.mime_policy.allowlist, static_policy.mime_allowlist_admin);
    assert!(baseline.mime_policy.blocklist.is_empty());
    assert_eq!(baseline.mime_policy.mode, MimeValidationMode::Warn);

    let overrides = HashMap::from([
      (
        "git_sync.mime_allowlist_admin".to_string(),
        serde_json::json!(["image/png", "application/pdf"]),
      ),
      (
        "git_sync.mime_blocklist_admin".to_string(),
        serde_json::json!(["image/svg+xml"]),
      ),
      ("git_sync.mime_validation_mode".to_string(), serde_json::json!("strict")),
    ]);
    let resolved = resolve_git_sync_policy(&static_policy, &overrides).expect("override policy");
    assert_eq!(
      resolved.mime_policy.allowlist,
      vec!["image/png".to_string(), "application/pdf".to_string()]
    );
    assert_eq!(resolved.mime_policy.blocklist, vec!["image/svg+xml".to_string()]);
    assert_eq!(resolved.mime_policy.mode, MimeValidationMode::Strict);
  }

  #[test]
  fn extract_git_repo_host_handles_ipv6_bracketed_authorities() {
    assert_eq!(
      extract_git_repo_host("https://[::1]:8443/org/repo.git").as_deref(),
      Some("::1")
    );
    assert_eq!(
      extract_git_repo_host("https://[::1]/org/repo.git").as_deref(),
      Some("::1")
    );
    assert_eq!(
      extract_git_repo_host("ssh://git@[2001:DB8::1]:2222/org/repo.git").as_deref(),
      Some("2001:db8::1")
    );
    assert_eq!(extract_git_repo_host("git@[::1]:org/repo.git").as_deref(), Some("::1"));
    assert_eq!(extract_git_repo_host("https://[::1]evil/org/repo.git"), None);
    assert_eq!(
      extract_git_repo_host("https://user@Git.Example.DE:8443/team/repo.git").as_deref(),
      Some("git.example.de")
    );
    assert_eq!(
      extract_git_repo_host("git@git.example.de:team/repo.git").as_deref(),
      Some("git.example.de")
    );
  }
}
