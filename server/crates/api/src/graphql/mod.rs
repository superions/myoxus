//! async-graphql schema definition for the Myoxus API.
//!
//! Declares [`ApiSchema`] (the root async-graphql [`Schema`] type), the
//! [`ApiQueryRoot`] and [`ApiMutationRoot`] resolver roots composed via
//! `#[derive(async_graphql::MergedObject)]`, and shared root GraphQL
//! object/input/enum types used in the public API surface. Sub-modules handle
//! auth/user/workspace/document/calendar resolvers ([`auth`]), admin resolvers
//! ([`admin`]), organization resolvers ([`organization`]), and shared utilities
//! ([`utils`]).

pub mod admin;
pub mod admin_config;
pub(crate) mod admin_dashboard;
pub mod api_key;
pub mod audit_types;
pub mod auth;
pub mod branding;
pub(crate) mod config;
pub(crate) mod copilot_context;
pub(crate) mod copilot_helpers;
pub mod dashboard_types;
pub(crate) mod doc_compat;
pub mod document_audit;
pub mod document_metadata;
pub mod document_metadata_policy;
pub mod document_version;
pub(crate) mod embedding;
pub mod error_types;
pub mod git_sync;
pub(crate) mod git_sync_helpers;
pub(crate) mod logging_helpers;
pub mod logging_types;
pub mod organization;
pub mod organization_lifecycle;
pub mod pdf_export;
pub mod pdf_font;
pub mod pdf_icc;
pub mod pdf_template_admin;
pub mod pdf_workspace;
pub mod template_registry;
pub mod template_slot_overrides;
mod transcription;
pub(crate) mod user_features;
pub mod utils;
pub mod workspace_types;

// Re-export moved types so existing `use crate::graphql::FooType` paths keep working.
pub use admin_dashboard::*;
pub use copilot_context::*;
use copilot_helpers::{create_copilot_system_job, fetch_transcription_job_for_owner, persist_workspace_file_removal};
pub use dashboard_types::*;
pub use doc_compat::*;
pub use embedding::*;
pub use logging_helpers::*;
pub use logging_types::*;
pub use user_features::*;
pub use workspace_types::*;

use async_graphql::{Context, EmptySubscription, ID, MergedObject, Result, Schema, Upload};
use chrono::{DateTime, Utc};
use serde_json::json;
use std::sync::Arc;

pub type ApiSchema = Schema<ApiQueryRoot, ApiMutationRoot, EmptySubscription>;

/// One authentication method in the server-owned setup diagnosis.
#[derive(async_graphql::SimpleObject, Clone)]
pub struct AuthMethodCapabilityType {
  pub method: String,
  pub supported: bool,
  pub usable: bool,
  pub reason_code: Option<String>,
}

/// Locale-neutral operational finding. Clients own visible translations.
#[derive(async_graphql::SimpleObject, Clone)]
pub struct ServerSetupFindingType {
  pub code: String,
  pub severity: String,
}

/// Persisted wizard completion and current operational readiness.
#[derive(async_graphql::SimpleObject, Clone)]
pub struct ServerSetupStatusType {
  pub setup_completed: bool,
  pub operational_ready: bool,
  pub bootstrap_available: bool,
  pub auth_methods: Vec<AuthMethodCapabilityType>,
  pub findings: Vec<ServerSetupFindingType>,
  /// Compatibility alias for clients predating setup/readiness separation.
  #[graphql(deprecation = "use setupCompleted")]
  pub is_configured: bool,
  /// Compatibility code projection; new clients should consume findings.
  #[graphql(deprecation = "use findings")]
  pub missing_critical: Vec<String>,
  /// Compatibility code projection; new clients should consume findings.
  #[graphql(deprecation = "use findings")]
  pub warnings: Vec<String>,
}

