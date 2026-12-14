// SPDX-License-Identifier: AGPL-3.0-or-later
//! Git-Sync profile CRUD, credential management, token rotation, and schedule commands.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use myoxus_application::git_sync::{
  CreateGitSyncProfile, EncryptedGitCredential, GitSyncLifecycleError, GitSyncProfilePatch,
  GitTokenRotationConfiguration, GitTokenRotationProviderKind, GitTokenRotationService, GitTokenRotationStatus,
  UpdateGitSyncProfile,
};
use myoxus_application::scheduling::cron::CronSchedule;
use myoxus_infrastructure::git_sync::{GitLabTokenRotationAdapter, GitSyncTokenCredentialCodec, SqlxGitSyncStore};
use uuid::Uuid;

use crate::output::{print_json, print_output, print_table};
use crate::services::Services;

use super::args::{
  CreateArgs, DeleteArgs, ScheduleArgs, SchedulePreviewArgs, SetCredentialArgs, TestArgs, TokenRotationArgs,
  TokenRotationCommand, UpdateArgs,
};
use super::inspect::{
  ConnectionRow, DeleteImpactRow, LifecycleProfileRow, ScheduleOccurrenceRow, ScheduleStatusRow, TokenRotationRow,
};
use super::{
  build_auth, credential_expires_at, encrypt_credential, lifecycle_context, load_stored_auth, normalize_cli_root_path,
  parse_auth_method, parse_cron_misfire_policy, parse_direction, parse_office_sync_mode_override,
  parse_standalone_file_mode_override, parse_trigger, parse_uuid, read_optional_credential, read_required_credential,
};

