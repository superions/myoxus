// SPDX-License-Identifier: AGPL-3.0-or-later
//! Input normalization, credential-payload, and error-mapping helpers for Git Sync GraphQL resolvers.

use std::sync::Arc;

use async_graphql::{Context, ErrorExtensions, Result};
use serde_json::json;

use myoxus_application::git_sync::{
  CreateGitSyncProfile, EncryptedGitCredential, GitSyncLifecycleError, GitSyncLifecycleService,
  GitSyncLifecycleStoreError, GitSyncProfilePatch, UpdateGitSyncProfile,
};
use myoxus_application::permission::AccessController;

use crate::git_sync_engine::policy::EffectiveGitSyncPolicy;

use super::admin_dashboard::ensure_admin;
use super::git_sync;
use super::workspace_types::GitSyncStorageUsageType;

pub(super) fn normalize_required_input(field_name: &str, value: &str) -> Result<String> {
  let trimmed = value.trim();
  if trimmed.is_empty() {
    return Err(async_graphql::Error::new(format!("{field_name} must not be empty")));
  }
  Ok(trimmed.to_string())
}

pub(super) fn normalize_optional_secret(value: Option<&str>) -> Option<String> {
  value.filter(|value| !value.trim().is_empty()).map(str::to_string)
}

pub(super) fn normalize_optional_credential_identity(value: Option<&str>) -> Option<String> {
  value
    .map(str::trim)
    .filter(|value| !value.is_empty())
    .map(str::to_string)
}

pub(super) fn normalize_root_path(root_path: &str) -> Result<String> {
  let root_path = root_path.trim().trim_end_matches('/');
  if root_path.is_empty() {
    return Err(async_graphql::Error::new("rootPath must not be empty"));
  }
  if root_path.starts_with('/') {
    return Err(async_graphql::Error::new(
      "rootPath must be relative and must not start with '/'",
    ));
  }
  if root_path.contains('\\') {
    return Err(async_graphql::Error::new("rootPath must not contain backslashes"));
  }
  if root_path.contains('\0') {
    return Err(async_graphql::Error::new("rootPath must not contain null bytes"));
  }
  if root_path
    .split('/')
    .any(|segment| segment.is_empty() || segment == "." || segment == "..")
  {
    return Err(async_graphql::Error::new(
      "rootPath must not contain empty, '.', or '..' path segments",
    ));
  }

  Ok(format!("{root_path}/"))
}

pub(super) fn build_credential_payload(
  auth_method: myoxus_domain::git_sync::AuthMethod,
  input: &git_sync::GitSyncProfileInput,
) -> Result<Vec<u8>> {
  build_credential_payload_fields(
    auth_method,
    input.token.as_deref(),
    input.password.as_deref(),
    input.username.as_deref(),
    input.ssh_private_key.as_deref(),
    input.ssh_passphrase.as_deref(),
  )
}

pub(super) fn build_credential_payload_fields(
  auth_method: myoxus_domain::git_sync::AuthMethod,
  token: Option<&str>,
  password: Option<&str>,
  username: Option<&str>,
  ssh_private_key: Option<&str>,
  ssh_passphrase: Option<&str>,
) -> Result<Vec<u8>> {
  let payload = match auth_method {
    myoxus_domain::git_sync::AuthMethod::HttpsToken => {
      let token = normalize_optional_secret(token)
        .ok_or_else(|| async_graphql::Error::new("token required for HttpsToken authentication"))?;
      let username = normalize_optional_credential_identity(username);
      json!({
        "token": token,
        "username": username,
      })
    }
    myoxus_domain::git_sync::AuthMethod::HttpsPassword => {
      let password = normalize_optional_secret(password)
        .ok_or_else(|| async_graphql::Error::new("password required for HttpsPassword authentication"))?;
      let username = normalize_optional_credential_identity(username)
        .ok_or_else(|| async_graphql::Error::new("username required for HttpsPassword authentication"))?;
      json!({
        "username": username,
        "password": password,
      })
    }
    myoxus_domain::git_sync::AuthMethod::SshKey => {
      let private_key = normalize_optional_secret(ssh_private_key)
        .ok_or_else(|| async_graphql::Error::new("sshPrivateKey required for SshKey authentication"))?;
      let passphrase = normalize_optional_secret(ssh_passphrase);
      json!({
        "privateKey": private_key,
        "passphrase": passphrase,
      })
    }
  };

  serde_json::to_vec(&payload).map_err(|e| async_graphql::Error::new(format!("invalid credential payload: {e}")))
}

