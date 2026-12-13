// SPDX-License-Identifier: AGPL-3.0-or-later
//! `git-sync` subcommand — thin router and shared CLI helpers for managing and
//! inspecting Git sync profiles, runs, bootstrap, conflicts, and recovery.

pub mod args;
mod bootstrap;
mod inspect;
mod profiles;
mod recovery;

use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use anyhow::Context;
use myoxus_application::git_sync::{
  GitAuth, GitSyncLifecycleService, GitSyncRepositoryCoordination, GitSyncRepositoryScope,
};
use myoxus_domain::git_sync::{AuthMethod, SyncDirection, TriggerMode};
use myoxus_domain::scheduling::CronMisfirePolicy;
use myoxus_infrastructure::git_sync::{
  Git2Adapter, GitSyncNativeOwnership, PgGitSyncRepositoryCoordination, SqlxGitSyncStore,
};
use uuid::Uuid;

use crate::services::Services;

pub use args::*;
pub(crate) use bootstrap::read_worktree;

/// Dispatch a `git-sync` subcommand.
pub async fn run(cmd: GitSyncCommand, services: &Services, json: bool) -> anyhow::Result<()> {
  match cmd {
    GitSyncCommand::Profiles(args) => inspect::profiles(args, &services.pool, json).await,
    GitSyncCommand::Status(args) => inspect::status(args, &services.pool, json).await,
    GitSyncCommand::Conflicts(args) => inspect::conflicts(args, &services.pool, json).await,
    GitSyncCommand::Create(args) => profiles::create(args, services, json).await,
    GitSyncCommand::Update(args) => profiles::update(args, services, json).await,
    GitSyncCommand::SetCredential(args) => profiles::set_credential(args, services, json).await,
    GitSyncCommand::TokenRotation(args) => profiles::token_rotation(args, services, json).await,
    GitSyncCommand::Test(args) => profiles::test_connection(args, services, json).await,
    GitSyncCommand::Delete(args) => profiles::delete(args, services, json).await,
    GitSyncCommand::Reconcile(args) => recovery::reconcile(args, services, json).await,
    GitSyncCommand::Bootstrap(args) => bootstrap::bootstrap(args, services, json).await,
    GitSyncCommand::Schedule(args) => profiles::schedule(args, services, json).await,
    GitSyncCommand::SchedulePreview(args) => profiles::schedule_preview(args, json),
    GitSyncCommand::Trigger(args) => inspect::trigger(args, services, json).await,
    GitSyncCommand::RepairBindings(args) => recovery::repair_bindings(args, &services.pool, json).await,
    GitSyncCommand::CutoverExcludedBindings(args) => {
      recovery::cutover_excluded_bindings(args, &services.pool, json).await
    }
  }
}

/// Acquire before any profile-specific lease or SQL write. A preview loaded
/// before acquisition is never authority to mutate the repository afterward.
pub(super) async fn acquire_cli_repository_ownership(
  services: &Services,
  store: &SqlxGitSyncStore,
  profile: &myoxus_domain::git_sync::GitSyncProfile,
) -> anyhow::Result<Arc<GitSyncNativeOwnership>> {
  let scope = GitSyncRepositoryScope::new(&profile.repo_url, &profile.branch)?;
  let guard = PgGitSyncRepositoryCoordination::new(services.pool.clone())
    .acquire(&scope)
    .await?;
  let ownership = GitSyncNativeOwnership::new(guard);
  let fresh = store
    .get_profile(profile.id)
    .await
    .context("re-read profile under repository ownership")?;
  if !scope.matches(&fresh.repo_url, &fresh.branch) || fresh.scope_revision != profile.scope_revision {
    anyhow::bail!("Git-Sync profile scope changed before repository ownership was established");
  }
  store
    .assert_profile_scope_unambiguous(&fresh)
    .await
    .context("check current repository scope")?;
  store
    .assert_bound_documents_in_workspace(&fresh)
    .await
    .context("check bound document ownership")?;
  store
    .assert_bound_files_in_workspace(&fresh)
    .await
    .context("check bound file ownership")?;
  ownership.ensure_owned().await?;
  Ok(ownership)
}