// Top-level GraphQL Query root composed from domain roots via `MergedObject`.
// `MergedObject` wraps fields right-to-left (index 0 is deepest in the nested
// future chain), so place the lightest domain roots first and the heaviest
// async roots (`auth`, `Core*`) last to minimize Send-check recursion depth.
#[derive(MergedObject)]
pub struct ApiQueryRoot(
  api_key::ApiKeyQueryRoot,
  branding::PersonalWorkspaceThemeQueryRoot,
  organization::OrganizationManagerQueryRoot,
  document_version::DocumentVersionQueryRoot,
  document_metadata_policy::DocumentMetadataPolicyQueryRoot,
  document_metadata::DocumentMetadataQueryRoot,
  pdf_workspace::PdfWorkspaceQueryRoot,
  auth::QueryRoot,
  CoreQueryRoot,
);

impl Default for ApiQueryRoot {
  fn default() -> Self {
    Self(
      api_key::ApiKeyQueryRoot,
      branding::PersonalWorkspaceThemeQueryRoot,
      organization::OrganizationManagerQueryRoot,
      document_version::DocumentVersionQueryRoot,
      document_metadata_policy::DocumentMetadataPolicyQueryRoot,
      document_metadata::DocumentMetadataQueryRoot,
      pdf_workspace::PdfWorkspaceQueryRoot,
      auth::QueryRoot,
      CoreQueryRoot,
    )
  }
}

/// Root query resolvers owned directly by `graphql/mod.rs` (admin/api-key
/// mounts, Git-Sync, embedding, WordDocument info, and non-admin PDF queries).
#[derive(Default)]
struct CoreQueryRoot;

#[async_graphql::Object]
impl CoreQueryRoot {
  #[graphql(name = "gitSyncSchedulePreview")]
  async fn git_sync_schedule_preview(
    &self,
    ctx: &Context<'_>,
    cron: String,
    #[graphql(name = "cronTimezone")] cron_timezone: String,
    count: Option<i32>,
  ) -> Result<Vec<git_sync::GitSyncScheduleOccurrenceType>> {
    git_sync_helpers::git_sync_schedule_preview(ctx, cron, cron_timezone, count).await
  }

  #[graphql(name = "gitSyncTimezones")]
  async fn git_sync_timezones(&self, ctx: &Context<'_>) -> Result<Vec<String>> {
    let _ = crate::graphql::utils::require_session(ctx).await?;
    Ok(myoxus_domain::timezone::IanaZone::names().map(str::to_owned).collect())
  }

  /// Read authoritative metadata and protection state for a native `WordDocument`.
  async fn word_doc_info(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    doc_id: ID,
  ) -> Result<auth::word_doc::WordDocInfoType> {
    auth::word_doc::word_doc_info(ctx, workspace_id, doc_id).await
  }

  /// MCP API key management queries.
  async fn api_keys(&self) -> api_key::ApiKeyQueryRoot {
    api_key::ApiKeyQueryRoot
  }

  /// Caller-scoped: organisation units in which the current session user is
  /// a member (any role). Used by manager-scope UIs in web/admin frontends.
  async fn my_organization_units(&self, ctx: &Context<'_>) -> Result<Vec<organization::OrganizationUnitTypeOutput>> {
    organization::OrganizationQueryRoot.my_organization_units(ctx).await
  }

  /// Return structured error metadata for a given error name (introspection/documentation).
  async fn error(&self, name: error_types::ErrorNames) -> error_types::ErrorDataUnion {
    error_types::resolve_error(name)
  }

  /// Check server setup status for admin setup wizard (P91-CFG-C-01).
  /// Reports whether critical configuration is complete.
  /// Accessible by any authenticated user (for setup wizard redirect logic).
  async fn server_setup_status(&self, ctx: &Context<'_>) -> Result<ServerSetupStatusType> {
    admin_dashboard::server_setup_status(ctx).await
  }

  async fn admin(&self) -> admin::AdminRoot {
    admin::AdminRoot::default()
  }

  async fn apply_doc_updates(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    doc_id: String,
    op: String,
    updates: String,
  ) -> Result<String> {
    apply_doc_updates_impl(ctx, workspace_id, doc_id, op, updates).await
  }

