// SPDX-License-Identifier: AGPL-3.0-or-later
//! Provider-agnostic Identity Provider (IdP) group-to-OU reconciliation.
//!
//! This service is the single application-layer owner of Myoxus federated IdP
//! group sync across both OIDC (`source = oidc`) and SAML 2.0 (`source = saml`).
//! Configured provider groups may add, update, or remove only memberships whose
//! `source` matches the calling IdP protocol. Manual, import, LDAP, SCIM, and
//! other-IdP memberships are preserved untouched and reported as conflicts.
//! The service deliberately does not create direct `workspace_memberships`;
//! workspace access continues to flow through the existing OU permission model.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tracing::{debug, instrument, warn};

use myoxus_domain::entities::{
  OrganizationUnitMember, OrganizationUnitMemberSource, OrganizationUnitRole, OrganizationUnitStatus,
};
use myoxus_domain::ids::{OrganizationUnitId, UserId};
use myoxus_domain::repositories::{OrganizationUnitMemberRepository, OrganizationUnitRepository};

/// Maximum byte length accepted by login group normalization.
/// This is a claim-value limit, not a directory-size or group-count limit.
pub const MAX_IDP_GROUP_LENGTH: usize = 512;

/// Normalize a provider claim/attribute value identically for login and catalog
/// choices. Case and internal whitespace remain provider-owned; cosmetic
/// leading/trailing/repeated slashes collapse.
pub fn normalize_group_name(raw: &str) -> Option<String> {
  let trimmed = raw.trim().trim_matches('/');
  if trimmed.is_empty() || trimmed.len() > MAX_IDP_GROUP_LENGTH {
    return None;
  }

  // Keycloak and similar IdPs often emit path-style groups (`/org/team`).
  // Myoxus stores the normalized path without a leading slash so mapping rules
  // stay stable across providers that disagree on the cosmetic prefix.
  let mut collapsed = String::with_capacity(trimmed.len());
  let mut previous_was_slash = false;
  for ch in trimmed.chars() {
    if ch == '/' {
      if !previous_was_slash {
        collapsed.push(ch);
      }
      previous_was_slash = true;
    } else {
      collapsed.push(ch);
      previous_was_slash = false;
    }
  }
  Some(collapsed)
}

/// Fail-closed policy for enabled IdP group mapping when the provider assertion
/// or claim set does not contain the configured groups attribute/claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdpMissingGroupsPolicy {
  DenyLogin,
  AllowWithoutMemberships,
}

/// Policy for provider groups that do not match any configured OU mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdpUnknownGroupsPolicy {
  Ignore,
  DenyLogin,
}

/// One exact provider-group to organization-unit mapping rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdpGroupMappingRule {
  pub provider_group: String,
  pub target_unit_id: OrganizationUnitId,
  pub role: Option<OrganizationUnitRole>,
}

/// Server-normalized IdP group mapping contract consumed by the sync service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdpGroupMapping {
  pub default_role: OrganizationUnitRole,
  pub remove_missing_memberships: bool,
  pub missing_groups_policy: IdpMissingGroupsPolicy,
  pub unknown_groups: IdpUnknownGroupsPolicy,
  pub mappings: Vec<IdpGroupMappingRule>,
}

/// Input for one login-time IdP group reconciliation run.
#[derive(Debug, Clone, Copy)]
pub struct IdpGroupSyncInput<'a> {
  pub user_id: UserId,
  pub source: OrganizationUnitMemberSource,
  pub provider: &'a str,
  pub provider_subject: &'a str,
  pub provider_groups: Option<&'a [String]>,
  pub mapping: &'a IdpGroupMapping,
}

/// Side-effect summary used by API wiring for redacted audit events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdpGroupSyncEvent {
  pub action: IdpGroupSyncAction,
  pub unit_id: OrganizationUnitId,
  pub role: Option<OrganizationUnitRole>,
  pub previous_role: Option<OrganizationUnitRole>,
  pub source_conflict: Option<OrganizationUnitMemberSource>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdpGroupSyncAction {
  Added,
  Updated,
  Removed,
  SkippedConflict,
}

/// Aggregate reconciliation result. Counts intentionally avoid raw group names.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct IdpGroupSyncReport {
  pub desired_memberships: usize,
  pub ignored_unmapped_groups: usize,
  pub events: Vec<IdpGroupSyncEvent>,
}

