// SPDX-License-Identifier: AGPL-3.0-or-later
//! Clap argument and subcommand definitions for `myoxus-cli git-sync`.

use std::path::PathBuf;

use clap::{Args, Subcommand};

/// Subcommands for `git-sync`.
#[derive(Subcommand)]
pub enum GitSyncCommand {
  /// List all git-sync profiles, optionally filtered by workspace.
  Profiles(ProfilesArgs),
  /// Show recent sync runs for a profile.
  Status(StatusArgs),
  /// List open (unresolved) conflicts for a profile.
  Conflicts(ConflictsArgs),
  /// Create a profile after an exact read-only remote branch probe.
  Create(CreateArgs),
  /// Partially update a profile after validating the resulting configuration.
  Update(UpdateArgs),
  /// Rotate the encrypted credential without changing profile identity.
  SetCredential(SetCredentialArgs),
  /// Configure and operate automatic provider token rotation.
  TokenRotation(TokenRotationArgs),
  /// Test an exact repository branch with a supplied credential.
  Test(TestArgs),
  /// Preview or apply profile deletion.
  Delete(DeleteArgs),
  /// Inspect or repair persisted state against a verified remote branch.
  Reconcile(ReconcileArgs),
  /// Rebuild disabled profile state from authoritative Myoxus content.
  Bootstrap(BootstrapArgs),
  /// Show the durable schedule state and next occurrences for a profile.
  Schedule(ScheduleArgs),
  /// Validate a schedule and preview server-calculated UTC occurrences.
  SchedulePreview(SchedulePreviewArgs),
  /// Queue a manual sync run for a profile (creates a durable Pending run; the
  /// server's pending dispatcher publishes it).
  Trigger(TriggerArgs),
  /// Inspect or repair active bindings whose document workspace drifted from their profile.
  RepairBindings(RepairBindingsArgs),
  /// Inspect or execute the content-only (`doc_kind = 'content'`) cutover for bound non-content documents.
  CutoverExcludedBindings(CutoverExcludedBindingsArgs),
}

/// Arguments for `git-sync profiles`.
#[derive(Args)]
pub struct ProfilesArgs {
  /// Filter by workspace UUID; if omitted lists profiles for all workspaces.
  #[arg(long)]
  pub workspace: Option<String>,
}

/// Arguments for `git-sync status`.
#[derive(Args)]
pub struct StatusArgs {
  /// UUID of the git-sync profile to inspect.
  pub profile_id: String,
  /// How many recent runs to show (default: 10).
  #[arg(long, default_value = "10")]
  pub limit: i64,
}

/// Arguments for `git-sync conflicts`.
#[derive(Args)]
pub struct ConflictsArgs {
  /// UUID of the git-sync profile to inspect.
  pub profile_id: String,
  /// Include already-resolved conflicts (default: open only).
  #[arg(long)]
  pub all: bool,
}

/// Arguments for `git-sync trigger`.
#[derive(Args)]
pub struct TriggerArgs {
  /// UUID of the git-sync profile to trigger a sync for.
  pub profile_id: String,
  /// Sync direction: Bidirectional, MyoxusToGit, or GitToMyoxus.
  #[arg(long)]
  pub direction: Option<String>,
  /// Wait until the run reaches a terminal status.
  #[arg(long)]
  pub wait: bool,
  /// Maximum seconds to wait for dispatch or terminal completion.
  #[arg(long, default_value_t = 300)]
  pub timeout: u64,
}

/// Arguments for `git-sync repair-bindings`.
#[derive(Args)]
pub struct RepairBindingsArgs {
  /// UUID of the affected source Git-Sync profile.
  pub profile_id: String,
  /// Repair mode when using --apply: reassign, align-workspace, or detach.
  #[arg(long)]
  pub mode: Option<String>,
  /// Destination Git-Sync profile UUID (required with --mode reassign).
  #[arg(long)]
  pub target_profile: Option<String>,
  /// Limit repair to specific binding UUIDs (repeatable; defaults to all mismatched bindings).
  #[arg(long = "binding-id")]
  pub binding_ids: Vec<String>,
  /// Exact profileUpdatedAt timestamp from a dry-run preview (required with --apply).
  #[arg(long)]
  pub expected_profile_updated_at: Option<String>,
  /// Add file-level scope exclusion(s) on the source profile for repaired paths.
  #[arg(long, default_value_t = false)]
  pub exclude_source_path: bool,
  /// Apply the repair inside a serializable transaction. Omit for dry-run preview.
  #[arg(long, default_value_t = false)]
  pub apply: bool,
}