  async fn query_workspace_embedding_status(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
  ) -> Result<ContextWorkspaceEmbeddingStatusType> {
    embedding::query_workspace_embedding_status(ctx, workspace_id).await
  }

  /// Admin-only: disk usage for the git sync mirror repository directory.
  async fn git_sync_storage_usage(&self, ctx: &Context<'_>) -> Result<GitSyncStorageUsageType> {
    git_sync_helpers::git_sync_storage_usage(ctx).await
  }

  /// Admin-only: list persisted SSH host-key pins used by Git-Sync.
  #[tracing::instrument(skip(self, ctx))]
  #[graphql(name = "gitSyncSshHostKeys")]
  async fn git_sync_ssh_host_keys(&self, ctx: &Context<'_>) -> Result<Vec<git_sync::GitSyncSshHostKeyType>> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    ensure_admin(ctx, state).await?;
    let Some(pool) = state.metrics_pool() else {
      return Err(async_graphql::Error::new("database not available"));
    };
    let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool);
    let keys = store
      .list_ssh_host_keys()
      .await
      .map_err(|e| async_graphql::Error::new(format!("failed to list SSH host keys: {e}")))?;
    Ok(keys.into_iter().map(git_sync::map_ssh_host_key).collect())
  }

  /// Poll the status of a PDF export job.
  async fn pdf_export_job(&self, ctx: &Context<'_>, job_id: String) -> Result<pdf_export::PdfExportJobType> {
    pdf_export::PdfExportQueryRoot.pdf_export_job(ctx, job_id).await
  }

  /// List recent PDF export jobs for a document. Workspace-read protected.
  async fn document_pdf_export_history(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    doc_id: String,
    limit: Option<i32>,
  ) -> Result<Vec<pdf_export::PdfExportHistoryEntryType>> {
    pdf_export::PdfExportQueryRoot
      .document_pdf_export_history(ctx, workspace_id, doc_id, limit)
      .await
  }

  /// Render a template preview PDF with representative document content.
  ///
  /// Admins call this without `workspaceId`; workspace clients must pass
  /// `workspaceId`, which restricts access to templates assigned to that
  /// workspace.
  async fn pdf_template_preview_pdf(
    &self,
    ctx: &Context<'_>,
    template_id: String,
    locale: Option<String>,
    workspace_id: Option<String>,
  ) -> Result<String> {
    pdf_export::PdfExportQueryRoot
      .pdf_template_preview_pdf(ctx, template_id, locale, workspace_id)
      .await
  }
}

// Top-level GraphQL Mutation root composed from domain roots via `MergedObject`.
#[derive(MergedObject)]
pub struct ApiMutationRoot(
  api_key::ApiKeyMutationRoot,
  branding::PersonalWorkspaceThemeMutationRoot,
  organization::OrganizationManagerMutationRoot,
  document_version::DocumentVersionMutationRoot,
  document_metadata_policy::DocumentMetadataPolicyMutationRoot,
  document_metadata::DocumentMetadataMutationRoot,
  auth::MutationRoot,
  CoreMutationRoot,
);

impl Default for ApiMutationRoot {
  fn default() -> Self {
    Self(
      api_key::ApiKeyMutationRoot,
      branding::PersonalWorkspaceThemeMutationRoot,
      organization::OrganizationManagerMutationRoot,
      document_version::DocumentVersionMutationRoot,
      document_metadata_policy::DocumentMetadataPolicyMutationRoot,
      document_metadata::DocumentMetadataMutationRoot,
      auth::MutationRoot,
      CoreMutationRoot,
    )
  }
}

#[derive(async_graphql::InputObject, Clone)]
pub struct ManageUserInput {
  #[graphql(validator(max_length = 255))]
  pub email: Option<String>,
  #[graphql(validator(max_length = 255))]
  pub name: Option<String>,
}

#[derive(async_graphql::InputObject, Clone)]
pub struct CreateUserInput {
  #[graphql(validator(max_length = 255))]
  pub email: String,
  #[graphql(validator(max_length = 255))]
  pub name: Option<String>,
  #[graphql(validator(max_length = 255))]
  pub password: Option<String>,
}