pub(super) fn maybe_i64(value: async_graphql::MaybeUndefined<i64>) -> Option<Option<i64>> {
  match value {
    async_graphql::MaybeUndefined::Undefined => None,
    async_graphql::MaybeUndefined::Null => Some(None),
    async_graphql::MaybeUndefined::Value(value) => Some(Some(value)),
  }
}

pub(super) fn maybe_string(value: async_graphql::MaybeUndefined<String>) -> Option<Option<String>> {
  match value {
    async_graphql::MaybeUndefined::Undefined => None,
    async_graphql::MaybeUndefined::Null => Some(None),
    async_graphql::MaybeUndefined::Value(value) => Some(Some(value)),
  }
}

pub(super) fn git_sync_lifecycle_service(
  state: &Arc<crate::state::ApiState>,
  pool: sqlx::PgPool,
  policy: &EffectiveGitSyncPolicy,
  source: &'static str,
  actor_id: Option<uuid::Uuid>,
) -> GitSyncLifecycleService {
  let store = Arc::new(myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool.clone()));
  let repository = state
    .git_sync_repository_builder()
    .build(pool, policy, source, actor_id);
  GitSyncLifecycleService::new(store, repository)
}

pub(super) fn map_git_sync_lifecycle_error(error: GitSyncLifecycleError) -> async_graphql::Error {
  let (message, code) = match error {
    GitSyncLifecycleError::InvalidInput(message) => (message, "GitSyncInvalidInput".to_string()),
    GitSyncLifecycleError::Connection(failure) => (failure.message, failure.class.to_string()),
    GitSyncLifecycleError::Store(GitSyncLifecycleStoreError::NotFound) => {
      ("Git-Sync profile not found".to_string(), "GitSyncNotFound".to_string())
    }
    GitSyncLifecycleError::Store(GitSyncLifecycleStoreError::RunningSync) => (
      "Git-Sync profile has a running sync and cannot be changed".to_string(),
      "GitSyncRunning".to_string(),
    ),
    GitSyncLifecycleError::Store(GitSyncLifecycleStoreError::Conflict(message)) => {
      (message, "GitSyncConflict".to_string())
    }
    GitSyncLifecycleError::Store(GitSyncLifecycleStoreError::Storage(message)) => {
      tracing::error!(error = %message, "Git-Sync lifecycle persistence failed");
      (
        "Git-Sync lifecycle persistence failed".to_string(),
        "GitSyncPersistence".to_string(),
      )
    }
  };
  let field = if message.contains("timezone") || message.contains("IANA") {
    Some("cronTimezone")
  } else if message.contains("misfire") {
    Some("cronMisfirePolicy")
  } else if message.contains("Cron") {
    Some("cronExpression")
  } else {
    None
  };
  async_graphql::Error::new(message).extend_with(|_, extensions| {
    extensions.set("code", code);
    if let Some(field) = field {
      extensions.set("field", field);
    }
  })
}

pub(super) fn map_git_sync_schedule_error(
  error: myoxus_application::scheduling::cron::CronScheduleError,
) -> async_graphql::Error {
  use myoxus_application::scheduling::cron::CronScheduleError;
  let field = match error {
    CronScheduleError::Timezone(_) => "cronTimezone",
    _ => "cronExpression",
  };
  async_graphql::Error::new(error.to_string()).extend_with(|_, extensions| {
    extensions.set("code", "GitSyncInvalidSchedule");
    extensions.set("field", field);
  })
}

pub(super) async fn git_sync_schedule_preview(
  ctx: &Context<'_>,
  cron: String,
  cron_timezone: String,
  count: Option<i32>,
) -> Result<Vec<git_sync::GitSyncScheduleOccurrenceType>> {
  let _ = crate::graphql::utils::require_session(ctx).await?;
  let count = count.unwrap_or(5);
  if !(1..=100).contains(&count) {
    return Err(
      async_graphql::Error::new("count must be between 1 and 100").extend_with(|_, extensions| {
        extensions.set("code", "GitSyncInvalidSchedule");
        extensions.set("field", "count");
      }),
    );
  }
  let schedule = myoxus_application::scheduling::cron::CronSchedule::parse(&cron, &cron_timezone)
    .map_err(map_git_sync_schedule_error)?;
  schedule
    .occurrences_after(chrono::Utc::now(), count as usize)
    .map(|values| {
      values
        .into_iter()
        .map(|value| git_sync::GitSyncScheduleOccurrenceType {
          scheduled_at_utc: value.scheduled_at_utc,
          local_date_time: value.local_date_time,
          utc_offset_seconds: value.utc_offset_seconds,
        })
        .collect()
    })
    .map_err(map_git_sync_schedule_error)
}