/// Arguments for `git-sync cutover-excluded-bindings`.
#[derive(Args)]
pub struct CutoverExcludedBindingsArgs {
  /// UUID of the Git-Sync profile to inspect or cut over.
  pub profile_id: String,
  /// Exact profileUpdatedAt timestamp from a dry-run preview (required with --apply).
  #[arg(long)]
  pub expected_profile_updated_at: Option<String>,
  /// Apply the cutover inside a serializable transaction. Omit for dry-run preview.
  #[arg(long, default_value_t = false)]
  pub apply: bool,
}

#[derive(Args)]
pub struct ScheduleArgs {
  pub profile_id: String,
  #[arg(long, default_value_t = 5)]
  pub count: usize,
}

#[derive(Args)]
pub struct SchedulePreviewArgs {
  #[arg(long)]
  pub cron: String,
  #[arg(long)]
  pub cron_timezone: String,
  #[arg(long, default_value_t = 5)]
  pub count: usize,
}

#[derive(Args)]
pub struct CreateArgs {
  #[arg(long)]
  pub workspace: String,
  /// Owner user UUID. Defaults to the workspace's user owner/creator.
  #[arg(long)]
  pub owner: Option<String>,
  #[arg(long)]
  pub repo_url: String,
  #[arg(long)]
  pub branch: Option<String>,
  #[arg(long, default_value = "content/")]
  pub root_path: String,
  #[arg(long, default_value = "Bidirectional")]
  pub direction: String,
  #[arg(long, default_value = "Manual")]
  pub trigger: String,
  #[arg(long)]
  pub polling_interval_secs: Option<i64>,
  #[arg(long)]
  pub cron: Option<String>,
  #[arg(long)]
  pub cron_timezone: Option<String>,
  #[arg(long, default_value = "Skip")]
  pub cron_misfire_policy: String,
  #[arg(long)]
  pub auth_method: String,
  #[command(flatten)]
  pub credential: CredentialSourceArgs,
  #[arg(long)]
  pub max_mirror_storage_mb: Option<i64>,
  /// Optional Office sync mode override: inherit, convert_documents_only, convert_all, or attachment_page.
  #[arg(long)]
  pub office_sync_mode: Option<String>,
  /// Optional standalone file mode override: inherit, attachment_pages, documents_only, or raw_files.
  #[arg(long)]
  pub standalone_file_mode: Option<String>,
}

#[derive(Args)]
pub struct UpdateArgs {
  pub profile_id: String,
  #[arg(long)]
  pub repo_url: Option<String>,
  #[arg(long)]
  pub branch: Option<String>,
  #[arg(long)]
  pub root_path: Option<String>,
  #[arg(long)]
  pub direction: Option<String>,
  #[arg(long)]
  pub trigger: Option<String>,
  #[arg(long, conflicts_with = "clear_polling_interval")]
  pub polling_interval_secs: Option<i64>,
  #[arg(long)]
  pub clear_polling_interval: bool,
  #[arg(long, conflicts_with = "clear_cron")]
  pub cron: Option<String>,
  #[arg(long, conflicts_with = "clear_cron")]
  pub cron_timezone: Option<String>,
  #[arg(long, conflicts_with = "clear_cron")]
  pub cron_misfire_policy: Option<String>,
  #[arg(long)]
  pub clear_cron: bool,
  #[arg(long)]
  pub enabled: Option<bool>,
  #[arg(long, conflicts_with = "clear_max_mirror_storage")]
  pub max_mirror_storage_mb: Option<i64>,
  #[arg(long)]
  pub clear_max_mirror_storage: bool,
  /// Optional Office sync mode override: inherit, convert_documents_only, convert_all, or attachment_page.
  #[arg(long)]
  pub office_sync_mode: Option<String>,
  /// Optional standalone file mode override: inherit, attachment_pages, documents_only, or raw_files.
  #[arg(long)]
  pub standalone_file_mode: Option<String>,
  #[arg(long)]
  pub auth_method: Option<String>,
  #[command(flatten)]
  pub credential: OptionalCredentialSourceArgs,
}