pub(super) struct LifecycleContext {
  pub(super) runtime: crate::services::CliGitSyncRuntime,
  pub(super) store: Arc<SqlxGitSyncStore>,
  pub(super) repository: Arc<Git2Adapter>,
  pub(super) service: GitSyncLifecycleService,
}

pub(super) async fn lifecycle_context(services: &Services, source: &'static str) -> anyhow::Result<LifecycleContext> {
  let runtime = services.git_sync_runtime().await?;
  let store = Arc::new(SqlxGitSyncStore::new(services.pool.clone()));
  let repository = Arc::new(
    Git2Adapter::with_config(
      runtime.network_timeout_secs,
      runtime.local_timeout_secs,
      runtime.clone_depth,
    )
    .with_ssh_host_key_policy(services.pool.clone(), runtime.ssh_host_key_policy, source, None)
    .with_https_certificate_policy(
      runtime.https_certificate_policy,
      runtime.lifecycle_policy.allowed_hosts.clone(),
    ),
  );
  let service = GitSyncLifecycleService::new(store.clone(), repository.clone());
  Ok(LifecycleContext {
    runtime,
    store,
    repository,
    service,
  })
}

pub(super) fn parse_uuid(raw: &str, label: &str) -> anyhow::Result<Uuid> {
  raw.parse().map_err(|_| anyhow::anyhow!("Invalid {label} UUID: {raw}"))
}

pub(super) fn parse_direction(raw: &str) -> anyhow::Result<SyncDirection> {
  match raw.trim() {
    "Bidirectional" | "bidirectional" => Ok(SyncDirection::Bidirectional),
    "MyoxusToGit" | "myoxus_to_git" | "PushToGit" | "push_to_git" => Ok(SyncDirection::MyoxusToGit),
    "GitToMyoxus" | "git_to_myoxus" | "PullToMyoxus" | "pull_to_myoxus" => Ok(SyncDirection::GitToMyoxus),
    other => anyhow::bail!("Invalid sync direction '{other}'. Expected Bidirectional, MyoxusToGit, or GitToMyoxus."),
  }
}

pub(super) fn parse_trigger(raw: &str) -> anyhow::Result<TriggerMode> {
  match raw.trim() {
    "Manual" | "manual" => Ok(TriggerMode::Manual),
    "Polling" | "polling" => Ok(TriggerMode::Polling),
    "Webhook" | "webhook" => Ok(TriggerMode::Webhook),
    "Cron" | "cron" => Ok(TriggerMode::Cron),
    "HistoryCapture" | "history-capture" | "history_capture" => Ok(TriggerMode::HistoryCapture),
    other => anyhow::bail!("Invalid trigger mode '{other}'. Expected Manual, Polling, Webhook, or Cron."),
  }
}

pub(super) fn parse_cron_misfire_policy(raw: &str) -> anyhow::Result<CronMisfirePolicy> {
  match raw.trim() {
    "Skip" | "skip" => Ok(CronMisfirePolicy::Skip),
    "RunOnce" | "run-once" | "run_once" => Ok(CronMisfirePolicy::RunOnce),
    other => anyhow::bail!("Invalid Cron misfire policy '{other}'. Expected Skip or RunOnce."),
  }
}

pub(super) fn parse_auth_method(raw: &str) -> anyhow::Result<AuthMethod> {
  match raw.trim() {
    "HttpsToken" | "https_token" => Ok(AuthMethod::HttpsToken),
    "HttpsPassword" | "https_password" => Ok(AuthMethod::HttpsPassword),
    "SshKey" | "ssh_key" => Ok(AuthMethod::SshKey),
    other => anyhow::bail!("Invalid authentication method '{other}'. Expected HttpsToken, HttpsPassword, or SshKey."),
  }
}