#[derive(async_graphql::InputObject, Clone)]
pub struct ImportUsersInput {
  pub users: Vec<CreateUserInput>,
}

#[derive(async_graphql::SimpleObject, Clone)]
#[graphql(name = "UserImportFailedType")]
pub struct UserImportFailedType {
  pub email: String,
  pub error: String,
}

#[derive(async_graphql::Union)]
#[graphql(name = "UserImportResultType")]
pub enum UserImportResultType {
  User(auth::UserType),
  Failed(UserImportFailedType),
}

/// Root mutation resolvers owned directly by `graphql/mod.rs` (admin/api-key
/// mounts, workbook, WordDocument, doc compatibility, Copilot context,
/// embedding, transcription, Git-Sync, and PDF export).
#[derive(Default)]
struct CoreMutationRoot;

#[async_graphql::Object]
impl CoreMutationRoot {
  /// Create an empty, server-backed workbook and return its document key.
  async fn create_workbook(
    &self,
    ctx: &Context<'_>,
    input: auth::workbook::command::CreateWorkbookInput,
  ) -> Result<String> {
    auth::workbook::command::create(ctx, input).await
  }

  async fn bind_calc_range(&self, ctx: &Context<'_>, input: auth::workbook::BindCalcRangeInput) -> Result<String> {
    auth::workbook::bind(ctx, input).await
  }

  async fn execute_workbook_command(
    &self,
    ctx: &Context<'_>,
    input: auth::workbook::command::WorkbookCommandInput,
  ) -> async_graphql::Result<auth::workbook::command::WorkbookCommandResult> {
    auth::workbook::command::execute(ctx, input).await
  }

  /// Create a blank native `WordDocument` (`Textdokument`) with locale paper
  /// defaults and active branding font.
  async fn create_word_doc(
    &self,
    ctx: &Context<'_>,
    input: auth::word_doc::CreateWordDocInput,
  ) -> Result<auth::word_doc::WordDocMutationResultType> {
    auth::word_doc::create_word_doc(ctx, input).await
  }

  /// Rename a native `WordDocument` (`docs.title` + workspace root) without
  /// mutating original package bytes when `edited = false`.
  async fn rename_word_doc(
    &self,
    ctx: &Context<'_>,
    input: auth::word_doc::RenameWordDocInput,
  ) -> Result<auth::word_doc::RenameWordDocResultType> {
    auth::word_doc::rename_word_doc(ctx, input).await
  }

  /// Duplicate a native `WordDocument` (or strip signatures/protection via
  /// `editCopy: true`) without copying comments.
  async fn duplicate_word_doc(
    &self,
    ctx: &Context<'_>,
    input: auth::word_doc::DuplicateWordDocInput,
  ) -> Result<auth::word_doc::WordDocMutationResultType> {
    auth::word_doc::duplicate_word_doc(ctx, input).await
  }

  /// Instantiate a clean editable `WordDocument` from a `.dotx` or workspace
  /// Word template, resetting `CoreProps` and stripping comments/protection.
  async fn instantiate_word_doc_template(
    &self,
    ctx: &Context<'_>,
    input: auth::word_doc::InstantiateWordDocTemplateInput,
  ) -> Result<auth::word_doc::WordDocMutationResultType> {
    auth::word_doc::instantiate_word_doc_template(ctx, input).await
  }

  /// Verify a Word document protection password in zeroized memory and
  /// permanently clear `w:documentProtection` with a durable audit record.
  async fn unlock_word_doc_protection(
    &self,
    ctx: &Context<'_>,
    input: auth::word_doc::UnlockWordDocProtectionInput,
  ) -> Result<auth::word_doc::UnlockWordDocProtectionResultType> {
    auth::word_doc::unlock_word_doc_protection(ctx, input).await
  }

  /// Admin operations sub-root. All admin mutations are accessible via this field.
  async fn admin(&self) -> admin::AdminRoot {
    admin::AdminRoot::default()
  }