#[derive(Debug, Error)]
pub enum IdpGroupSyncError {
  #[error("IdP groups claim is required for this provider")]
  GroupsClaimMissing,
  #[error("{0} IdP groups are not mapped to organization units")]
  UnknownGroups(usize),
  #[error("IdP group mapping target unit {0} does not exist")]
  TargetUnitMissing(OrganizationUnitId),
  #[error("IdP group mapping target unit {0} is inactive")]
  TargetUnitInactive(OrganizationUnitId),
  #[error("unsupported IdP group sync membership source: {0}")]
  UnsupportedSource(&'static str),
  #[error("IdP group sync repository error: {0}")]
  Repository(String),
}

/// Validate raw group claims before creating or linking a local user so
/// `DenyLogin` policies fail closed before provisioning writes occur.
pub fn validate_idp_login_claims(
  provider_groups: Option<&[String]>,
  mapping: &IdpGroupMapping,
) -> Result<(), IdpGroupSyncError> {
  let Some(provider_groups) = provider_groups else {
    return match mapping.missing_groups_policy {
      IdpMissingGroupsPolicy::AllowWithoutMemberships => Ok(()),
      IdpMissingGroupsPolicy::DenyLogin => Err(IdpGroupSyncError::GroupsClaimMissing),
    };
  };

  if mapping.unknown_groups == IdpUnknownGroupsPolicy::DenyLogin {
    let mapped_groups = mapping
      .mappings
      .iter()
      .map(|rule| rule.provider_group.trim())
      .filter(|group| !group.is_empty())
      .collect::<HashSet<_>>();
    let unknown_count = provider_groups
      .iter()
      .map(|group| group.trim())
      .filter(|group| !group.is_empty() && !mapped_groups.contains(*group))
      .count();
    if unknown_count > 0 {
      return Err(IdpGroupSyncError::UnknownGroups(unknown_count));
    }
  }

  Ok(())
}

#[derive(Clone)]
pub struct IdpGroupSyncService {
  units: Arc<dyn OrganizationUnitRepository>,
  members: Arc<dyn OrganizationUnitMemberRepository>,
}

impl IdpGroupSyncService {
  pub fn new(units: Arc<dyn OrganizationUnitRepository>, members: Arc<dyn OrganizationUnitMemberRepository>) -> Self {
    Self { units, members }
  }