/// Parse `--office-sync-mode` CLI flag: `"inherit"` clears the stored override
/// (`Ok(None)`), while explicit mode values (underscore or hyphenated) set an
/// override (`Ok(Some(_))`).
pub(super) fn parse_office_sync_mode_override(
  raw: &str,
) -> anyhow::Result<Option<myoxus_domain::git_sync::OfficeSyncMode>> {
  match raw.trim().to_ascii_lowercase().as_str() {
    "inherit" => Ok(None),
    "convert_documents_only" | "convert-documents-only" => {
      Ok(Some(myoxus_domain::git_sync::OfficeSyncMode::ConvertDocumentsOnly))
    }
    "convert_all" | "convert-all" => Ok(Some(myoxus_domain::git_sync::OfficeSyncMode::ConvertAll)),
    "attachment_page" | "attachment-page" => Ok(Some(myoxus_domain::git_sync::OfficeSyncMode::AttachmentPage)),
    other => anyhow::bail!(
      "Invalid office sync mode '{other}'. Expected inherit, convert_documents_only, convert_all, or attachment_page."
    ),
  }
}

/// Parse `--standalone-file-mode` CLI flag: `"inherit"` clears the stored
/// override (`Ok(None)`), while explicit mode values (underscore or hyphenated)
/// set an override (`Ok(Some(_))`).
pub(super) fn parse_standalone_file_mode_override(
  raw: &str,
) -> anyhow::Result<Option<myoxus_domain::git_sync::StandaloneFileMode>> {
  match raw.trim().to_ascii_lowercase().as_str() {
    "inherit" => Ok(None),
    "attachment_pages" | "attachment-pages" => Ok(Some(myoxus_domain::git_sync::StandaloneFileMode::AttachmentPages)),
    "documents_only" | "documents-only" => Ok(Some(myoxus_domain::git_sync::StandaloneFileMode::DocumentsOnly)),
    "raw_files" | "raw-files" => Ok(Some(myoxus_domain::git_sync::StandaloneFileMode::RawFiles)),
    other => anyhow::bail!(
      "Invalid standalone file mode '{other}'. Expected inherit, attachment_pages, documents_only, or raw_files."
    ),
  }
}

pub(super) fn normalize_cli_root_path(value: &str) -> String {
  let mut value = value.trim().to_string();
  if !value.ends_with('/') {
    value.push('/');
  }
  value
}

pub(super) fn read_required_credential(source: &CredentialSourceArgs) -> anyhow::Result<serde_json::Value> {
  read_credential(source.credential_file.as_deref(), source.credential_stdin)?
    .context("provide exactly one of --credential-file or --credential-stdin")
}

pub(super) fn read_optional_credential(
  source: &OptionalCredentialSourceArgs,
) -> anyhow::Result<Option<serde_json::Value>> {
  read_credential(source.credential_file.as_deref(), source.credential_stdin)
}

/// Read a JSON credential payload from a regular file (enforcing owner-only
/// Unix permissions `0600` and a 1 MiB cap) or from stdin. Never accepts
/// credentials as CLI arguments.
pub(super) fn read_credential(path: Option<&Path>, from_stdin: bool) -> anyhow::Result<Option<serde_json::Value>> {
  const MAX_CREDENTIAL_BYTES: u64 = 1_048_576;
  let mut bytes = Vec::new();
  match (path, from_stdin) {
    (None, false) => return Ok(None),
    (Some(_), true) => anyhow::bail!("credential file and stdin are mutually exclusive"),
    (Some(path), false) => {
      let metadata = std::fs::metadata(path).context("inspect credential file")?;
      if !metadata.is_file() {
        anyhow::bail!("credential path must be a regular file");
      }
      #[cfg(unix)]
      {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
          anyhow::bail!("credential file permissions must not grant group or other access (use mode 0600)");
        }
      }
      std::fs::File::open(path)
        .context("open credential file")?
        .take(MAX_CREDENTIAL_BYTES + 1)
        .read_to_end(&mut bytes)
        .context("read credential file")?;
    }
    (None, true) => {
      std::io::stdin()
        .lock()
        .take(MAX_CREDENTIAL_BYTES + 1)
        .read_to_end(&mut bytes)
        .context("read credential from stdin")?;
    }
  }
  if bytes.len() as u64 > MAX_CREDENTIAL_BYTES {
    anyhow::bail!("credential input exceeds 1 MiB");
  }
  let value: serde_json::Value = serde_json::from_slice(&bytes).context("credential input must be valid JSON")?;
  if !value.is_object() {
    anyhow::bail!("credential input must be a JSON object");
  }
  Ok(Some(value))
}