  /// MCP API key management mutations.
  async fn api_keys(&self) -> api_key::ApiKeyMutationRoot {
    api_key::ApiKeyMutationRoot
  }

  // Configuration writes live only at admin { adminUpdateConfig }.

  async fn apply_doc_updates(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    doc_id: String,
    op: String,
    updates: String,
  ) -> Result<String> {
    apply_doc_updates_impl(ctx, workspace_id, doc_id, op, updates).await
  }

  async fn create_copilot_context(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    session_id: String,
  ) -> Result<String> {
    copilot_context::create_copilot_context(ctx, workspace_id, session_id).await
  }

  async fn add_context_doc(&self, ctx: &Context<'_>, options: AddContextDocInput) -> Result<CopilotContextDocType> {
    let created_at = add_copilot_context_item(ctx, &options.context_id, "doc", &options.doc_id, json!({})).await?;
    let (state, snapshot) = crate::graphql::utils::require_session(ctx).await?;
    let context_id =
      uuid::Uuid::parse_str(&options.context_id).map_err(|_| async_graphql::Error::new("invalid context id"))?;
    let context = ensure_context_owned(&state, snapshot.user.id, context_id, None, true)
      .await?
      .ok_or("context not found")?;
    let status = copilot_doc_context_status(&state, snapshot.user.id, context.workspace_id, &options.doc_id).await;
    Ok(CopilotContextDocType {
      id: options.doc_id,
      created_at,
      status: Some(status),
    })
  }

  async fn add_context_blob(&self, ctx: &Context<'_>, options: AddContextBlobInput) -> Result<CopilotContextBlobType> {
    let (state, snapshot) = crate::graphql::utils::require_session(ctx).await?;
    let context_id =
      uuid::Uuid::parse_str(&options.context_id).map_err(|_| async_graphql::Error::new("invalid context id"))?;
    let item = state
      .context_ingestion()
      .await
      .map_err(crate::graphql::utils::map_gql_error)?
      .attach(snapshot.user.id, context_id, &options.blob_id)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    Ok(CopilotContextBlobType {
      id: options.blob_id,
      created_at: item.created_at.timestamp_millis(),
      status: Some(context_ingestion_status(&item)),
    })
  }

  async fn add_context_category(
    &self,
    ctx: &Context<'_>,
    options: AddContextCategoryInput,
  ) -> Result<CopilotContextCategoryType> {
    copilot_context::add_context_category(ctx, options).await
  }

  async fn add_context_file(
    &self,
    ctx: &Context<'_>,
    options: AddContextFileInput,
    content: Upload,
  ) -> Result<CopilotContextFileType> {
    copilot_context::add_context_file(ctx, options, content).await
  }

  async fn retry_context_file(
    &self,
    ctx: &Context<'_>,
    options: RemoveContextFileInput,
  ) -> Result<CopilotContextFileType> {
    let (state, snapshot) = crate::graphql::utils::require_session(ctx).await?;
    let context_id =
      uuid::Uuid::parse_str(&options.context_id).map_err(|_| async_graphql::Error::new("invalid context id"))?;
    let item = state
      .context_ingestion()
      .await
      .map_err(crate::graphql::utils::map_gql_error)?
      .retry(snapshot.user.id, context_id, &options.file_id)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    Ok(project_copilot_context_file(&item))
  }

  async fn remove_context_doc(&self, ctx: &Context<'_>, options: RemoveContextDocInput) -> Result<bool> {
    remove_copilot_context_item(ctx, &options.context_id, "doc", &options.doc_id).await
  }

  async fn remove_context_blob(&self, ctx: &Context<'_>, options: RemoveContextBlobInput) -> Result<bool> {
    remove_copilot_context_item(ctx, &options.context_id, "blob", &options.blob_id).await
  }

  async fn remove_context_category(&self, ctx: &Context<'_>, options: RemoveContextCategoryInput) -> Result<bool> {
    remove_copilot_context_item(ctx, &options.context_id, "category", &options.category_id).await
  }