#[derive(Args)]
pub struct SetCredentialArgs {
  pub profile_id: String,
  #[arg(long)]
  pub auth_method: String,
  #[command(flatten)]
  pub credential: CredentialSourceArgs,
}

#[derive(Args)]
pub struct TokenRotationArgs {
  #[command(subcommand)]
  pub command: TokenRotationCommand,
}

#[derive(Subcommand)]
pub enum TokenRotationCommand {
  /// Configure the provider and lifecycle intervals for one profile.
  Configure(TokenRotationConfigureArgs),
  /// Show the durable scrubbed rotation state for one profile.
  Status(TokenRotationProfileArgs),
  /// Execute one due-check-bypassing rotation through the shared service.
  RunNow(TokenRotationProfileArgs),
}

#[derive(Args)]
pub struct TokenRotationConfigureArgs {
  pub profile_id: String,
  #[arg(long)]
  pub provider: String,
  #[arg(long, action = clap::ArgAction::Set, required = true)]
  pub enabled: bool,
  #[arg(long)]
  pub renew_before_days: u16,
  #[arg(long)]
  pub requested_lifetime_days: u16,
}

#[derive(Args)]
pub struct TokenRotationProfileArgs {
  pub profile_id: String,
}

#[derive(Args)]
pub struct TestArgs {
  #[arg(long)]
  pub repo_url: String,
  #[arg(long)]
  pub branch: Option<String>,
  #[arg(long)]
  pub auth_method: String,
  #[command(flatten)]
  pub credential: CredentialSourceArgs,
}

#[derive(Args)]
pub struct DeleteArgs {
  pub profile_id: String,
  /// Explicitly preview the cascade impact. This is also the default.
  #[arg(long, conflicts_with = "apply")]
  pub dry_run: bool,
  /// Apply the deletion after reviewing a dry-run.
  #[arg(long)]
  pub apply: bool,
}

#[derive(Args)]
pub struct BootstrapArgs {
  /// Disabled Git-Sync profile UUID.
  pub profile_id: String,
  /// Apply the reviewed plan. Without this flag the command is read-only.
  #[arg(long)]
  pub apply: bool,
  /// Authenticated branch OID reviewed during dry-run. Required with --apply.
  #[arg(long, requires = "apply", conflicts_with = "resume")]
  pub expected_remote_oid: Option<String>,
  /// Resume a durable attempt. Without --apply this only reports its state.
  #[arg(long, conflicts_with = "expected_remote_oid")]
  pub resume: Option<String>,
}

#[derive(Args)]
pub struct ReconcileArgs {
  pub profile_id: String,
  /// Apply the reported database-only repairs. The remote is never written.
  #[arg(long)]
  pub apply: bool,
  /// Remote branch OID copied from the reviewed dry-run report.
  #[arg(long, requires = "apply")]
  pub expected_remote_oid: Option<String>,
}

#[derive(Args)]
pub struct CredentialSourceArgs {
  /// Read credential JSON from a mode-0600 regular file.
  #[arg(long, value_name = "PATH", conflicts_with = "credential_stdin")]
  pub credential_file: Option<PathBuf>,
  /// Read credential JSON from standard input.
  #[arg(long, conflicts_with = "credential_file")]
  pub credential_stdin: bool,
}

#[derive(Args, Default)]
pub struct OptionalCredentialSourceArgs {
  #[arg(long, value_name = "PATH", conflicts_with = "credential_stdin")]
  pub credential_file: Option<PathBuf>,
  #[arg(long, conflicts_with = "credential_file")]
  pub credential_stdin: bool,
}