async fn resolve_policy_redacted(
  state: &crate::state::ApiState,
  context: &'static str,
) -> Result<crate::git_sync_engine::policy::EffectiveGitSyncPolicy> {
  state.effective_git_sync_policy().await.map_err(|error| {
    tracing::warn!(context, %error, "failed to resolve effective Git-Sync policy");
    async_graphql::Error::new("failed to resolve Git-Sync policy")
  })
}

#[tracing::instrument(skip(ctx))]
pub(super) async fn git_sync_storage_usage(ctx: &Context<'_>) -> Result<GitSyncStorageUsageType> {
  let state = ctx
    .data::<Arc<crate::state::ApiState>>()
    .map_err(|_| "ApiState missing")?;
  ensure_admin(ctx, state).await?;

  let repo_base_dir = std::path::PathBuf::from(&state.config.git_sync.repo_base_dir);
  let policy = resolve_policy_redacted(state, "storage_usage").await?;
  let max_mirror_storage_mb = policy.max_mirror_storage_mb;

  let usage = myoxus_infrastructure::disk::compute_usage(&repo_base_dir, max_mirror_storage_mb).await;

  Ok(GitSyncStorageUsageType {
    total_bytes: usage.total_bytes as i64,
    repo_count: usage.entry_count as i32,
    free_bytes: usage.free_bytes as i64,
    capacity_bytes: usage.capacity_bytes as i64,
    limit_bytes: usage.limit_bytes as i64,
    usage_percent: usage.usage_percent(),
  })
}

pub(super) async fn create_git_sync_profile(
  ctx: &Context<'_>,
  workspace_id: String,
  input: git_sync::GitSyncProfileInput,
) -> Result<git_sync::GitSyncProfileType> {
  let (state, snapshot) = crate::graphql::utils::require_session(ctx).await?;
  let workspace_id =
    uuid::Uuid::parse_str(&workspace_id).map_err(|_| async_graphql::Error::new("invalid workspace id"))?;
  // Require admin permission on the workspace
  state
    .permission_service()
    .assert(
      &myoxus_application::permission::WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id,
      },
      myoxus_domain::permission::WorkspaceAction::SettingsUpdate,
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;

  let Some(pool) = state.metrics_pool() else {
    return Err(async_graphql::Error::new("database not available"));
  };
  let policy = resolve_policy_redacted(&state, "create_profile").await?;
  let auth_method = git_sync::map_auth_method_to_domain(input.auth_method);
  let sync_direction = input
    .sync_direction
    .map(git_sync::map_sync_direction_to_domain)
    .unwrap_or(myoxus_domain::git_sync::SyncDirection::Bidirectional);
  let trigger_mode = input
    .trigger_mode
    .map(git_sync::map_trigger_mode_to_domain)
    .unwrap_or(myoxus_domain::git_sync::TriggerMode::Manual);
  let repo_url = normalize_required_input("repo_url", input.repo_url.as_str())?;
  let branch = match input.branch.as_deref() {
    Some(branch) => normalize_required_input("branch", branch)?,
    None => normalize_required_input("default_branch", policy.default_branch.as_str())?,
  };
  let root_path = normalize_root_path(input.root_path.as_deref().unwrap_or("content/"))?;
  let credential_plaintext = build_credential_payload(auth_method, &input)?;
  let credential_data = myoxus_infrastructure::crypto::encrypt(&state.config.crypto.private_key, &credential_plaintext)
    .map_err(|error| {
      tracing::error!(%error, "Git-Sync credential encryption failed");
      async_graphql::Error::new("credential encryption failed")
    })?;
  let credential_json: serde_json::Value = serde_json::from_slice(&credential_plaintext)
    .map_err(|_| async_graphql::Error::new("invalid credential payload"))?;
  let remote_auth = crate::git_sync_engine::credential::build_auth(uuid::Uuid::nil(), auth_method, &credential_json)
    .map_err(|error| async_graphql::Error::new(error.to_string()))?;
  let credential_expires_at = input.credential_expires_at;
  let service = git_sync_lifecycle_service(&state, pool, &policy, "graphql_profile_create", Some(snapshot.user.id));
  let created = service
    .create(
      &policy.lifecycle_policy(),
      CreateGitSyncProfile {
        workspace_id,
        owner_id: snapshot.user.id,
        repo_url,
        branch,
        root_path,
        sync_direction,
        trigger_mode,
        polling_interval_secs: input.polling_interval_secs,
        cron_expression: input.cron_expression,
        cron_timezone: input.cron_timezone,
        cron_misfire_policy: input
          .cron_misfire_policy
          .map(git_sync::map_cron_misfire_policy_to_domain),
        auth_method,
        enabled: true,
        max_mirror_storage_mb: input.max_mirror_storage_mb,
        office_sync_mode: input.office_sync_mode.map(git_sync::map_office_sync_mode_to_domain),
        standalone_file_mode: input
          .standalone_file_mode
          .map(git_sync::map_standalone_file_mode_to_domain),
        credential: EncryptedGitCredential {
          label: "default".to_string(),
          ciphertext: credential_data,
          expires_at: credential_expires_at,
        },
        remote_auth,
      },
    )
    .await
    .map_err(map_git_sync_lifecycle_error)?;
  Ok(git_sync::map_profile_with_policy(
    created,
    credential_expires_at,
    &policy,
  ))
}