  async fn remove_context_file(&self, ctx: &Context<'_>, options: RemoveContextFileInput) -> Result<bool> {
    remove_copilot_context_item(ctx, &options.context_id, "file", &options.file_id).await
  }

  async fn update_workspace_embedding_ignored_docs(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    add: Option<Vec<String>>,
    remove: Option<Vec<String>>,
  ) -> Result<i32> {
    embedding::update_workspace_embedding_ignored_docs(ctx, workspace_id, add, remove).await
  }

  async fn queue_workspace_embedding(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    doc_id: Vec<String>,
  ) -> Result<bool> {
    embedding::queue_workspace_embedding(ctx, workspace_id, doc_id).await
  }

  async fn trigger_cleanup_trashed_doc_embeddings(&self, ctx: &Context<'_>) -> Result<bool> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| async_graphql::Error::new("ApiState missing"))?;
    ensure_admin(ctx, state).await?;
    create_copilot_system_job(state, "cleanup_trashed_doc_embeddings", json!({})).await?;
    Ok(true)
  }

  async fn trigger_generate_title_cron(&self, ctx: &Context<'_>) -> Result<bool> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| async_graphql::Error::new("ApiState missing"))?;
    ensure_admin(ctx, state).await?;
    create_copilot_system_job(state, "generate_title_cron", json!({})).await?;
    Ok(true)
  }

  async fn submit_audio_transcription(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    blob_id: String,
    blob: Option<Upload>,
    blobs: Option<Vec<Upload>>,
  ) -> Result<TranscriptionResultType> {
    copilot_context::submit_audio_transcription(ctx, workspace_id, blob_id, blob, blobs).await
  }

  async fn retry_audio_transcription(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    job_id: String,
  ) -> Result<TranscriptionResultType> {
    copilot_context::retry_audio_transcription(ctx, workspace_id, job_id).await
  }

  /// Explicit, independently gated generation; never submits or retries speech.
  async fn enrich_audio_transcription(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    job_id: String,
    summary: bool,
    actions: bool,
  ) -> Result<transcription::TranscriptionEnrichmentType> {
    transcription::generate_enrichment(ctx, workspace_id, job_id, summary, actions).await
  }

  async fn claim_audio_transcription(&self, ctx: &Context<'_>, job_id: String) -> Result<TranscriptionResultType> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| async_graphql::Error::new("ApiState missing"))?;
    let snapshot = ensure_authenticated_snapshot(ctx, state).await?;
    let job_uuid = uuid::Uuid::parse_str(&job_id).map_err(|_| async_graphql::Error::new("invalid job id"))?;
    fetch_transcription_job_for_owner(state, job_uuid, snapshot.user.id, None).await
  }

  async fn add_workspace_embedding_files(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    blob: Upload,
  ) -> Result<CopilotWorkspaceFileType> {
    embedding::add_workspace_embedding_files(ctx, workspace_id, blob).await
  }

  async fn remove_workspace_embedding_files(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    file_id: String,
  ) -> Result<bool> {
    persist_workspace_file_removal(ctx, workspace_id, &file_id).await
  }

  async fn grant_doc_user_roles(&self, ctx: &Context<'_>, input: GrantDocUserRolesInput) -> Result<bool> {
    doc_compat::grant_doc_user_roles(ctx, input).await
  }

  async fn revoke_doc_user_roles(&self, ctx: &Context<'_>, input: RevokeDocUserRoleInput) -> Result<bool> {
    doc_compat::revoke_doc_user_roles(ctx, input).await
  }

  async fn update_doc_user_role(&self, ctx: &Context<'_>, input: UpdateDocUserRoleInput) -> Result<bool> {
    doc_compat::update_doc_user_role(ctx, input).await
  }

  async fn update_doc_default_role(&self, ctx: &Context<'_>, input: UpdateDocDefaultRoleInput) -> Result<bool> {
    doc_compat::update_doc_default_role(ctx, input).await
  }