  /// Reconcile one user's IdP groups into OU memberships for `input.source`.
  ///
  /// Only `OrganizationUnitMemberSource::Oidc` and `OrganizationUnitMemberSource::Saml`
  /// are permitted. The function is idempotent: re-running it with the same
  /// provider groups preserves existing memberships and only emits events for
  /// additions, role changes, stale removals, or protected-source conflicts.
  #[instrument(
    skip(self, input),
    fields(user_id = %input.user_id, source = input.source.as_str(), provider = input.provider)
  )]
  pub async fn reconcile(&self, input: IdpGroupSyncInput<'_>) -> Result<IdpGroupSyncReport, IdpGroupSyncError> {
    if !matches!(
      input.source,
      OrganizationUnitMemberSource::Oidc | OrganizationUnitMemberSource::Saml
    ) {
      return Err(IdpGroupSyncError::UnsupportedSource(input.source.as_str()));
    }

    let Some(provider_groups) = input.provider_groups else {
      return match input.mapping.missing_groups_policy {
        IdpMissingGroupsPolicy::AllowWithoutMemberships => {
          warn!(
            user_id = %input.user_id,
            source = input.source.as_str(),
            provider = input.provider,
            "idp group mapping enabled but configured groups claim is missing; login allowed by policy"
          );
          Ok(IdpGroupSyncReport::default())
        }
        IdpMissingGroupsPolicy::DenyLogin => Err(IdpGroupSyncError::GroupsClaimMissing),
      };
    };

    let provider_group_set = provider_groups
      .iter()
      .map(|group| group.trim())
      .filter(|group| !group.is_empty())
      .collect::<HashSet<_>>();
    let rules_by_group = input
      .mapping
      .mappings
      .iter()
      .filter(|rule| !rule.provider_group.trim().is_empty())
      .map(|rule| (rule.provider_group.trim(), rule))
      .collect::<HashMap<_, _>>();

    let unknown_count = provider_group_set
      .iter()
      .filter(|group| !rules_by_group.contains_key(**group))
      .count();
    if unknown_count > 0 && input.mapping.unknown_groups == IdpUnknownGroupsPolicy::DenyLogin {
      return Err(IdpGroupSyncError::UnknownGroups(unknown_count));
    }

    let mut report = IdpGroupSyncReport {
      ignored_unmapped_groups: unknown_count,
      ..IdpGroupSyncReport::default()
    };
    let mut desired_units = HashSet::new();

    for group in &provider_group_set {
      let Some(rule) = rules_by_group.get(*group) else {
        debug!(
          user_id = %input.user_id,
          source = input.source.as_str(),
          provider = input.provider,
          "ignoring unmapped IdP group"
        );
        continue;
      };

      let target_unit = self
        .units
        .get_by_id(rule.target_unit_id)
        .await
        .map_err(map_repo_error)?;
      let Some(target_unit) = target_unit else {
        return Err(IdpGroupSyncError::TargetUnitMissing(rule.target_unit_id));
      };
      if target_unit.status != OrganizationUnitStatus::Active {
        return Err(IdpGroupSyncError::TargetUnitInactive(rule.target_unit_id));
      }

      desired_units.insert(rule.target_unit_id);
      report.desired_memberships += 1;

      let previous = self
        .members
        .get(rule.target_unit_id, input.user_id)
        .await
        .map_err(map_repo_error)?;
      if let Some(existing) = previous.as_ref()
        && existing.source != input.source
      {
        report.events.push(IdpGroupSyncEvent {
          action: IdpGroupSyncAction::SkippedConflict,
          unit_id: rule.target_unit_id,
          role: Some(existing.role),
          previous_role: Some(existing.role),
          source_conflict: Some(existing.source),
        });
        debug!(
          user_id = %input.user_id,
          unit_id = %rule.target_unit_id,
          existing_source = existing.source.as_str(),
          sync_source = input.source.as_str(),
          "preserving OU membership owned by another source during IdP group sync"
        );
        continue;
      }

      let role = rule.role.unwrap_or(input.mapping.default_role);
      let now = Utc::now();
      let saved = self
        .members
        .upsert(&OrganizationUnitMember {
          unit_id: rule.target_unit_id,
          user_id: input.user_id,
          role,
          source: input.source,
          metadata: idp_member_metadata(
            input.source,
            input.provider,
            input.provider_subject,
            &rule.provider_group,
            now,
          ),
          created_at: now,
          updated_at: now,
        })
        .await
        .map_err(map_repo_error)?;

      let previous_role = previous.as_ref().map(|member| member.role);
      let changed = previous_role != Some(saved.role);
      if previous.is_none() || changed {
        report.events.push(IdpGroupSyncEvent {
          action: if previous.is_none() {
            IdpGroupSyncAction::Added
          } else {
            IdpGroupSyncAction::Updated
          },
          unit_id: saved.unit_id,
          role: Some(saved.role),
          previous_role,
          source_conflict: None,
        });
      }
    }

    if input.mapping.remove_missing_memberships {
      for member in self
        .members
        .list_for_user(input.user_id)
        .await
        .map_err(map_repo_error)?
      {
        if member.source == input.source && !desired_units.contains(&member.unit_id) {
          self
            .members
            .remove(member.unit_id, input.user_id)
            .await
            .map_err(map_repo_error)?;
          report.events.push(IdpGroupSyncEvent {
            action: IdpGroupSyncAction::Removed,
            unit_id: member.unit_id,
            role: None,
            previous_role: Some(member.role),
            source_conflict: None,
          });
        }
      }
    }

    Ok(report)
  }
}

fn map_repo_error(error: myoxus_domain::repositories::RepositoryError) -> IdpGroupSyncError {
  IdpGroupSyncError::Repository(error.to_string())
}

fn idp_member_metadata(
  source: OrganizationUnitMemberSource,
  provider: &str,
  provider_subject: &str,
  provider_group: &str,
  synced_at: chrono::DateTime<Utc>,
) -> serde_json::Value {
  serde_json::json!({
    "source": source.as_str(),
    "provider": provider,
    "providerSubjectHash": stable_hash(provider_subject),
    "providerGroupHash": stable_hash(provider_group),
    "syncedAt": synced_at.to_rfc3339(),
  })
}

fn stable_hash(value: &str) -> String {
  let mut hasher = Sha256::new();
  hasher.update(value.as_bytes());
  hex::encode(hasher.finalize())
}