pub(super) async fn update_git_sync_profile(
  ctx: &Context<'_>,
  profile_id: String,
  input: git_sync::UpdateGitSyncProfileInput,
) -> Result<git_sync::GitSyncProfileType> {
  let (state, snapshot) = crate::graphql::utils::require_session(ctx).await?;
  let profile_id = uuid::Uuid::parse_str(&profile_id).map_err(|_| async_graphql::Error::new("invalid profile id"))?;
  let Some(pool) = state.metrics_pool() else {
    return Err(async_graphql::Error::new("database not available"));
  };
  let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool.clone());
  let current = store
    .get_profile(profile_id)
    .await
    .map_err(|_| async_graphql::Error::new("Git-Sync profile not found"))?;
  state
    .permission_service()
    .assert(
      &myoxus_application::permission::WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: current.workspace_id,
      },
      myoxus_domain::permission::WorkspaceAction::SettingsUpdate,
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;

  let policy = resolve_policy_redacted(&state, "update_profile").await?;
  let (auth_method, remote_auth, encrypted_credential) = if let Some(credential) = input.credential {
    let auth_method = git_sync::map_auth_method_to_domain(credential.auth_method);
    let plaintext = build_credential_payload_fields(
      auth_method,
      credential.token.as_deref(),
      credential.password.as_deref(),
      credential.username.as_deref(),
      credential.ssh_private_key.as_deref(),
      credential.ssh_passphrase.as_deref(),
    )?;
    let json: serde_json::Value =
      serde_json::from_slice(&plaintext).map_err(|_| async_graphql::Error::new("invalid credential payload"))?;
    let remote_auth = crate::git_sync_engine::credential::build_auth(profile_id, auth_method, &json)
      .map_err(|error| async_graphql::Error::new(error.to_string()))?;
    let encrypted = myoxus_infrastructure::crypto::encrypt(&state.config.crypto.private_key, &plaintext)
      .map_err(|_| async_graphql::Error::new("credential encryption failed"))?;
    (
      Some(auth_method),
      remote_auth,
      Some(EncryptedGitCredential {
        label: "default".to_string(),
        ciphertext: encrypted,
        expires_at: credential.expires_at,
      }),
    )
  } else {
    let credential_id = current
      .credential_id
      .ok_or_else(|| async_graphql::Error::new("Git-Sync profile has no credential"))?;
    let encrypted = store
      .get_credential_encrypted_data(credential_id)
      .await
      .map_err(|_| async_graphql::Error::new("Git-Sync credential not found"))?;
    let json = crate::git_sync_engine::credential::decrypt(&state.config.crypto.private_key, &encrypted)
      .map_err(|_| async_graphql::Error::new("Git-Sync credential could not be decoded"))?;
    let remote_auth = crate::git_sync_engine::credential::build_auth(profile_id, current.auth_method, &json)
      .map_err(|_| async_graphql::Error::new("Git-Sync credential is invalid"))?;
    (None, remote_auth, None)
  };

  let patch = GitSyncProfilePatch {
    repo_url: input
      .repo_url
      .as_deref()
      .map(|value| normalize_required_input("repo_url", value))
      .transpose()?,
    branch: input
      .branch
      .as_deref()
      .map(|value| normalize_required_input("branch", value))
      .transpose()?,
    root_path: input.root_path.as_deref().map(normalize_root_path).transpose()?,
    sync_direction: input.sync_direction.map(git_sync::map_sync_direction_to_domain),
    trigger_mode: input.trigger_mode.map(git_sync::map_trigger_mode_to_domain),
    polling_interval_secs: maybe_i64(input.polling_interval_secs),
    cron_expression: maybe_string(input.cron_expression),
    cron_timezone: maybe_string(input.cron_timezone),
    cron_misfire_policy: match input.cron_misfire_policy {
      async_graphql::MaybeUndefined::Undefined => None,
      async_graphql::MaybeUndefined::Null => Some(None),
      async_graphql::MaybeUndefined::Value(value) => Some(Some(git_sync::map_cron_misfire_policy_to_domain(value))),
    },
    auth_method,
    enabled: input.enabled,
    max_mirror_storage_mb: maybe_i64(input.max_mirror_storage_mb),
    office_sync_mode: match input.office_sync_mode {
      async_graphql::MaybeUndefined::Undefined => None,
      async_graphql::MaybeUndefined::Null => Some(None),
      async_graphql::MaybeUndefined::Value(value) => Some(Some(git_sync::map_office_sync_mode_to_domain(value))),
    },
    standalone_file_mode: match input.standalone_file_mode {
      async_graphql::MaybeUndefined::Undefined => None,
      async_graphql::MaybeUndefined::Null => Some(None),
      async_graphql::MaybeUndefined::Value(value) => Some(Some(git_sync::map_standalone_file_mode_to_domain(value))),
    },
  };
  let service = git_sync_lifecycle_service(&state, pool, &policy, "graphql_profile_update", Some(snapshot.user.id));
  let updated = service
    .update(
      &policy.lifecycle_policy(),
      UpdateGitSyncProfile {
        profile_id,
        patch,
        credential: encrypted_credential,
        remote_auth,
      },
    )
    .await
    .map_err(map_git_sync_lifecycle_error)?;
  let expires_at = if let Some(credential_id) = updated.credential_id {
    store
      .get_credential(credential_id)
      .await
      .ok()
      .and_then(|credential| credential.expires_at)
  } else {
    None
  };
  Ok(git_sync::map_profile_with_policy(updated, expires_at, &policy))
}