  async fn publish_doc(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    doc_id: String,
    mode: Option<PublicDocModeType>,
  ) -> Result<DocCompatType> {
    update_public_doc_mode(ctx, workspace_id, doc_id, mode.unwrap_or(PublicDocModeType::Page), true).await
  }

  async fn revoke_public_doc(&self, ctx: &Context<'_>, workspace_id: String, doc_id: String) -> Result<DocCompatType> {
    update_public_doc_mode(ctx, workspace_id, doc_id, PublicDocModeType::Page, false).await
  }

  async fn recover_doc(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    guid: String,
    timestamp: Option<DateTime<Utc>>,
    snapshot_id: Option<ID>,
    expected_revision: Option<String>,
  ) -> Result<DateTime<Utc>> {
    doc_compat::recover_doc(ctx, workspace_id, guid, timestamp, snapshot_id, expected_revision).await
  }

  async fn fork_copilot_session(&self, ctx: &Context<'_>, options: ForkChatSessionInput) -> Result<String> {
    copilot_context::fork_copilot_session(ctx, options).await
  }

  // ─── P21: Git Sync mutations ─────────────────────────────────────────────────

  /// Create a Git Sync profile for a workspace.
  ///
  /// Requires workspace admin/owner permission. Existing profiles are changed
  /// only through the partial-update mutation so their identity and history
  /// cannot be replaced accidentally.
  #[graphql(name = "createGitSyncProfile")]
  async fn create_git_sync_profile(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    input: git_sync::GitSyncProfileInput,
  ) -> Result<git_sync::GitSyncProfileType> {
    git_sync_helpers::create_git_sync_profile(ctx, workspace_id, input).await
  }

  /// Partially update a Git-Sync profile while preserving profile identity and
  /// history. A replacement credential is atomically rotated when present.
  #[graphql(name = "updateGitSyncProfile")]
  async fn update_git_sync_profile(
    &self,
    ctx: &Context<'_>,
    profile_id: String,
    input: git_sync::UpdateGitSyncProfileInput,
  ) -> Result<git_sync::GitSyncProfileType> {
    git_sync_helpers::update_git_sync_profile(ctx, profile_id, input).await
  }

  /// Delete a Git Sync profile.
  ///
  /// Cascades to all bindings, runs, conflicts, credentials, and baselines.
  /// Requires workspace admin/owner permission.
  #[graphql(name = "deleteGitSyncProfile")]
  async fn delete_git_sync_profile(&self, ctx: &Context<'_>, profile_id: String) -> Result<bool> {
    git_sync_helpers::delete_git_sync_profile(ctx, profile_id).await
  }

  /// Preview the exact cascade impact without modifying profile state.
  #[graphql(name = "gitSyncProfileDeleteImpact")]
  async fn git_sync_profile_delete_impact(
    &self,
    ctx: &Context<'_>,
    profile_id: String,
  ) -> Result<git_sync::GitSyncDeleteImpactType> {
    git_sync_helpers::git_sync_profile_delete_impact(ctx, profile_id).await
  }

  /// Trigger a manual sync run.
  ///
  /// Creates a `Pending` run record and queues a worker job. Requires workspace
  /// admin/owner permission.
  #[graphql(name = "triggerGitSync")]
  async fn trigger_git_sync(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    direction: Option<git_sync::GitSyncDirectionType>,
  ) -> Result<git_sync::GitSyncRunType> {
    git_sync_helpers::trigger_git_sync(ctx, workspace_id, direction).await
  }

  /// Test connection to a Git repository.
  ///
  /// Attempts to list-remote the repository to verify the URL and
  /// credentials are valid. Supports all auth methods: HttpsToken,
  /// HttpsPassword, and SshKey. Requires authentication.
  #[graphql(name = "testGitConnection")]
  #[allow(clippy::too_many_arguments)]
  async fn test_git_connection(
    &self,
    ctx: &Context<'_>,
    repo_url: String,
    branch: Option<String>,
    auth_method: git_sync::GitSyncAuthMethodType,
    token: Option<String>,
    username: Option<String>,
    password: Option<String>,
    #[graphql(name = "sshPrivateKey")] ssh_private_key: Option<String>,
    #[graphql(name = "sshPassphrase")] ssh_passphrase: Option<String>,
  ) -> Result<bool> {
    git_sync_helpers::test_git_connection(
      ctx,
      repo_url,
      branch,
      auth_method,
      token,
      username,
      password,
      ssh_private_key,
      ssh_passphrase,
    )
    .await
  }