pub(super) async fn create(args: CreateArgs, services: &Services, json: bool) -> anyhow::Result<()> {
  let workspace_id = parse_uuid(&args.workspace, "workspace")?;
  let owner_id = match args.owner {
    Some(owner) => parse_uuid(&owner, "owner")?,
    None => sqlx::query_scalar::<_, Option<Uuid>>(
      "SELECT COALESCE(owner_user_id, created_by_user_id) FROM workspaces WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(workspace_id)
    .fetch_optional(&services.pool)
    .await
    .context("load workspace owner")?
    .flatten()
    .context("workspace has no user owner; provide --owner")?,
  };
  let direction = parse_direction(&args.direction)?;
  let trigger_mode = parse_trigger(&args.trigger)?;
  let auth_method = parse_auth_method(&args.auth_method)?;
  let credential_json = read_required_credential(&args.credential)?;
  let remote_auth = build_auth(auth_method, &credential_json)?;
  let context = lifecycle_context(services, "cli_profile_create").await?;
  let encrypted = encrypt_credential(&credential_json, &context.runtime.crypto_private_key)?;
  let branch = args.branch.unwrap_or_else(|| context.runtime.default_branch.clone());
  let office_sync_mode = args
    .office_sync_mode
    .as_deref()
    .map(parse_office_sync_mode_override)
    .transpose()?
    .flatten();
  let standalone_file_mode = args
    .standalone_file_mode
    .as_deref()
    .map(parse_standalone_file_mode_override)
    .transpose()?
    .flatten();
  let created = context
    .service
    .create(
      &context.runtime.lifecycle_policy,
      CreateGitSyncProfile {
        workspace_id,
        owner_id,
        repo_url: args.repo_url.trim().to_string(),
        branch,
        root_path: normalize_cli_root_path(&args.root_path),
        sync_direction: direction,
        trigger_mode,
        polling_interval_secs: args.polling_interval_secs,
        cron_expression: args.cron,
        cron_timezone: args.cron_timezone,
        cron_misfire_policy: Some(parse_cron_misfire_policy(&args.cron_misfire_policy)?),
        auth_method,
        enabled: true,
        max_mirror_storage_mb: args.max_mirror_storage_mb,
        office_sync_mode,
        standalone_file_mode,
        credential: EncryptedGitCredential {
          label: "default".to_string(),
          ciphertext: encrypted,
          expires_at: credential_expires_at(&credential_json)?,
        },
        remote_auth,
      },
    )
    .await
    .map_err(lifecycle_error)?;
  print_output(&[lifecycle_profile_row(created, &context.runtime)], json);
  Ok(())
}

pub(super) async fn update(args: UpdateArgs, services: &Services, json: bool) -> anyhow::Result<()> {
  let profile_id = parse_uuid(&args.profile_id, "profile")?;
  let context = lifecycle_context(services, "cli_profile_update").await?;
  let current = context
    .store
    .get_profile(profile_id)
    .await
    .context("load Git-Sync profile")?;
  let credential_json = read_optional_credential(&args.credential)?;
  let selected_auth_method = args
    .auth_method
    .as_deref()
    .map(parse_auth_method)
    .transpose()?
    .unwrap_or(current.auth_method);
  let (remote_auth, credential) = match credential_json {
    Some(value) => {
      let auth = build_auth(selected_auth_method, &value)?;
      let encrypted = encrypt_credential(&value, &context.runtime.crypto_private_key)?;
      let expires_at = credential_expires_at(&value)?;
      (
        auth,
        Some(EncryptedGitCredential {
          label: "default".to_string(),
          ciphertext: encrypted,
          expires_at,
        }),
      )
    }
    None => (
      load_stored_auth(context.store.as_ref(), &context.runtime.crypto_private_key, &current).await?,
      None,
    ),
  };
  let polling_interval_secs = if args.clear_polling_interval {
    Some(None)
  } else {
    args.polling_interval_secs.map(Some)
  };
  let max_mirror_storage_mb = if args.clear_max_mirror_storage {
    Some(None)
  } else {
    args.max_mirror_storage_mb.map(Some)
  };
  let cron_expression = if args.clear_cron {
    Some(None)
  } else {
    args.cron.map(Some)
  };
  let cron_timezone = if args.clear_cron {
    Some(None)
  } else {
    args.cron_timezone.map(Some)
  };
  let cron_misfire_policy = if args.clear_cron {
    Some(None)
  } else {
    args
      .cron_misfire_policy
      .as_deref()
      .map(parse_cron_misfire_policy)
      .transpose()?
      .map(Some)
  };
  let office_sync_mode = args
    .office_sync_mode
    .as_deref()
    .map(parse_office_sync_mode_override)
    .transpose()?;
  let standalone_file_mode = args
    .standalone_file_mode
    .as_deref()
    .map(parse_standalone_file_mode_override)
    .transpose()?;
  let updated = context
    .service
    .update(
      &context.runtime.lifecycle_policy,
      UpdateGitSyncProfile {
        profile_id,
        patch: GitSyncProfilePatch {
          repo_url: args.repo_url.map(|value| value.trim().to_string()),
          branch: args.branch.map(|value| value.trim().to_string()),
          root_path: args.root_path.map(|value| normalize_cli_root_path(&value)),
          sync_direction: args.direction.as_deref().map(parse_direction).transpose()?,
          trigger_mode: args.trigger.as_deref().map(parse_trigger).transpose()?,
          polling_interval_secs,
          cron_expression,
          cron_timezone,
          cron_misfire_policy,
          auth_method: args.auth_method.as_ref().map(|_| selected_auth_method),
          enabled: args.enabled,
          max_mirror_storage_mb,
          office_sync_mode,
          standalone_file_mode,
        },
        credential,
        remote_auth,
      },
    )
    .await
    .map_err(lifecycle_error)?;
  print_output(&[lifecycle_profile_row(updated, &context.runtime)], json);
  Ok(())
}

pub(super) async fn set_credential(args: SetCredentialArgs, services: &Services, json: bool) -> anyhow::Result<()> {
  let profile_id = parse_uuid(&args.profile_id, "profile")?;
  let auth_method = parse_auth_method(&args.auth_method)?;
  let value = read_required_credential(&args.credential)?;
  let remote_auth = build_auth(auth_method, &value)?;
  let context = lifecycle_context(services, "cli_credential_rotation").await?;
  let encrypted = encrypt_credential(&value, &context.runtime.crypto_private_key)?;
  let updated = context
    .service
    .update(
      &context.runtime.lifecycle_policy,
      UpdateGitSyncProfile {
        profile_id,
        patch: GitSyncProfilePatch {
          auth_method: Some(auth_method),
          ..GitSyncProfilePatch::default()
        },
        credential: Some(EncryptedGitCredential {
          label: "default".to_string(),
          ciphertext: encrypted,
          expires_at: credential_expires_at(&value)?,
        }),
        remote_auth,
      },
    )
    .await
    .map_err(lifecycle_error)?;
  print_output(&[lifecycle_profile_row(updated, &context.runtime)], json);
  Ok(())
}

pub(super) async fn token_rotation(args: TokenRotationArgs, services: &Services, json: bool) -> anyhow::Result<()> {
  let service = token_rotation_service(services).await?;
  let status = match args.command {
    TokenRotationCommand::Configure(args) => {
      let profile_id = parse_uuid(&args.profile_id, "profile")?;
      let provider = parse_token_rotation_provider(&args.provider)?;
      service
        .configure(
          profile_id,
          GitTokenRotationConfiguration {
            provider,
            enabled: args.enabled,
            renew_before_days: args.renew_before_days,
            requested_lifetime_days: args.requested_lifetime_days,
          },
        )
        .await?
    }
    TokenRotationCommand::Status(args) => {
      let profile_id = parse_uuid(&args.profile_id, "profile")?;
      service
        .status(profile_id)
        .await?
        .with_context(|| format!("token rotation is not configured for profile {profile_id}"))?
    }
    TokenRotationCommand::RunNow(args) => {
      let profile_id = parse_uuid(&args.profile_id, "profile")?;
      service
        .rotate(profile_id, chrono::Utc::now(), true)
        .await?
        .with_context(|| {
          format!(
            "token rotation is not eligible (not configured, disabled, already attempted today, or requires manual intervention) for profile {profile_id}"
          )
        })?
    }
  };
  print_output(&[token_rotation_row(status)], json);
  Ok(())
}

async fn token_rotation_service(services: &Services) -> anyhow::Result<GitTokenRotationService> {
  let runtime = services.git_sync_runtime().await?;
  let adapter = GitLabTokenRotationAdapter::new(
    Duration::from_secs(runtime.network_timeout_secs),
    runtime.https_ca_bundle.as_ref(),
  )?;
  Ok(GitTokenRotationService::new(
    Arc::new(SqlxGitSyncStore::new(services.pool.clone())),
    Arc::new(GitSyncTokenCredentialCodec::new(runtime.crypto_private_key)),
    vec![Arc::new(adapter)],
  ))
}

fn parse_token_rotation_provider(raw: &str) -> anyhow::Result<GitTokenRotationProviderKind> {
  match raw.trim() {
    "GitLab" | "gitlab" => Ok(GitTokenRotationProviderKind::GitLab),
    other => anyhow::bail!("Invalid token rotation provider '{other}'. Expected GitLab."),
  }
}

fn token_rotation_row(status: GitTokenRotationStatus) -> TokenRotationRow {
  TokenRotationRow {
    profile_id: status.profile_id.to_string(),
    provider: status.provider.to_string(),
    enabled: status.enabled,
    state: status.state.to_string(),
    renew_before_days: status.renew_before_days,
    requested_lifetime_days: status.requested_lifetime_days,
    current_credential_expires_at: status
      .current_credential_expires_at
      .map(|value| value.to_rfc3339())
      .unwrap_or_else(|| "-".into()),
    latest_attempt_id: status
      .latest_attempt_id
      .map(|value| value.to_string())
      .unwrap_or_else(|| "-".into()),
    last_attempt_at: status
      .last_attempt_at
      .map(|value| value.to_rfc3339())
      .unwrap_or_else(|| "-".into()),
    last_success_at: status
      .last_success_at
      .map(|value| value.to_rfc3339())
      .unwrap_or_else(|| "-".into()),
    diagnosis: status.diagnosis.unwrap_or_else(|| "-".into()),
  }
}

pub(super) async fn test_connection(args: TestArgs, services: &Services, json: bool) -> anyhow::Result<()> {
  let auth_method = parse_auth_method(&args.auth_method)?;
  let credential = read_required_credential(&args.credential)?;
  let auth = build_auth(auth_method, &credential)?;
  let context = lifecycle_context(services, "cli_connection_test").await?;
  let branch = args.branch.unwrap_or_else(|| context.runtime.default_branch.clone());
  let probe = context
    .service
    .test_connection(
      &context.runtime.lifecycle_policy,
      &args.repo_url,
      &branch,
      auth_method,
      &auth,
    )
    .await
    .map_err(lifecycle_error)?;
  print_output(
    &[ConnectionRow {
      class: "Success".to_string(),
      repository: args.repo_url,
      branch,
      remote_oid: probe.observed_remote_oid.unwrap_or_default(),
    }],
    json,
  );
  Ok(())
}

pub(super) async fn delete(args: DeleteArgs, services: &Services, json: bool) -> anyhow::Result<()> {
  let profile_id = parse_uuid(&args.profile_id, "profile")?;
  let context = lifecycle_context(services, "cli_profile_delete").await?;
  let applied = args.apply;
  let impact = if applied {
    context.service.delete(profile_id).await
  } else {
    let _explicit_dry_run = args.dry_run;
    context.service.delete_impact(profile_id).await
  }
  .map_err(lifecycle_error)?;
  print_output(
    &[DeleteImpactRow {
      profile_id: impact.profile_id.to_string(),
      applied,
      runs: impact.runs,
      document_bindings: impact.document_bindings,
      file_bindings: impact.file_bindings,
      open_conflicts: impact.open_conflicts,
      credentials: impact.credentials,
    }],
    json,
  );
  Ok(())
}

pub(super) async fn schedule(args: ScheduleArgs, services: &Services, json: bool) -> anyhow::Result<()> {
  let profile_id = parse_uuid(&args.profile_id, "profile")?;
  let profile = SqlxGitSyncStore::new(services.pool.clone())
    .get_profile(profile_id)
    .await
    .context("load Git-Sync profile")?;
  let expression = profile
    .cron_expression
    .as_deref()
    .context("profile is not configured with a Cron expression")?;
  let timezone = profile
    .cron_timezone
    .as_deref()
    .context("profile is not configured with a Cron timezone")?;
  let cron_schedule = CronSchedule::parse(expression, timezone)?;
  let count = validated_preview_count(args.count)?;
  let first = profile.cron_next_scheduled_at.unwrap_or_else(chrono::Utc::now);
  let rows = occurrence_rows(cron_schedule.occurrences_after(first - chrono::Duration::nanoseconds(1), count)?);
  let output = vec![ScheduleStatusRow {
    profile_id: profile.id.to_string(),
    cron_expression: expression.to_string(),
    cron_timezone: timezone.to_string(),
    misfire_policy: profile
      .cron_misfire_policy
      .map(|value| value.to_string())
      .context("Cron profile has no misfire policy")?,
    next_scheduled_at: profile
      .cron_next_scheduled_at
      .map(|value| value.to_rfc3339())
      .unwrap_or_else(|| "-".into()),
    pending_misfire_scheduled_for: profile
      .cron_pending_misfire_scheduled_for
      .map(|value| value.to_rfc3339())
      .unwrap_or_else(|| "-".into()),
    preview_utc: rows
      .iter()
      .map(|value| value.scheduled_at_utc.as_str())
      .collect::<Vec<_>>()
      .join(", "),
  }];
  if json {
    print_json(&output);
  } else {
    print_table(&output);
  }
  Ok(())
}

pub(super) fn schedule_preview(args: SchedulePreviewArgs, json: bool) -> anyhow::Result<()> {
  let schedule = CronSchedule::parse(&args.cron, &args.cron_timezone)?;
  let rows = occurrence_rows(schedule.occurrences_after(chrono::Utc::now(), validated_preview_count(args.count)?)?);
  if json {
    print_json(&rows);
  } else {
    print_table(&rows);
  }
  Ok(())
}

fn occurrence_rows(values: Vec<myoxus_application::scheduling::cron::CronOccurrence>) -> Vec<ScheduleOccurrenceRow> {
  values
    .into_iter()
    .map(|value| ScheduleOccurrenceRow {
      scheduled_at_utc: value.scheduled_at_utc.to_rfc3339(),
      local_date_time: value.local_date_time,
      utc_offset_seconds: value.utc_offset_seconds,
    })
    .collect()
}

fn validated_preview_count(count: usize) -> anyhow::Result<usize> {
  if (1..=100).contains(&count) {
    Ok(count)
  } else {
    anyhow::bail!("count must be between 1 and 100")
  }
}

fn lifecycle_profile_row(
  profile: myoxus_domain::git_sync::GitSyncProfile,
  runtime: &crate::services::CliGitSyncRuntime,
) -> LifecycleProfileRow {
  let effective_office = runtime.effective_office_sync_mode(profile.office_sync_mode);
  let effective_standalone = runtime.effective_standalone_file_mode(profile.standalone_file_mode);
  LifecycleProfileRow {
    id: profile.id.to_string(),
    workspace_id: profile.workspace_id.to_string(),
    repo_url: profile.repo_url,
    branch: profile.branch,
    root_path: profile.root_path,
    direction: profile.sync_direction.to_string(),
    trigger: profile.trigger_mode.to_string(),
    enabled: profile.enabled,
    office_sync_mode: profile
      .office_sync_mode
      .map(|value| value.as_str().to_string())
      .unwrap_or_else(|| "inherit".into()),
    effective_office_sync_mode: effective_office.as_str().to_string(),
    standalone_file_mode: profile
      .standalone_file_mode
      .map(|value| value.as_str().to_string())
      .unwrap_or_else(|| "inherit".into()),
    effective_standalone_file_mode: effective_standalone.as_str().to_string(),
    cron_expression: profile.cron_expression.unwrap_or_else(|| "-".into()),
    cron_timezone: profile.cron_timezone.unwrap_or_else(|| "-".into()),
    cron_misfire_policy: profile
      .cron_misfire_policy
      .map(|value| value.to_string())
      .unwrap_or_else(|| "-".into()),
    next_scheduled_at: profile
      .cron_next_scheduled_at
      .map(|value| value.to_rfc3339())
      .unwrap_or_else(|| "-".into()),
    pending_misfire_scheduled_for: profile
      .cron_pending_misfire_scheduled_for
      .map(|value| value.to_rfc3339())
      .unwrap_or_else(|| "-".into()),
  }
}

fn lifecycle_error(error: GitSyncLifecycleError) -> anyhow::Error {
  anyhow::anyhow!(error.to_string())
}

#[cfg(test)]
mod tests {
  use super::*;
  use chrono::Utc;
  use myoxus_application::git_sync::{GitSyncLifecyclePolicy, HttpsCertificatePolicy, SshHostKeyPolicy};
  use myoxus_domain::git_sync::{
    AuthMethod, GitSyncProfile, OfficeSyncMode, StandaloneFileMode, SyncDirection, TriggerMode,
  };

  fn sample_profile(
    office_sync_mode: Option<OfficeSyncMode>,
    standalone_file_mode: Option<StandaloneFileMode>,
  ) -> GitSyncProfile {
    let now = Utc::now();
    GitSyncProfile {
      id: Uuid::new_v4(),
      workspace_id: Uuid::new_v4(),
      owner_id: Uuid::new_v4(),
      repo_url: "https://git.example.test/team/docs.git".to_string(),
      branch: "main".to_string(),
      root_path: "content/".to_string(),
      manifest_path: myoxus_application::git_sync::export::GIT_SYNC_MANIFEST_PATH.to_string(),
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

  fn sample_runtime(allow_override: bool) -> crate::services::CliGitSyncRuntime {
    crate::services::CliGitSyncRuntime {
      lifecycle_policy: GitSyncLifecyclePolicy {
        enabled: true,
        allowed_directions: std::collections::HashSet::from([SyncDirection::Bidirectional]),
        allowed_auth_methods: std::collections::HashSet::from([AuthMethod::HttpsToken]),
        allowed_hosts: std::collections::HashSet::new(),
        auto_sync_allowed: true,
        webhook_allowed: false,
        allow_workspace_file_handling_override: allow_override,
      },
      default_branch: "main".to_string(),
      default_office_sync_mode: OfficeSyncMode::ConvertAll,
      default_standalone_file_mode: StandaloneFileMode::DocumentsOnly,
      ssh_host_key_policy: SshHostKeyPolicy::AcceptNew,
      https_certificate_policy: HttpsCertificatePolicy::Strict,
      network_timeout_secs: 60,
      local_timeout_secs: 30,
      clone_depth: 1,
      crypto_private_key: "test-key".to_string(),
      https_ca_bundle: None,
    }
  }

  #[test]
  fn lifecycle_profile_row_resolves_inherited_unlocked_and_locked_modes() {
    let inherited = lifecycle_profile_row(sample_profile(None, None), &sample_runtime(true));
    assert_eq!(inherited.office_sync_mode, "inherit");
    assert_eq!(inherited.effective_office_sync_mode, "convert_all");
    assert_eq!(inherited.standalone_file_mode, "inherit");
    assert_eq!(inherited.effective_standalone_file_mode, "documents_only");

    let unlocked = lifecycle_profile_row(
      sample_profile(Some(OfficeSyncMode::AttachmentPage), Some(StandaloneFileMode::RawFiles)),
      &sample_runtime(true),
    );
    assert_eq!(unlocked.office_sync_mode, "attachment_page");
    assert_eq!(unlocked.effective_office_sync_mode, "attachment_page");
    assert_eq!(unlocked.standalone_file_mode, "raw_files");
    assert_eq!(unlocked.effective_standalone_file_mode, "raw_files");

    let locked = lifecycle_profile_row(
      sample_profile(Some(OfficeSyncMode::AttachmentPage), Some(StandaloneFileMode::RawFiles)),
      &sample_runtime(false),
    );
    assert_eq!(locked.office_sync_mode, "attachment_page");
    assert_eq!(locked.effective_office_sync_mode, "convert_all");
    assert_eq!(locked.standalone_file_mode, "raw_files");
    assert_eq!(locked.effective_standalone_file_mode, "documents_only");
  }
}