pub(super) async fn delete_git_sync_profile(ctx: &Context<'_>, profile_id: String) -> Result<bool> {
  let (state, snapshot) = crate::graphql::utils::require_session(ctx).await?;
  let profile_id = uuid::Uuid::parse_str(&profile_id).map_err(|_| async_graphql::Error::new("invalid profile id"))?;
  let Some(pool) = state.metrics_pool() else {
    return Err(async_graphql::Error::new("database not available"));
  };
  let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool.clone());
  // Fetch profile to check workspace ownership
  let profile = store.get_profile(profile_id).await.map_err(|error| {
    if !matches!(error, myoxus_infrastructure::git_sync::GitSyncStoreError::NotFound) {
      tracing::warn!(%profile_id, %error, "failed to load Git-Sync profile for deletion");
    }
    async_graphql::Error::new("Git-Sync profile not found")
  })?;
  state
    .permission_service()
    .assert(
      &myoxus_application::permission::WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: profile.workspace_id,
      },
      myoxus_domain::permission::WorkspaceAction::SettingsUpdate,
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  let service = GitSyncLifecycleService::new(
    Arc::new(myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool)),
    Arc::new(myoxus_infrastructure::git_sync::Git2Adapter::new()),
  );
  service.delete(profile_id).await.map_err(map_git_sync_lifecycle_error)?;
  tracing::info!(
    profile_id = %profile_id,
    user_id = %snapshot.user.id,
    workspace_id = %profile.workspace_id,
    action = "credential_deleted",
    auth_method = %profile.auth_method,
    "git-sync credentials deleted (profile removed)"
  );
  Ok(true)
}

pub(super) async fn git_sync_profile_delete_impact(
  ctx: &Context<'_>,
  profile_id: String,
) -> Result<git_sync::GitSyncDeleteImpactType> {
  let (state, snapshot) = crate::graphql::utils::require_session(ctx).await?;
  let profile_id = uuid::Uuid::parse_str(&profile_id).map_err(|_| async_graphql::Error::new("invalid profile id"))?;
  let Some(pool) = state.metrics_pool() else {
    return Err(async_graphql::Error::new("database not available"));
  };
  let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool.clone());
  let profile = store
    .get_profile(profile_id)
    .await
    .map_err(|_| async_graphql::Error::new("Git-Sync profile not found"))?;
  state
    .permission_service()
    .assert(
      &myoxus_application::permission::WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: profile.workspace_id,
      },
      myoxus_domain::permission::WorkspaceAction::SettingsUpdate,
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  let service = GitSyncLifecycleService::new(
    Arc::new(myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool)),
    Arc::new(myoxus_infrastructure::git_sync::Git2Adapter::new()),
  );
  service
    .delete_impact(profile_id)
    .await
    .map(git_sync::map_delete_impact)
    .map_err(map_git_sync_lifecycle_error)
}