  /// Admin-only: disable a persisted Git-Sync SSH host key without deleting audit context.
  #[graphql(name = "disableGitSyncSshHostKey")]
  async fn disable_git_sync_ssh_host_key(
    &self,
    ctx: &Context<'_>,
    host: String,
    port: i32,
    #[graphql(name = "keyType")] key_type: String,
  ) -> Result<bool> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    ensure_admin(ctx, state).await?;
    let Some(pool) = state.metrics_pool() else {
      return Err(async_graphql::Error::new("database not available"));
    };
    let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool);
    store
      .disable_ssh_host_key(&host, port, &key_type)
      .await
      .map_err(|e| async_graphql::Error::new(format!("failed to disable SSH host key: {e}")))
  }

  /// Admin-only: delete a persisted Git-Sync SSH host key pin.
  #[graphql(name = "deleteGitSyncSshHostKey")]
  async fn delete_git_sync_ssh_host_key(
    &self,
    ctx: &Context<'_>,
    host: String,
    port: i32,
    #[graphql(name = "keyType")] key_type: String,
  ) -> Result<bool> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    ensure_admin(ctx, state).await?;
    let Some(pool) = state.metrics_pool() else {
      return Err(async_graphql::Error::new("database not available"));
    };
    let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool);
    store
      .delete_ssh_host_key(&host, port, &key_type)
      .await
      .map_err(|e| async_graphql::Error::new(format!("failed to delete SSH host key: {e}")))
  }

  /// Resolve a Git Sync conflict.
  ///
  /// Applies the selected document resolution server-side, updates document
  /// snapshot/baseline state where required, then marks the conflict resolved.
  /// Requires workspace admin/owner permission on the conflict's workspace.
  #[graphql(name = "resolveGitSyncConflict")]
  async fn resolve_git_sync_conflict(&self, ctx: &Context<'_>, input: git_sync::ResolveConflictInput) -> Result<bool> {
    git_sync_helpers::resolve_git_sync_conflict(ctx, input).await
  }

  /// Resolve a non-Markdown Git Sync file conflict.
  ///
  /// File conflicts are resolved server-side because they mutate Git-Sync
  /// baseline/binding/blob state. Clients only choose the strategy.
  #[graphql(name = "resolveGitSyncFileConflict")]
  async fn resolve_git_sync_file_conflict(
    &self,
    ctx: &Context<'_>,
    input: git_sync::ResolveFileConflictInput,
  ) -> Result<bool> {
    git_sync_helpers::resolve_git_sync_file_conflict(ctx, input).await
  }

  /// Cancel a queued PDF export job as the requester or as an admin.
  async fn cancel_pdf_export_job(&self, ctx: &Context<'_>, job_id: String) -> Result<bool> {
    pdf_export::PdfExportMutationRoot
      .cancel_pdf_export_job(ctx, job_id)
      .await
  }

  /// V2 export mutation (`P-PDF-TPL-11-{01,02}`). Accepts the full L3
  /// shape (locale, paper_size, image_quality, cover_page, toc_behavior,
  /// confidentiality_label, typed_inputs); runs the manifest-driven
  /// capability validator before dispatch and refuses
  /// off-capability inputs with `extensions.class = "CapabilityViolation"`.
  async fn export_pdf(
    &self,
    ctx: &Context<'_>,
    input: pdf_export::PdfExportInputV2Input,
  ) -> Result<pdf_export::PdfExportJobType> {
    pdf_export::PdfExportMutationRoot.export_pdf(ctx, input).await
  }
}