fn required_credential_field<'a>(value: &'a serde_json::Value, field: &str) -> anyhow::Result<&'a str> {
  value
    .get(field)
    .and_then(serde_json::Value::as_str)
    .filter(|value| !value.trim().is_empty())
    .with_context(|| format!("credential JSON requires non-empty '{field}'"))
}

fn required_credential_identity<'a>(value: &'a serde_json::Value, field: &str) -> anyhow::Result<&'a str> {
  required_credential_field(value, field).map(str::trim)
}

/// Convert a validated credential JSON object into a typed [`GitAuth`] value
/// for `auth_method`.
pub(super) fn build_auth(auth_method: AuthMethod, value: &serde_json::Value) -> anyhow::Result<GitAuth> {
  match auth_method {
    AuthMethod::HttpsToken => Ok(GitAuth::HttpsToken {
      username: value
        .get("username")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("x-access-token")
        .to_string(),
      token: required_credential_field(value, "token")?.to_string(),
    }),
    AuthMethod::HttpsPassword => Ok(GitAuth::HttpsPassword {
      username: required_credential_identity(value, "username")?.to_string(),
      password: required_credential_field(value, "password")?.to_string(),
    }),
    AuthMethod::SshKey => Ok(GitAuth::SshKey {
      private_key: required_credential_field(value, "privateKey")?.as_bytes().to_vec(),
      passphrase: value
        .get("passphrase")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string),
    }),
  }
}

/// Serialize and encrypt a credential JSON object using `crypto.private_key`.
pub(super) fn encrypt_credential(value: &serde_json::Value, key: &str) -> anyhow::Result<Vec<u8>> {
  let plaintext = serde_json::to_vec(value).context("serialize credential input")?;
  myoxus_infrastructure::crypto::encrypt(key, &plaintext).context("encrypt credential")
}

pub(super) fn credential_expires_at(
  value: &serde_json::Value,
) -> anyhow::Result<Option<chrono::DateTime<chrono::Utc>>> {
  value
    .get("expiresAt")
    .and_then(serde_json::Value::as_str)
    .map(|raw| {
      chrono::DateTime::parse_from_rfc3339(raw)
        .map(|date| date.with_timezone(&chrono::Utc))
        .context("credential expiresAt must be RFC 3339")
    })
    .transpose()
}

/// Load and decrypt `profile`'s stored credential from PostgreSQL and build
/// its [`GitAuth`] for direct CLI remote probes/reconciliation.
pub(super) async fn load_stored_auth(
  store: &SqlxGitSyncStore,
  crypto_key: &str,
  profile: &myoxus_domain::git_sync::GitSyncProfile,
) -> anyhow::Result<GitAuth> {
  let credential_id = profile.credential_id.context("Git-Sync profile has no credential")?;
  let encrypted = store
    .get_credential_encrypted_data(credential_id)
    .await
    .context("load encrypted Git-Sync credential")?;
  let plaintext =
    myoxus_infrastructure::crypto::decrypt(crypto_key, &encrypted).context("decrypt Git-Sync credential")?;
  let value: serde_json::Value = serde_json::from_slice(&plaintext).context("decode stored Git-Sync credential")?;
  build_auth(profile.auth_method, &value)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn credential_mapping_preserves_secret_bytes_and_normalizes_identity() {
    let auth = build_auth(
      AuthMethod::HttpsPassword,
      &serde_json::json!({
        "username": "  operator  ",
        "password": " leading-and-trailing ",
      }),
    )
    .unwrap();

    assert!(matches!(
      auth,
      GitAuth::HttpsPassword { username, password }
        if username == "operator" && password == " leading-and-trailing "
    ));
  }

  #[test]
  fn bootstrap_backup_instruction_uses_the_secret_file_cli_contract() {
    let instruction = bootstrap::postgres_backup_instruction();

    assert!(instruction.contains("myoxus-cli --database-url-file /etc/myoxus/database-url backup create"));
    assert!(!instruction.contains("DATABASE_URL"));
    assert!(!instruction.contains("pg_dump"));
  }
}