pub(super) async fn trigger_git_sync(
  ctx: &Context<'_>,
  workspace_id: String,
  direction: Option<git_sync::GitSyncDirectionType>,
) -> Result<git_sync::GitSyncRunType> {
  let (state, snapshot) = crate::graphql::utils::require_session(ctx).await?;
  let workspace_id =
    uuid::Uuid::parse_str(&workspace_id).map_err(|_| async_graphql::Error::new("invalid workspace id"))?;
  state
    .permission_service()
    .assert(
      &myoxus_application::permission::WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id,
      },
      myoxus_domain::permission::WorkspaceAction::SettingsUpdate,
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;

  let Some(pool) = state.metrics_pool() else {
    return Err(async_graphql::Error::new("database not available"));
  };
  let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool.clone());
  let policy = resolve_policy_redacted(&state, "trigger_sync").await?;
  if !policy.enabled {
    return Err(async_graphql::Error::new(
      "Git Sync is disabled by administrator policy",
    ));
  }
  let profile = store
    .get_profile_by_workspace(workspace_id)
    .await
    .map_err(|error| {
      tracing::warn!(%workspace_id, %error, "failed to load Git-Sync profile for manual trigger");
      async_graphql::Error::new("Git-Sync profile lookup failed")
    })?
    .ok_or_else(|| async_graphql::Error::new("no git sync profile configured for this workspace"))?;
  if !profile.enabled {
    return Err(async_graphql::Error::new("Git Sync profile is disabled"));
  }
  let run_direction = direction
    .map(git_sync::map_sync_direction_to_domain)
    .unwrap_or(profile.sync_direction);
  if run_direction != profile.sync_direction {
    return Err(async_graphql::Error::new(
      "manual trigger direction must equal the configured profile direction",
    ));
  }
  if !policy.is_sync_direction_allowed(run_direction) {
    return Err(async_graphql::Error::new(
      "sync direction is not allowed by administrator policy",
    ));
  }
  let (created, inserted) = store
    .create_pending_run_if_absent(
      profile.id,
      run_direction,
      myoxus_domain::git_sync::GitSyncRunSource::Manual,
    )
    .await
    .map_err(|error| {
      tracing::warn!(profile_id = %profile.id, %error, "failed to create or select Git-Sync pending run");
      async_graphql::Error::new("failed to schedule Git-Sync run")
    })?;
  tracing::info!(run_id = %created.id, profile_id = %profile.id, inserted, "sync run triggered via GraphQL");

  let queue = state
    .redis_queue()
    .ok_or_else(|| async_graphql::Error::new("Git Sync dispatcher is unavailable; Pending run remains recoverable"))?;
  let dispatched = crate::git_sync_engine::dispatch::dispatch_run(
    &queue,
    &store,
    crate::git_sync_engine::dispatch::pending_dispatch(created),
  )
  .await
  .map_err(|error| {
    tracing::error!(profile_id = %profile.id, %error, "Git-Sync manual dispatch failed");
    async_graphql::Error::new("Git Sync dispatcher failed; Pending run remains recoverable")
  })?;

  Ok(git_sync::map_run(dispatched))
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn test_git_connection(
  ctx: &Context<'_>,
  repo_url: String,
  branch: Option<String>,
  auth_method: git_sync::GitSyncAuthMethodType,
  token: Option<String>,
  username: Option<String>,
  password: Option<String>,
  ssh_private_key: Option<String>,
  ssh_passphrase: Option<String>,
) -> Result<bool> {
  let (state, snapshot) = crate::graphql::utils::require_session(ctx).await?;
  let Some(pool) = state.metrics_pool() else {
    return Err(async_graphql::Error::new("database not available"));
  };
  let policy = resolve_policy_redacted(&state, "test_connection").await?;
  let auth_method_domain = git_sync::map_auth_method_to_domain(auth_method);
  let repo_url = normalize_required_input("repo_url", &repo_url)?;
  let branch = branch
    .as_deref()
    .unwrap_or(policy.default_branch.as_str())
    .trim()
    .to_string();
  let credential_plaintext = build_credential_payload_fields(
    auth_method_domain,
    token.as_deref(),
    password.as_deref(),
    username.as_deref(),
    ssh_private_key.as_deref(),
    ssh_passphrase.as_deref(),
  )?;
  let credential_json: serde_json::Value = serde_json::from_slice(&credential_plaintext)
    .map_err(|_| async_graphql::Error::new("invalid credential payload"))?;
  let git_auth =
    crate::git_sync_engine::credential::build_auth(uuid::Uuid::nil(), auth_method_domain, &credential_json)
      .map_err(|error| async_graphql::Error::new(error.to_string()))?;
  let service = git_sync_lifecycle_service(&state, pool, &policy, "graphql_connection_test", Some(snapshot.user.id));
  service
    .test_connection(
      &policy.lifecycle_policy(),
      &repo_url,
      &branch,
      auth_method_domain,
      &git_auth,
    )
    .await
    .map(|_| true)
    .map_err(map_git_sync_lifecycle_error)
}

fn map_conflict_resolution_error(
  error: crate::git_sync_engine::conflicts::ConflictResolutionError,
) -> async_graphql::Error {
  use crate::git_sync_engine::conflicts::ConflictResolutionError;
  let (code, message) = match error {
    ConflictResolutionError::AlreadyResolved(_) => ("GitSyncConflictAlreadyResolved", error.to_string()),
    ConflictResolutionError::InvalidResolution(_) => ("GitSyncInvalidResolution", error.to_string()),
    ConflictResolutionError::Validation(_) => ("GitSyncConflictValidation", error.to_string()),
    ConflictResolutionError::Busy(_) => ("GitSyncConflictBusy", error.to_string()),
    ConflictResolutionError::NotFound(_) => ("GitSyncConflictNotFound", error.to_string()),
    ConflictResolutionError::Git(details) => {
      tracing::warn!(error = %details, "Git-Sync conflict resolution Git operation failed");
      (
        "GitSyncGitError",
        "Git operation failed while resolving conflict".to_string(),
      )
    }
    ConflictResolutionError::Storage(details) => {
      tracing::warn!(error = %details, "Git-Sync conflict resolution storage operation failed");
      (
        "GitSyncStorageError",
        "Storage operation failed while resolving conflict".to_string(),
      )
    }
  };
  async_graphql::Error::new(message).extend_with(|_, extensions| {
    extensions.set("code", code);
  })
}

pub(super) async fn resolve_git_sync_conflict(
  ctx: &Context<'_>,
  input: git_sync::ResolveConflictInput,
) -> Result<bool> {
  let (state, snapshot) = crate::graphql::utils::require_session(ctx).await?;
  let conflict_id =
    uuid::Uuid::parse_str(&input.conflict_id).map_err(|_| async_graphql::Error::new("invalid conflict id"))?;
  let Some(pool) = state.metrics_pool() else {
    return Err(async_graphql::Error::new("database not available"));
  };
  let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool.clone());
  // Fetch conflict first to get profile_id, then check permission BEFORE resolving
  let conflict = store.get_conflict(conflict_id).await.map_err(|error| {
    if !matches!(error, myoxus_infrastructure::git_sync::GitSyncStoreError::NotFound) {
      tracing::warn!(%conflict_id, %error, "failed to load Git-Sync conflict");
    }
    async_graphql::Error::new("Git-Sync conflict not found")
  })?;
  let profile = store.get_profile(conflict.profile_id).await.map_err(|error| {
    if !matches!(error, myoxus_infrastructure::git_sync::GitSyncStoreError::NotFound) {
      tracing::warn!(profile_id = %conflict.profile_id, %error, "failed to load Git-Sync profile for conflict");
    }
    async_graphql::Error::new("Git-Sync profile not found")
  })?;
  state
    .permission_service()
    .assert(
      &myoxus_application::permission::WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: profile.workspace_id,
      },
      myoxus_domain::permission::WorkspaceAction::SettingsUpdate,
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  let resolution = git_sync::map_resolution_to_domain(input.resolution);
  if conflict.conflict_type == myoxus_domain::git_sync::ConflictType::ModifyVsDelete
    && resolution == myoxus_domain::git_sync::ConflictResolution::GitWins
  {
    state
      .permission_service()
      .assert(
        &myoxus_application::permission::DocResource {
          user_id: snapshot.user.id,
          workspace_id: profile.workspace_id,
          doc_id: conflict.doc_id,
        },
        myoxus_domain::permission::DocAction::Delete,
      )
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
  } else if matches!(
    resolution,
    myoxus_domain::git_sync::ConflictResolution::GitWins | myoxus_domain::git_sync::ConflictResolution::ManualMerge
  ) {
    state
      .permission_service()
      .assert(
        &myoxus_application::permission::DocResource {
          user_id: snapshot.user.id,
          workspace_id: profile.workspace_id,
          doc_id: conflict.doc_id,
        },
        myoxus_domain::permission::DocAction::Update,
      )
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
  }
  let policy = resolve_policy_redacted(&state, "resolve_document_conflict").await?;
  let resolution_ctx = crate::git_sync_engine::conflicts::ConflictResolutionContext {
    store: &store,
    profile: &profile,
    resolved_by: snapshot.user.id,
    blob_storage: Some(state.storage().as_ref()),
    config: Some(&state.config),
    policy: Some(&policy),
    locks: Some(state.git_sync_locks()),
    lock_redis: Some(state.lock_redis()),
  };
  Box::pin(crate::git_sync_engine::conflicts::resolve_document_conflict(
    &resolution_ctx,
    &conflict,
    resolution,
    input.merged_content,
  ))
  .await
  .map_err(map_conflict_resolution_error)?;
  myoxus_infrastructure::quota_cache::QuotaCache::with_all_ttls(
    state.redis_port(),
    &state.config.redis.namespace,
    state.config.redis.cache_ttl_quota_seconds,
    state.config.redis.cache_ttl_usage_seconds,
    state.config.redis.cache_ttl_git_status_seconds,
  )
  .invalidate_git_status(profile.workspace_id)
  .await;
  tracing::info!(conflict_id = %conflict_id, resolution = %resolution, "conflict resolved via GraphQL");
  Ok(true)
}

pub(super) async fn resolve_git_sync_file_conflict(
  ctx: &Context<'_>,
  input: git_sync::ResolveFileConflictInput,
) -> Result<bool> {
  let (state, snapshot) = crate::graphql::utils::require_session(ctx).await?;
  let conflict_id =
    uuid::Uuid::parse_str(&input.conflict_id).map_err(|_| async_graphql::Error::new("invalid conflict id"))?;
  let Some(pool) = state.metrics_pool() else {
    return Err(async_graphql::Error::new("database not available"));
  };
  let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool.clone());
  let conflict = store.get_file_conflict(conflict_id).await.map_err(|error| {
    if !matches!(error, myoxus_infrastructure::git_sync::GitSyncStoreError::NotFound) {
      tracing::warn!(%conflict_id, %error, "failed to load Git-Sync file conflict");
    }
    async_graphql::Error::new("Git-Sync file conflict not found")
  })?;
  let profile = store.get_profile(conflict.profile_id).await.map_err(|error| {
    if !matches!(error, myoxus_infrastructure::git_sync::GitSyncStoreError::NotFound) {
      tracing::warn!(profile_id = %conflict.profile_id, %error, "failed to load Git-Sync profile for file conflict");
    }
    async_graphql::Error::new("Git-Sync profile not found")
  })?;
  state
    .permission_service()
    .assert(
      &myoxus_application::permission::WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: profile.workspace_id,
      },
      myoxus_domain::permission::WorkspaceAction::SettingsUpdate,
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;

  let resolution = git_sync::map_resolution_to_domain(input.resolution);
  let policy = resolve_policy_redacted(&state, "resolve_file_conflict").await?;
  let resolution_ctx = crate::git_sync_engine::conflicts::ConflictResolutionContext {
    store: &store,
    profile: &profile,
    resolved_by: snapshot.user.id,
    blob_storage: Some(state.storage().as_ref()),
    config: Some(&state.config),
    policy: Some(&policy),
    locks: Some(state.git_sync_locks()),
    lock_redis: Some(state.lock_redis()),
  };
  Box::pin(crate::git_sync_engine::conflicts::resolve_file_conflict(
    &resolution_ctx,
    &conflict,
    resolution,
  ))
  .await
  .map_err(map_conflict_resolution_error)?;
  myoxus_infrastructure::quota_cache::QuotaCache::with_all_ttls(
    state.redis_port(),
    &state.config.redis.namespace,
    state.config.redis.cache_ttl_quota_seconds,
    state.config.redis.cache_ttl_usage_seconds,
    state.config.redis.cache_ttl_git_status_seconds,
  )
  .invalidate_git_status(profile.workspace_id)
  .await;
  tracing::info!(conflict_id = %conflict_id, resolution = %resolution, "file conflict resolved via GraphQL");
  Ok(true)
}
