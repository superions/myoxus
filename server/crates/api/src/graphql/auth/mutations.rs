//! Root authenticated GraphQL mutation resolver (`AuthMutation`).
//!
//! Wires together all mutation sub-objects (user, workspace, document, blob,
//! team, search, copilot, calendar, notifications) under a single `AuthMutation`
//! struct that is exposed on the schema's `Mutation` root after session
//! validation.

use async_graphql::{Context, ID, Object, Result, Upload};
use chrono::Utc;
use tracing::{info, instrument};
use uuid::Uuid;

use super::{database, workspace_automation, workspace_tags};

use crate::graphql::utils::{map_gql_error, require_session, require_session_allow_unverified};
use myoxus_application::auth::AuthError;

use super::calendar::{
  CalendarAccountObjectType, CalendarEventInput, CalendarEventTagType, CalendarEventType, CalendarIcsImportResult,
  CalendarReminderStatusResult, CalendarRsvpStatus, ConfigureEventProtocolScheduleInput, ConflictResolution,
  CreateEventProtocolInput, CreateEventProtocolResult, CreateEventTagInput, CreateWorkspaceEventInput,
  InstanceEditScope, LinkCalDAVAccountInput, LinkCalendarAccountInput, NativeEventScope, ScheduleMeetingInput,
  ScheduleMeetingResult, UpdateCalendarAccountInput, UpdateCalendarEventInstanceInput,
  UpdateCalendarEventInstanceResult, UpdateEventTagInput, UpdateWorkspaceCalendarSettingsInput,
  UpdateWorkspaceCalendarsInput, UpdateWorkspaceEventInput, WorkspaceCalendarObjectType, WorkspaceCalendarSettingsType,
};
use super::{
  BlobUploadInitType, BlobUploadPartInputType, CommentCreateInput, CommentObjectType, CommentResolveInput, CommentType,
  CommentUpdateInput, CopilotHistoriesType, CreateChatMessageInput, CreateChatSessionInput, CreateWordDocCommentInput,
  DeleteAccount, DeleteDocumentPermanentlyInput, DeleteDocumentsPermanentlyInput, DeleteDocumentsPermanentlyPayload,
  DeleteSessionInput, EmptyWorkspaceTrashInput, GenerateAccessTokenInput, InviteLinkType, InviteResult, MentionInput,
  MutationRoot, PasskeyCredentialType, RemoveAvatar, ReplyCreateInput, ReplyObjectType, ReplyUpdateInput,
  RevealedAccessToken, SelectionAnchorInput, TotpEnrollmentSetupType, TotpRecoveryCodesPayload, UpdateChatSessionInput,
  UpdateUserInput, UpdateUserPreferencesInput, UpdateWorkspaceInput, UserPreferencesType, UserType,
  WorkspaceInviteLinkExpireTime, WorkspaceInviteLinkType, WorkspaceRole, WorkspaceType,
};

/// SC-M-02: Validate that a client-supplied callback URL belongs to the
mod blobs;
mod calendar;
mod comments;
mod copilot;
mod helpers;
mod user;
mod workspace;

use helpers::*;

#[Object]
impl MutationRoot {
  /// Build and persist one server-authoritative XWS preflight.
  pub(crate) async fn workspace_content_preflight(
    &self,
    ctx: &Context<'_>,
    input: super::WorkspaceContentPreflightInput,
  ) -> Result<super::WorkspaceContentPreflightType> {
    workspace::workspace_content_preflight(ctx, input).await
  }

  /// Execute exactly the current preflight revision and confirmation set.
  pub(crate) async fn execute_workspace_content_operation(
    &self,
    ctx: &Context<'_>,
    input: super::WorkspaceContentExecuteInput,
  ) -> Result<super::WorkspaceContentOperationType> {
    workspace::execute_workspace_content_operation(ctx, input).await
  }

  /// Cancel an actor-owned operation before canonical publication.
  pub(crate) async fn cancel_workspace_content_operation(
    &self,
    ctx: &Context<'_>,
    operation_id: Uuid,
  ) -> Result<super::WorkspaceContentOperationType> {
    workspace::cancel_workspace_content_operation(ctx, operation_id).await
  }

  /// Re-authorize failed content work or a successful Extract's pending Git work.
  pub(crate) async fn retry_workspace_content_operation(
    &self,
    ctx: &Context<'_>,
    operation_id: Uuid,
  ) -> Result<super::WorkspaceContentOperationType> {
    workspace::retry_workspace_content_operation(ctx, operation_id).await
  }

  /// Preflight an Undo as a new correlated counter-operation.
  pub(crate) async fn undo_workspace_content_operation(
    &self,
    ctx: &Context<'_>,
    origin_operation_id: Uuid,
    idempotency_id: Uuid,
  ) -> Result<super::WorkspaceContentPreflightType> {
    workspace::undo_workspace_content_operation(ctx, origin_operation_id, idempotency_id).await
  }

  /// Migrate persisted editor-local Databases through the canonical service.
  #[instrument(skip_all)]
  pub(crate) async fn apply_legacy_database_migration(
    &self,
    ctx: &Context<'_>,
    input: database::LegacyDatabaseMigrationInput,
  ) -> Result<database::LegacyDatabaseMigrationApplyObjectType> {
    database::apply_legacy_database_migration(ctx, input).await
  }

  #[allow(clippy::too_many_arguments)]
  pub(crate) async fn create_workspace_import_upload(
    &self,
    ctx: &Context<'_>,
    source_size_bytes: i64,
    source_hash: String,
    parts: Vec<super::WorkspaceImportPartManifestInput>,
    source_format: Option<super::WorkspaceImportSourceFormatInput>,
    target_mode: Option<super::WorkspaceImportTargetModeInput>,
    target_workspace_id: Option<ID>,
    target_folder_id: Option<String>,
    placement_mode: Option<super::WorkspaceImportPlacementModeInput>,
  ) -> Result<super::WorkspaceImportUploadType> {
    workspace::create_workspace_import_upload(
      ctx,
      source_size_bytes,
      source_hash,
      parts,
      source_format,
      target_mode,
      target_workspace_id,
      target_folder_id,
      placement_mode,
    )
    .await
  }

  pub(crate) async fn complete_workspace_import_upload(
    &self,
    ctx: &Context<'_>,
    workspace_import_id: ID,
    source_size_bytes: i64,
    source_hash: String,
  ) -> Result<super::WorkspaceImportType> {
    workspace::complete_workspace_import_upload(ctx, workspace_import_id, source_size_bytes, source_hash).await
  }

  #[instrument(skip_all)]
  pub(crate) async fn preview_workspace_import(
    &self,
    ctx: &Context<'_>,
    workspace_import_id: ID,
  ) -> Result<super::WorkspaceImportType> {
    let (state, snapshot) = require_session(ctx).await?;
    let record = workspace_import_service(&state)?
      .queue_preview(snapshot.user.id, parse_workspace_import_id(&workspace_import_id)?)
      .await
      .map_err(map_gql_error)?;
    map_workspace_import_result(record)
  }

  #[instrument(skip_all)]
  pub(crate) async fn apply_workspace_import(
    &self,
    ctx: &Context<'_>,
    workspace_import_id: ID,
  ) -> Result<super::WorkspaceImportType> {
    let (state, snapshot) = require_session(ctx).await?;
    let record = workspace_import_service(&state)?
      .queue_apply(snapshot.user.id, parse_workspace_import_id(&workspace_import_id)?)
      .await
      .map_err(map_gql_error)?;
    map_workspace_import_result(record)
  }

  #[instrument(skip_all)]
  pub(crate) async fn cancel_workspace_import(
    &self,
    ctx: &Context<'_>,
    workspace_import_id: ID,
  ) -> Result<super::WorkspaceImportType> {
    let (state, snapshot) = require_session(ctx).await?;
    let record = workspace_import_service(&state)?
      .cancel(snapshot.user.id, parse_workspace_import_id(&workspace_import_id)?)
      .await
      .map_err(map_gql_error)?;
    map_workspace_import_result(record)
  }

  pub(crate) async fn retry_workspace_import_cleanup(
    &self,
    ctx: &Context<'_>,
    workspace_import_id: ID,
  ) -> Result<super::WorkspaceImportType> {
    workspace::retry_workspace_import_cleanup(ctx, workspace_import_id).await
  }

  pub(crate) async fn delete_document_permanently(
    &self,
    ctx: &Context<'_>,
    input: DeleteDocumentPermanentlyInput,
  ) -> Result<DeleteDocumentsPermanentlyPayload> {
    workspace::delete_document_permanently(ctx, input).await
  }

  pub(crate) async fn delete_documents_permanently(
    &self,
    ctx: &Context<'_>,
    input: DeleteDocumentsPermanentlyInput,
  ) -> Result<DeleteDocumentsPermanentlyPayload> {
    workspace::delete_documents_permanently(ctx, input).await
  }

  pub(crate) async fn empty_workspace_trash(
    &self,
    ctx: &Context<'_>,
    input: EmptyWorkspaceTrashInput,
  ) -> Result<DeleteDocumentsPermanentlyPayload> {
    workspace::empty_workspace_trash(ctx, input).await
  }

  pub(crate) async fn change_password(
    &self,
    ctx: &Context<'_>,
    token: String,
    new_password: String,
    // API-C-01: user_id parameter is accepted for GraphQL schema compatibility
    // but intentionally ignored — the user_id is extracted from the token's DB
    // record to prevent an attacker from changing another user's password.
    user_id: Option<String>,
  ) -> Result<bool> {
    user::change_password(ctx, token, new_password, user_id).await
  }

  pub(crate) async fn send_change_password_email(
    &self,
    ctx: &Context<'_>,
    callback_url: Option<String>,
    email: Option<String>,
  ) -> Result<bool> {
    user::send_change_password_email(ctx, callback_url, email).await
  }

  pub(crate) async fn send_set_password_email(
    &self,
    ctx: &Context<'_>,
    callback_url: Option<String>,
    email: Option<String>,
  ) -> Result<bool> {
    user::send_set_password_email(ctx, callback_url, email).await
  }

  pub(crate) async fn send_change_email(
    &self,
    ctx: &Context<'_>,
    callback_url: String,
    email: Option<String>,
  ) -> Result<bool> {
    user::send_change_email(ctx, callback_url, email).await
  }

  pub(crate) async fn send_verify_change_email(
    &self,
    ctx: &Context<'_>,
    token: String,
    email: String,
    callback_url: String,
  ) -> Result<bool> {
    user::send_verify_change_email(ctx, token, email, callback_url).await
  }

  pub(crate) async fn send_verify_email(&self, ctx: &Context<'_>, callback_url: String) -> Result<bool> {
    user::send_verify_email(ctx, callback_url).await
  }

  #[instrument(skip_all)]
  pub(crate) async fn change_email(&self, ctx: &Context<'_>, token: String, email: String) -> Result<UserType> {
    let (state, snapshot) = require_session(ctx).await?;

    let user = state
      .auth()
      .change_email(snapshot.user.id, &token, &email)
      .await
      .map_err(map_gql_error)?;
    Ok(user.into())
  }

  #[instrument(skip_all)]
  pub(crate) async fn verify_email(&self, ctx: &Context<'_>, token: String) -> Result<bool> {
    // P42-B-02: Use unverified session — user must be able to verify their email.
    let (state, snapshot) = require_session_allow_unverified(ctx).await?;
    state
      .auth()
      .verify_email(snapshot.user.id, &token)
      .await
      .map_err(map_gql_error)?;
    info!(user_id = %snapshot.user.id, "successfully verified email via graphql");
    Ok(true)
  }

  pub(crate) async fn update_profile(&self, ctx: &Context<'_>, input: UpdateUserInput) -> Result<UserType> {
    user::update_profile(ctx, input).await
  }

  #[instrument(skip_all)]
  pub(crate) async fn save_assistant_setup(
    &self,
    ctx: &Context<'_>,
    expected_user_id: ID,
    input: database::SaveAssistantSetupInput,
  ) -> Result<UserPreferencesType> {
    database::save_assistant_setup(ctx, expected_user_id, input).await
  }

  #[instrument(skip_all)]
  pub(crate) async fn delete_assistant_setup(
    &self,
    ctx: &Context<'_>,
    expected_user_id: ID,
    id: ID,
  ) -> Result<UserPreferencesType> {
    database::delete_assistant_setup(ctx, expected_user_id, id).await
  }

  pub(crate) async fn update_preferences(
    &self,
    ctx: &Context<'_>,
    input: UpdateUserPreferencesInput,
  ) -> Result<UserPreferencesType> {
    user::update_preferences(ctx, input).await
  }

  pub(crate) async fn update_document_custom_properties(
    &self,
    ctx: &Context<'_>,
    input: super::UpdateDocumentCustomPropertiesInput,
  ) -> Result<super::DocumentCustomPropertiesType> {
    super::document_custom_properties::update_document_custom_properties(ctx, input).await
  }

  pub(crate) async fn upload_avatar(&self, ctx: &Context<'_>, avatar: Upload) -> Result<UserType> {
    user::upload_avatar(ctx, avatar).await
  }

  #[instrument(skip_all)]
  pub(crate) async fn remove_avatar(&self, ctx: &Context<'_>) -> Result<RemoveAvatar> {
    let (state, snapshot) = require_session(ctx).await?;
    state
      .auth()
      .remove_avatar(snapshot.user.id)
      .await
      .map_err(map_gql_error)?;
    info!(user_id = %snapshot.user.id, "successfully removed avatar via graphql");
    Ok(RemoveAvatar { success: true })
  }

  pub(crate) async fn delete_account(&self, ctx: &Context<'_>) -> Result<DeleteAccount> {
    user::delete_account(ctx).await
  }

  /// Begin local TOTP MFA enrollment and return the one-time secret and `otpauth://` URI.
  pub(crate) async fn begin_totp_enrollment(&self, ctx: &Context<'_>) -> Result<TotpEnrollmentSetupType> {
    user::begin_totp_enrollment(ctx).await
  }

  /// Confirm local TOTP MFA enrollment with a 6-digit code and return single-use recovery codes once.
  pub(crate) async fn confirm_totp_enrollment(
    &self,
    ctx: &Context<'_>,
    code: String,
  ) -> Result<TotpRecoveryCodesPayload> {
    user::confirm_totp_enrollment(ctx, code).await
  }

  /// Regenerate single-use MFA recovery codes after verifying a live TOTP code.
  pub(crate) async fn regenerate_mfa_recovery_codes(
    &self,
    ctx: &Context<'_>,
    code: String,
  ) -> Result<TotpRecoveryCodesPayload> {
    user::regenerate_mfa_recovery_codes(ctx, code).await
  }

  /// Disable local TOTP MFA after verifying a live TOTP or recovery code and rotate session epoch.
  pub(crate) async fn disable_totp_mfa(&self, ctx: &Context<'_>, code: String) -> Result<bool> {
    user::disable_totp_mfa(ctx, code).await
  }

  /// Rename a registered Passkey / WebAuthn credential owned by the caller.
  pub(crate) async fn rename_passkey(&self, ctx: &Context<'_>, id: ID, label: String) -> Result<PasskeyCredentialType> {
    user::rename_passkey(ctx, id, label).await
  }

  /// Delete a registered Passkey / WebAuthn credential owned by the caller.
  pub(crate) async fn delete_passkey(&self, ctx: &Context<'_>, id: ID) -> Result<bool> {
    user::delete_passkey(ctx, id).await
  }

  /// Revoke one active session owned by the caller (fails closed on foreign session IDs).
  pub(crate) async fn revoke_active_session(&self, ctx: &Context<'_>, session_id: ID) -> Result<bool> {
    user::revoke_active_session(ctx, session_id).await
  }

  /// Revoke all other active sessions owned by the caller, preserving the current session.
  pub(crate) async fn revoke_other_sessions(&self, ctx: &Context<'_>) -> Result<i32> {
    user::revoke_other_sessions(ctx).await
  }

  pub(crate) async fn generate_user_access_token(
    &self,
    ctx: &Context<'_>,
    input: GenerateAccessTokenInput,
  ) -> Result<RevealedAccessToken> {
    user::generate_user_access_token(ctx, input).await
  }

  #[instrument(skip_all)]
  pub(crate) async fn revoke_user_access_token(&self, ctx: &Context<'_>, id: String) -> Result<bool> {
    let (state, snapshot) = require_session(ctx).await?;
    let token_uuid = Uuid::parse_str(&id).map_err(|_| "Invalid token id")?;
    state
      .auth()
      .revoke_access_token(token_uuid, snapshot.user.id)
      .await
      .map_err(map_gql_error)?;
    info!(user_id = %snapshot.user.id, token_id = %token_uuid, "successfully revoked access token");
    Ok(true)
  }

  pub(crate) async fn create_workspace(
    &self,
    ctx: &Context<'_>,
    init: Option<Upload>,
    input: Option<super::CreateWorkspaceInput>,
  ) -> Result<WorkspaceType> {
    workspace::create_workspace(ctx, init, input).await
  }

  pub(crate) async fn update_workspace(&self, ctx: &Context<'_>, input: UpdateWorkspaceInput) -> Result<WorkspaceType> {
    workspace::update_workspace(ctx, input).await
  }

  /// Create an exclusive `doc_kind = 'overview'` document bound to the workspace
  /// root (`folderId = null`, requires `SettingsUpdate`) or an Organizer folder
  /// (`folderId != null`, requires `OrganizeUpdate`).
  pub(crate) async fn create_overview_document(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    folder_id: Option<String>,
  ) -> Result<super::WorkspaceOverviewMutationResult> {
    workspace::create_overview_document(ctx, workspace_id, folder_id).await
  }

  /// Remove the scope binding and immediately hard-delete the bound
  /// `doc_kind = 'overview'` document and its `meta.pages` entry.
  pub(crate) async fn delete_overview_document(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    folder_id: Option<String>,
  ) -> Result<super::DeleteOverviewDocumentResult> {
    workspace::delete_overview_document(ctx, workspace_id, folder_id).await
  }

  /// Toggle overview-only publication for a live workspace or folder overview.
  pub(crate) async fn set_overview_publication(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    folder_id: Option<String>,
    published: bool,
  ) -> Result<super::WorkspaceOverviewMutationResult> {
    workspace::set_overview_publication(ctx, workspace_id, folder_id, published).await
  }

  /// Delete an Organizer folder subtree in a single Yjs transaction, cascading
  /// soft-deletion onto bound subtree overviews and cleaning orphaned folder settings.
  pub(crate) async fn delete_folder(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    folder_id: String,
  ) -> Result<super::DeleteFolderResult> {
    workspace::delete_folder(ctx, workspace_id, folder_id).await
  }

  pub(crate) async fn delete_workspace(&self, ctx: &Context<'_>, id: String) -> Result<bool> {
    workspace::delete_workspace(ctx, id).await
  }

  pub(crate) async fn invite_members(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    emails: Vec<String>,
  ) -> Result<Vec<InviteResult>> {
    workspace::invite_members(ctx, workspace_id, emails).await
  }

  /// P100-SRV-F-02: Invite an existing user by their user ID.
  ///
  /// Creates a Pending membership and emits an Invite outbox event.
  /// Returns the membership's invite_id (UUID string) on success.
  pub(crate) async fn invite_server_user_by_id(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    user_id: String,
    _role: Option<String>,
  ) -> Result<String> {
    workspace::invite_server_user_by_id(ctx, workspace_id, user_id, _role).await
  }

  pub(crate) async fn accept_invite_by_id(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    invite_id: String,
  ) -> Result<bool> {
    workspace::accept_invite_by_id(ctx, workspace_id, invite_id).await
  }

  pub(crate) async fn create_workspace_invite_link(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    expire_time: f64,
  ) -> Result<WorkspaceInviteLinkType> {
    workspace::create_workspace_invite_link(ctx, workspace_id, expire_time).await
  }

  pub(crate) async fn create_invite_link(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    expire_time: WorkspaceInviteLinkExpireTime,
  ) -> Result<InviteLinkType> {
    workspace::create_invite_link(ctx, workspace_id, expire_time).await
  }

  pub(crate) async fn revoke_workspace_invite_link(&self, ctx: &Context<'_>, workspace_id: String) -> Result<bool> {
    workspace::revoke_workspace_invite_link(ctx, workspace_id).await
  }

  pub(crate) async fn accept_workspace_invite(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    invite_id: String, // this is the token_hash for join links
  ) -> Result<bool> {
    workspace::accept_workspace_invite(ctx, workspace_id, invite_id).await
  }

  pub(crate) async fn revoke_member(&self, ctx: &Context<'_>, workspace_id: String, user_id: String) -> Result<bool> {
    workspace::revoke_member(ctx, workspace_id, user_id).await
  }

  pub(crate) async fn leave_workspace(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    send_leave_mail: Option<bool>,
    workspace_name: Option<String>,
  ) -> Result<bool> {
    workspace::leave_workspace(ctx, workspace_id, send_leave_mail, workspace_name).await
  }

  pub(crate) async fn grant_member(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    user_id: String,
    permission: WorkspaceRole,
  ) -> Result<bool> {
    workspace::grant_member(ctx, workspace_id, user_id, permission).await
  }

  pub(crate) async fn approve_member(&self, ctx: &Context<'_>, workspace_id: String, user_id: String) -> Result<bool> {
    workspace::approve_member(ctx, workspace_id, user_id).await
  }

  #[allow(clippy::too_many_arguments)]
  pub(crate) async fn create_comment(
    &self,
    ctx: &Context<'_>,
    input: Option<CommentCreateInput>,
    workspace_id: Option<String>,
    doc_id: Option<String>,
    parent_comment_id: Option<String>,
    body: Option<serde_json::Value>,
    attachment_keys: Option<Vec<String>>,
    selection_anchor: Option<SelectionAnchorInput>,
    doc_text: Option<String>,
  ) -> Result<CommentObjectType> {
    comments::create_comment(
      ctx,
      input,
      workspace_id,
      doc_id,
      parent_comment_id,
      body,
      attachment_keys,
      selection_anchor,
      doc_text,
    )
    .await
  }

  pub(crate) async fn create_word_doc_comment(
    &self,
    ctx: &Context<'_>,
    input: CreateWordDocCommentInput,
  ) -> Result<CommentObjectType> {
    comments::create_word_doc_comment(ctx, input).await
  }

  pub(crate) async fn update_comment(
    &self,
    ctx: &Context<'_>,
    input: Option<CommentUpdateInput>,
    comment_id: Option<String>,
    body: Option<serde_json::Value>,
  ) -> Result<bool> {
    comments::update_comment(ctx, input, comment_id, body).await
  }

  pub(crate) async fn resolve_comment(
    &self,
    ctx: &Context<'_>,
    input: Option<CommentResolveInput>,
    comment_id: Option<String>,
  ) -> Result<bool> {
    comments::resolve_comment(ctx, input, comment_id).await
  }

  #[instrument(skip_all)]
  pub(crate) async fn reopen_comment(&self, ctx: &Context<'_>, comment_id: String) -> Result<CommentType> {
    let (state, snapshot) = require_session(ctx).await?;
    let comment_uuid = Uuid::parse_str(&comment_id)
      .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid comment id".to_string())))?;
    let updated = state
      .comment()
      .set_comment_resolved(snapshot.user.id, comment_uuid, false)
      .await
      .map_err(map_gql_error)?;
    Ok(updated.into())
  }

  #[instrument(skip_all)]
  pub(crate) async fn delete_comment(&self, ctx: &Context<'_>, id: String) -> Result<bool> {
    let (state, snapshot) = require_session(ctx).await?;
    let comment_uuid =
      Uuid::parse_str(&id).map_err(|_| map_gql_error(AuthError::InvalidInput("invalid comment id".to_string())))?;
    state
      .comment()
      .delete_comment(snapshot.user.id, comment_uuid)
      .await
      .map_err(map_gql_error)
  }

  pub(crate) async fn create_reply(&self, ctx: &Context<'_>, input: ReplyCreateInput) -> Result<ReplyObjectType> {
    comments::create_reply(ctx, input).await
  }

  #[instrument(skip_all)]
  pub(crate) async fn update_reply(&self, ctx: &Context<'_>, input: ReplyUpdateInput) -> Result<bool> {
    self
      .update_comment(
        ctx,
        Some(CommentUpdateInput {
          id: input.id,
          content: input.content,
        }),
        None,
        None,
      )
      .await
  }

  #[instrument(skip_all)]
  pub(crate) async fn delete_reply(&self, ctx: &Context<'_>, id: String) -> Result<bool> {
    self.delete_comment(ctx, id).await
  }

  pub(crate) async fn mention_user(&self, ctx: &Context<'_>, input: MentionInput) -> Result<ID> {
    comments::mention_user(ctx, input).await
  }

  pub(crate) async fn mark_comment_thread_read(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    doc_id: String,
    comment_id: String,
  ) -> Result<bool> {
    comments::mark_comment_thread_read(ctx, workspace_id, doc_id, comment_id).await
  }

  pub(crate) async fn mark_all_comment_threads_read(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    doc_id: String,
  ) -> Result<i32> {
    comments::mark_all_comment_threads_read(ctx, workspace_id, doc_id).await
  }

  pub(crate) async fn read_notification(&self, ctx: &Context<'_>, id: String) -> Result<bool> {
    comments::read_notification(ctx, id).await
  }

  pub(crate) async fn read_all_notifications(&self, ctx: &Context<'_>) -> Result<bool> {
    comments::read_all_notifications(ctx).await
  }

  pub(crate) async fn set_blob(&self, ctx: &Context<'_>, workspace_id: String, blob: Upload) -> Result<String> {
    blobs::set_blob(ctx, workspace_id, blob).await
  }

  pub(crate) async fn upload_comment_attachment(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    doc_id: String,
    attachment: Upload,
  ) -> Result<String> {
    blobs::upload_comment_attachment(ctx, workspace_id, doc_id, attachment).await
  }

  pub(crate) async fn create_blob_upload(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    key: String,
    size: i32,
    mime: String,
  ) -> Result<BlobUploadInitType> {
    blobs::create_blob_upload(ctx, workspace_id, key, size, mime).await
  }

  pub(crate) async fn complete_blob_upload(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    key: String,
    upload_id: Option<String>,
    parts: Option<Vec<BlobUploadPartInputType>>,
  ) -> Result<String> {
    blobs::complete_blob_upload(ctx, workspace_id, key, upload_id, parts).await
  }

  pub(crate) async fn abort_blob_upload(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    key: String,
    upload_id: String,
  ) -> Result<bool> {
    blobs::abort_blob_upload(ctx, workspace_id, key, upload_id).await
  }

  pub(crate) async fn delete_blob(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    hash: Option<String>,
    key: Option<String>,
    permanently: Option<bool>,
    only_if_unused: Option<bool>,
  ) -> Result<bool> {
    blobs::delete_blob(ctx, workspace_id, hash, key, permanently, only_if_unused).await
  }

  pub(crate) async fn release_deleted_blobs(&self, ctx: &Context<'_>, workspace_id: String) -> Result<bool> {
    blobs::release_deleted_blobs(ctx, workspace_id).await
  }

  pub(crate) async fn link_calendar_account(
    &self,
    ctx: &Context<'_>,
    input: LinkCalendarAccountInput,
  ) -> Result<String> {
    calendar::link_calendar_account(ctx, input).await
  }

  pub(crate) async fn link_caldav_account(
    &self,
    ctx: &Context<'_>,
    input: LinkCalDAVAccountInput,
  ) -> Result<CalendarAccountObjectType> {
    calendar::link_caldav_account(ctx, input).await
  }

  pub(crate) async fn upsert_calendar_event(
    &self,
    ctx: &Context<'_>,
    input: CalendarEventInput,
  ) -> Result<CalendarEventType> {
    calendar::upsert_calendar_event(ctx, input).await
  }

  /// Delete a calendar event by ID (P90-CAL-E-08).
  ///
  /// If the event has a `remote_href` and `etag`, the write-through layer
  /// propagates the deletion to the remote provider.  Otherwise the event is
  /// deleted locally only.
  ///
  /// Returns `true` on success, `false` if the event was not found.
  pub(crate) async fn delete_calendar_event(&self, ctx: &Context<'_>, event_id: String) -> Result<bool> {
    calendar::delete_calendar_event(ctx, event_id).await
  }

  pub(crate) async fn update_calendar_reminder_status(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    reminder_id: String,
    delivered: bool,
  ) -> Result<CalendarReminderStatusResult> {
    calendar::update_calendar_reminder_status(ctx, workspace_id, reminder_id, delivered).await
  }

  /// Resolve a detected calendar conflict (P90-CAL-F-04).
  ///
  /// - `KEEP_LOCAL`   — the local version is authoritative; update the DB to
  ///                    clear the pending-conflict flag (Force-PUT would be done
  ///                    by the write-through layer in a future step).
  /// - `KEEP_REMOTE`  — overwrite the local DB event with the remote version.
  /// - `MERGE_AUTO`   — attempt a three-way auto-merge and apply the result.
  pub(crate) async fn resolve_calendar_conflict(
    &self,
    ctx: &Context<'_>,
    event_id: String,
    resolution: ConflictResolution,
    base_version: Option<serde_json::Value>,
  ) -> async_graphql::Result<CalendarEventType> {
    calendar::resolve_calendar_conflict(ctx, event_id, resolution, base_version).await
  }

  /// Update or split a single recurrence instance (P90-CAL-I-01, I-02).
  pub(crate) async fn update_calendar_event_instance(
    &self,
    ctx: &Context<'_>,
    input: UpdateCalendarEventInstanceInput,
  ) -> Result<UpdateCalendarEventInstanceResult> {
    calendar::update_calendar_event_instance(ctx, input).await
  }

  /// Delete a single recurrence instance or the entire series (P90-CAL-I-03..I-05).
  pub(crate) async fn delete_calendar_event_instance(
    &self,
    ctx: &Context<'_>,
    event_id: String,
    instance_start: chrono::DateTime<Utc>,
    scope: InstanceEditScope,
  ) -> Result<bool> {
    calendar::delete_calendar_event_instance(ctx, event_id, instance_start, scope).await
  }

  pub(crate) async fn update_calendar_account(
    &self,
    ctx: &Context<'_>,
    account_id: Option<String>,
    refresh_interval_minutes: Option<i32>,
    input: Option<UpdateCalendarAccountInput>,
  ) -> Result<Option<CalendarAccountObjectType>> {
    calendar::update_calendar_account(ctx, account_id, refresh_interval_minutes, input).await
  }

  /// Update anonymized external calendar free/busy sharing on a self-owned account.
  pub(crate) async fn update_calendar_account_free_busy(
    &self,
    ctx: &Context<'_>,
    account_id: async_graphql::ID,
    share_free_busy: bool,
  ) -> Result<CalendarAccountObjectType> {
    calendar::update_calendar_account_free_busy(ctx, account_id, share_free_busy).await
  }

  /// Update the RSVP status of the current user for a calendar event (P90-CAL-H-04).
  ///
  /// `eventId` — the local UUID of the `calendar_events` row.
  /// `status`  — one of `ACCEPTED`, `DECLINED`, `TENTATIVE`, `NEEDS_ACTION`.
  ///
  /// Requires the caller to be a participant in the event.  Returns the updated
  /// event with the refreshed participant list.
  pub(crate) async fn update_calendar_event_rsvp(
    &self,
    ctx: &Context<'_>,
    event_id: String,
    status: CalendarRsvpStatus,
  ) -> Result<CalendarEventType> {
    calendar::update_calendar_event_rsvp(ctx, event_id, status).await
  }

  #[instrument(skip_all)]
  pub(crate) async fn unlink_calendar_account(&self, ctx: &Context<'_>, account_id: String) -> Result<bool> {
    let (state, snapshot) = require_session(ctx).await?;
    let account_uuid = Uuid::parse_str(&account_id)
      .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid account id".to_string())))?;
    let calendar = state
      .calendar()
      .ok_or_else(|| map_gql_error(AuthError::Storage("calendar service is not configured".to_string())))?;
    calendar
      .unlink_account(account_uuid, snapshot.user.id)
      .await
      .map_err(map_gql_error)?;
    Ok(true)
  }

  pub(crate) async fn update_workspace_calendars(
    &self,
    ctx: &Context<'_>,
    input: UpdateWorkspaceCalendarsInput,
  ) -> Result<WorkspaceCalendarObjectType> {
    calendar::update_workspace_calendars(ctx, input).await
  }

  // ── Native-event mutations (P-JCAL-SERVER-03-B) ───────────────────────────

  pub(crate) async fn control_workspace_event_recurrence(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    event_id: String,
    expected_revision: i64,
    action: super::calendar::CalendarTimingAction,
  ) -> Result<CalendarEventType> {
    calendar::control_workspace_event_recurrence(ctx, workspace_id, event_id, expected_revision, action).await
  }

  /// Create a workspace-native calendar event.
  ///
  /// Enforces INV-CAL-NATIVE-03 (workspace write permission).
  pub(crate) async fn create_workspace_event(
    &self,
    ctx: &Context<'_>,
    input: CreateWorkspaceEventInput,
  ) -> Result<CalendarEventType> {
    calendar::create_workspace_event(ctx, input).await
  }

  /// Synchronously schedule a native meeting with optional immediate protocol
  /// creation and optional recurring advance protocol schedule (MSA10-05).
  pub(crate) async fn schedule_meeting(
    &self,
    ctx: &Context<'_>,
    input: ScheduleMeetingInput,
  ) -> Result<ScheduleMeetingResult> {
    calendar::schedule_meeting(ctx, input).await
  }

  /// Create a prefilled protocol document from a template for an existing
  /// native calendar event or recurrence occurrence (MSA10-05).
  pub(crate) async fn create_event_protocol(
    &self,
    ctx: &Context<'_>,
    input: CreateEventProtocolInput,
  ) -> Result<CreateEventProtocolResult> {
    calendar::create_event_protocol(ctx, input).await
  }

  /// Configure or remove recurring advance protocol generation for a native
  /// recurring master event (MSA10-05).
  pub(crate) async fn configure_event_protocol_schedule(
    &self,
    ctx: &Context<'_>,
    input: ConfigureEventProtocolScheduleInput,
  ) -> Result<CalendarEventType> {
    calendar::configure_event_protocol_schedule(ctx, input).await
  }

  /// Update a workspace-native calendar event.
  ///
  /// scope=All edits the master; scope=This creates an EXDATE + override row.
  /// Returns `FORBIDDEN` for external events (INV-CAL-NATIVE-02).
  pub(crate) async fn update_workspace_event(
    &self,
    ctx: &Context<'_>,
    event_id: String,
    workspace_id: String,
    scope: NativeEventScope,
    instance_start: Option<chrono::DateTime<chrono::Utc>>,
    input: UpdateWorkspaceEventInput,
  ) -> Result<CalendarEventType> {
    calendar::update_workspace_event(ctx, event_id, workspace_id, scope, instance_start, input).await
  }

  /// Delete a workspace-native calendar event.
  ///
  /// scope=All removes the master (FK cascade removes overrides).
  /// scope=This adds an EXDATE, hiding the single occurrence.
  /// Returns `FORBIDDEN` for external events (INV-CAL-NATIVE-02).
  pub(crate) async fn delete_workspace_event(
    &self,
    ctx: &Context<'_>,
    event_id: String,
    workspace_id: String,
    scope: NativeEventScope,
    instance_start: Option<chrono::DateTime<chrono::Utc>>,
  ) -> Result<bool> {
    calendar::delete_workspace_event(ctx, event_id, workspace_id, scope, instance_start).await
  }

  /// Create a workspace event tag.
  ///
  /// Enforces workspace write permission (INV-CAL-TAG-01).
  pub(crate) async fn create_event_tag(
    &self,
    ctx: &Context<'_>,
    input: CreateEventTagInput,
  ) -> Result<CalendarEventTagType> {
    calendar::create_event_tag(ctx, input).await
  }

  /// Update an existing workspace event tag.
  pub(crate) async fn update_event_tag(
    &self,
    ctx: &Context<'_>,
    tag_id: String,
    input: UpdateEventTagInput,
  ) -> Result<CalendarEventTagType> {
    calendar::update_event_tag(ctx, tag_id, input).await
  }

  /// Delete a workspace event tag.
  ///
  /// Events referencing the tag will have their `tag_id` set to NULL (FK SET NULL).
  pub(crate) async fn delete_event_tag(&self, ctx: &Context<'_>, tag_id: String, workspace_id: String) -> Result<bool> {
    calendar::delete_event_tag(ctx, tag_id, workspace_id).await
  }

  /// Update workspace-level calendar settings (writeback target + default reminder).
  ///
  /// Requires SettingsUpdate permission on the workspace.
  pub(crate) async fn update_workspace_calendar_settings(
    &self,
    ctx: &Context<'_>,
    input: UpdateWorkspaceCalendarSettingsInput,
  ) -> Result<WorkspaceCalendarSettingsType> {
    calendar::update_workspace_calendar_settings(ctx, input).await
  }

  /// Import events from a RFC 5545 VCALENDAR blob into a workspace
  /// (P-JCAL-SERVER-07-B).
  ///
  /// Each VEVENT is created as a workspace-native event. VEVENTs that cannot
  /// be mapped (e.g. zero-duration or malformed dates) are counted in
  /// `skipped_count`. A 5 MiB hard limit is enforced on `ics_body`.
  pub(crate) async fn import_workspace_calendar_ics(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    ics_body: String,
  ) -> Result<CalendarIcsImportResult> {
    calendar::import_workspace_calendar_ics(ctx, workspace_id, ics_body).await
  }

  pub(crate) async fn create_copilot_session(
    &self,
    ctx: &Context<'_>,
    options: CreateChatSessionInput,
  ) -> Result<String> {
    copilot::create_copilot_session(ctx, options).await
  }

  pub(crate) async fn create_copilot_session_with_history(
    &self,
    ctx: &Context<'_>,
    options: CreateChatSessionInput,
  ) -> Result<CopilotHistoriesType> {
    copilot::create_copilot_session_with_history(ctx, options).await
  }

  pub(crate) async fn update_copilot_session(
    &self,
    ctx: &Context<'_>,
    options: UpdateChatSessionInput,
  ) -> Result<String> {
    copilot::update_copilot_session(ctx, options).await
  }

  pub(crate) async fn cleanup_copilot_session(
    &self,
    ctx: &Context<'_>,
    options: DeleteSessionInput,
  ) -> Result<Vec<String>> {
    copilot::cleanup_copilot_session(ctx, options).await
  }

  pub(crate) async fn export_copilot_message(
    &self,
    ctx: &Context<'_>,
    message_id: ID,
    format: super::CopilotExportFormat,
  ) -> Result<super::CopilotGeneratedFileType> {
    copilot::export_copilot_message(ctx, message_id, format).await
  }

  pub(crate) async fn create_copilot_message(
    &self,
    ctx: &Context<'_>,
    options: CreateChatMessageInput,
  ) -> Result<String> {
    copilot::create_copilot_message(ctx, options).await
  }

  /// Adopt a copilot-generated blob into the workspace blob store.
  ///
  /// Copilot blobs are stored ephemerally under a `{user_id}/{workspace_id}/{filename}`
  /// key and are not tracked in the `blobs` DB table — they are subject to nightly
  /// cleanup once the session that produced them is deleted.  This mutation copies the
  /// bytes into the workspace blob store (under `{workspace_id}/{new_key}`) and creates
  /// a `blobs` DB record so the blob is permanent and accessible via the regular blob API.
  ///
  /// `copilot_blob_key` must be a path of the form `{user_id}/{workspace_id}/{filename}`
  /// where `user_id` matches the authenticated caller.
  ///
  /// Returns the new workspace-scoped blob key on success.
  pub(crate) async fn adopt_copilot_blob(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    copilot_blob_key: String,
  ) -> Result<String> {
    copilot::adopt_copilot_blob(ctx, workspace_id, copilot_blob_key).await
  }

  // ─── Builtin Template Bridge (P125-TPL-S-04) ────────────────────────────

  /// Read retained builtin bindings, optionally repairing assigned native sources.
  /// Passive callers retain read-only behavior; explicit recovery requires document
  /// creation permission and never overrides detached source ownership.
  pub(crate) async fn workspace_template_reconcile_slugs(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    locale: String,
    provision_sources: Option<bool>,
  ) -> Result<Vec<crate::graphql::template_registry::BuiltinReconcileEntryType>> {
    workspace::workspace_template_reconcile_slugs(ctx, workspace_id, locale, provision_sources).await
  }

  /// Report that the client builder has successfully applied a builtin template.
  pub(crate) async fn report_template_builder_applied(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::template_registry::ReportBuilderAppliedInput,
  ) -> Result<bool> {
    workspace::report_template_builder_applied(ctx, input).await
  }

  /// Report that the client has trashed a builtin template document.
  pub(crate) async fn report_template_builder_trashed(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    slug: String,
  ) -> Result<bool> {
    workspace::report_template_builder_trashed(ctx, workspace_id, slug).await
  }

  /// Set per-workspace template override (enable/disable, provisioning_mode).
  pub(crate) async fn set_workspace_template_override(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::template_registry::SetWorkspaceTemplateOverrideInput,
  ) -> Result<bool> {
    workspace::set_workspace_template_override(ctx, input).await
  }

  pub(crate) async fn create_database(
    &self,
    ctx: &Context<'_>,
    input: database::CreateDatabaseInput,
  ) -> Result<database::DatabaseRecordObjectType> {
    database::create_database(ctx, input).await
  }

  pub(crate) async fn create_workspace_tag(
    &self,
    ctx: &Context<'_>,
    input: workspace_tags::CreateWorkspaceTagInput,
  ) -> Result<workspace_tags::WorkspaceTagObjectType> {
    workspace_tags::create_workspace_tag(ctx, input).await
  }

  pub(crate) async fn rename_workspace_tag(
    &self,
    ctx: &Context<'_>,
    input: workspace_tags::RenameWorkspaceTagInput,
  ) -> Result<workspace_tags::WorkspaceTagObjectType> {
    workspace_tags::rename_workspace_tag(ctx, input).await
  }

  pub(crate) async fn recolor_workspace_tag(
    &self,
    ctx: &Context<'_>,
    input: workspace_tags::RecolorWorkspaceTagInput,
  ) -> Result<workspace_tags::WorkspaceTagObjectType> {
    workspace_tags::recolor_workspace_tag(ctx, input).await
  }

  pub(crate) async fn update_workspace_tag_description(
    &self,
    ctx: &Context<'_>,
    input: workspace_tags::UpdateWorkspaceTagDescriptionInput,
  ) -> Result<workspace_tags::WorkspaceTagObjectType> {
    workspace_tags::update_workspace_tag_description(ctx, input).await
  }

  pub(crate) async fn archive_workspace_tag(
    &self,
    ctx: &Context<'_>,
    input: workspace_tags::WorkspaceTagLifecycleInput,
  ) -> Result<workspace_tags::WorkspaceTagObjectType> {
    workspace_tags::archive_workspace_tag(ctx, input).await
  }

  pub(crate) async fn restore_workspace_tag(
    &self,
    ctx: &Context<'_>,
    input: workspace_tags::WorkspaceTagLifecycleInput,
  ) -> Result<workspace_tags::WorkspaceTagObjectType> {
    workspace_tags::restore_workspace_tag(ctx, input).await
  }

  pub(crate) async fn delete_workspace_tag_permanently(
    &self,
    ctx: &Context<'_>,
    input: workspace_tags::WorkspaceTagLifecycleInput,
  ) -> Result<bool> {
    workspace_tags::delete_workspace_tag_permanently(ctx, input).await
  }

  pub(crate) async fn set_document_workspace_tags(
    &self,
    ctx: &Context<'_>,
    input: workspace_tags::SetDocumentWorkspaceTagsInput,
  ) -> Result<Vec<ID>> {
    workspace_tags::set_document_workspace_tags(ctx, input).await
  }

  pub(crate) async fn import_workspace_tags(
    &self,
    ctx: &Context<'_>,
    input: workspace_tags::ImportWorkspaceTagsInput,
  ) -> Result<workspace_tags::WorkspaceTagTransferObjectType> {
    workspace_tags::import_workspace_tags(ctx, input).await
  }

  pub(crate) async fn bootstrap_workspace_tags(
    &self,
    ctx: &Context<'_>,
    input: workspace_tags::BootstrapWorkspaceTagsInput,
  ) -> Result<workspace_tags::WorkspaceTagBootstrapResultObjectType> {
    workspace_tags::bootstrap_workspace_tags(ctx, input).await
  }

  pub(crate) async fn create_project(
    &self,
    ctx: &Context<'_>,
    input: database::CreateProjectInput,
  ) -> Result<database::DatabaseRecordObjectType> {
    database::create_project(ctx, input).await
  }

  /// Retry addresses the existing actor-bound receipt; no allocation input or
  /// new result identity is accepted through this recovery command.
  pub(crate) async fn retry_workspace_creation(
    &self,
    ctx: &Context<'_>,
    input: super::RetryWorkspaceCreationInput,
  ) -> Result<Option<super::WorkspaceCreationResultType>> {
    workspace::retry_workspace_creation(ctx, input).await
  }

  pub(crate) async fn stop_workspace_creation(
    &self,
    ctx: &Context<'_>,
    input: super::StopWorkspaceCreationInput,
  ) -> Result<Option<super::WorkspaceCreationResultType>> {
    workspace::stop_workspace_creation(ctx, input).await
  }

  pub(crate) async fn stop_project_setup(
    &self,
    ctx: &Context<'_>,
    input: database::StopProjectSetupInput,
  ) -> Result<database::ProjectSetupObjectType> {
    database::stop_project_setup(ctx, input).await
  }

  pub(crate) async fn apply_context_documents(
    &self,
    ctx: &Context<'_>,
    input: database::ApplyContextDocumentsInput,
  ) -> Result<database::ContextDocumentsObjectType> {
    database::apply_context_documents(ctx, input).await
  }

  pub(crate) async fn start_task_handover(
    &self,
    ctx: &Context<'_>,
    input: database::StartTaskHandoverInput,
  ) -> Result<database::TaskHandoverObjectType> {
    database::start_task_handover(ctx, input).await
  }

  pub(crate) async fn retry_task_handover(
    &self,
    ctx: &Context<'_>,
    input: database::TaskHandoverRunInput,
  ) -> Result<database::TaskHandoverObjectType> {
    database::retry_task_handover(ctx, input).await
  }

  pub(crate) async fn stop_task_handover(
    &self,
    ctx: &Context<'_>,
    input: database::TaskHandoverRunInput,
  ) -> Result<database::TaskHandoverObjectType> {
    database::stop_task_handover(ctx, input).await
  }

  pub(crate) async fn configure_task_preparation(
    &self,
    ctx: &Context<'_>,
    input: database::ConfigureTaskPreparationInput,
  ) -> Result<database::TaskPreparationConfigurationObjectType> {
    database::configure_task_preparation(ctx, input).await
  }

  pub(crate) async fn retry_task_preparation_run(
    &self,
    ctx: &Context<'_>,
    run_id: ID,
  ) -> Result<database::TaskPreparationRunObjectType> {
    database::retry_task_preparation_run(ctx, run_id).await
  }

  pub(crate) async fn stop_task_preparation_run(
    &self,
    ctx: &Context<'_>,
    run_id: ID,
  ) -> Result<database::TaskPreparationRunObjectType> {
    database::stop_task_preparation_run(ctx, run_id).await
  }

  pub(crate) async fn configure_task_maintenance(
    &self,
    ctx: &Context<'_>,
    input: database::ConfigureTaskPreparationInput,
  ) -> Result<database::TaskPreparationConfigurationObjectType> {
    database::configure_task_maintenance(ctx, input).await
  }

  pub(crate) async fn start_task_maintenance(
    &self,
    ctx: &Context<'_>,
    input: database::StartTaskMaintenanceInput,
  ) -> Result<database::TaskMaintenanceObjectType> {
    database::start_task_maintenance(ctx, input).await
  }

  pub(crate) async fn retry_task_maintenance(
    &self,
    ctx: &Context<'_>,
    input: database::TaskMaintenanceRunInput,
  ) -> Result<database::TaskMaintenanceObjectType> {
    database::retry_task_maintenance(ctx, input).await
  }

  pub(crate) async fn stop_task_maintenance(
    &self,
    ctx: &Context<'_>,
    input: database::TaskMaintenanceRunInput,
  ) -> Result<database::TaskMaintenanceObjectType> {
    database::stop_task_maintenance(ctx, input).await
  }

  pub(crate) async fn confirm_task_corrections(
    &self,
    ctx: &Context<'_>,
    input: database::ConfirmTaskCorrectionsInput,
  ) -> Result<database::TaskMaintenanceObjectType> {
    database::confirm_task_corrections(ctx, input).await
  }

  pub(crate) async fn start_document_review(
    &self,
    ctx: &Context<'_>,
    input: database::StartDocumentReviewInput,
  ) -> Result<database::DocumentReviewObjectType> {
    database::start_document_review(ctx, input).await
  }

  pub(crate) async fn decide_document_review(
    &self,
    ctx: &Context<'_>,
    input: database::DecideDocumentReviewInput,
  ) -> Result<database::DocumentReviewObjectType> {
    database::decide_document_review(ctx, input).await
  }

  pub(crate) async fn stop_document_review(
    &self,
    ctx: &Context<'_>,
    input: database::DocumentReviewRunInput,
  ) -> Result<database::DocumentReviewObjectType> {
    database::stop_document_review(ctx, input).await
  }

  pub(crate) async fn retry_document_review(
    &self,
    ctx: &Context<'_>,
    input: database::DocumentReviewRunInput,
  ) -> Result<database::DocumentReviewObjectType> {
    database::retry_document_review(ctx, input).await
  }

  pub(crate) async fn retry_context_documents(
    &self,
    ctx: &Context<'_>,
    input: database::RetryContextDocumentsInput,
  ) -> Result<database::ContextDocumentsObjectType> {
    database::retry_context_documents(ctx, input).await
  }

  pub(crate) async fn stop_context_documents(
    &self,
    ctx: &Context<'_>,
    input: database::StopContextDocumentsInput,
  ) -> Result<database::ContextDocumentsObjectType> {
    database::stop_context_documents(ctx, input).await
  }

  pub(crate) async fn create_database_from_template(
    &self,
    ctx: &Context<'_>,
    input: database::CreateDatabaseFromTemplateInput,
  ) -> Result<database::DatabaseRecordObjectType> {
    database::create_database_from_template(ctx, input).await
  }

  pub(crate) async fn create_workspace_automation(
    &self,
    ctx: &Context<'_>,
    input: workspace_automation::CreateWorkspaceAutomationInput,
  ) -> Result<workspace_automation::WorkspaceAutomationObjectType> {
    workspace_automation::create_workspace_automation(ctx, input).await
  }

  pub(crate) async fn configure_task_recurrence(
    &self,
    ctx: &Context<'_>,
    input: super::recurrence::ConfigureTaskRecurrenceInput,
  ) -> Result<super::recurrence::TaskRecurrenceObject> {
    super::recurrence::configure(ctx, input).await
  }

  pub(crate) async fn update_task_recurrence(
    &self,
    ctx: &Context<'_>,
    input: super::recurrence::UpdateTaskRecurrenceInput,
  ) -> Result<super::recurrence::TaskRecurrenceObject> {
    super::recurrence::update(ctx, input).await
  }

  pub(crate) async fn skip_task_recurrence(
    &self,
    ctx: &Context<'_>,
    input: super::recurrence::SkipTaskRecurrenceInput,
  ) -> Result<super::recurrence::TaskRecurrenceObject> {
    super::recurrence::skip(ctx, input).await
  }

  pub(crate) async fn pause_task_recurrence(
    &self,
    ctx: &Context<'_>,
    input: super::recurrence::TaskRecurrenceControlInput,
  ) -> Result<super::recurrence::TaskRecurrenceObject> {
    super::recurrence::control(ctx, input, myoxus_domain::recurrence::TaskRecurrenceChange::Pause).await
  }

  pub(crate) async fn resume_task_recurrence(
    &self,
    ctx: &Context<'_>,
    input: super::recurrence::TaskRecurrenceControlInput,
  ) -> Result<super::recurrence::TaskRecurrenceObject> {
    super::recurrence::control(ctx, input, myoxus_domain::recurrence::TaskRecurrenceChange::Resume).await
  }

  pub(crate) async fn end_task_recurrence(
    &self,
    ctx: &Context<'_>,
    input: super::recurrence::TaskRecurrenceControlInput,
  ) -> Result<super::recurrence::TaskRecurrenceObject> {
    super::recurrence::control(ctx, input, myoxus_domain::recurrence::TaskRecurrenceChange::End).await
  }

  pub(crate) async fn disable_workspace_automation(
    &self,
    ctx: &Context<'_>,
    input: workspace_automation::DisableWorkspaceAutomationInput,
  ) -> Result<workspace_automation::WorkspaceAutomationObjectType> {
    workspace_automation::disable_workspace_automation(ctx, input).await
  }

  pub(crate) async fn update_database(
    &self,
    ctx: &Context<'_>,
    input: database::UpdateDatabaseInput,
  ) -> Result<database::DatabaseRecordObjectType> {
    database::update_database(ctx, input).await
  }

  pub(crate) async fn trash_database(
    &self,
    ctx: &Context<'_>,
    input: database::DatabaseLifecycleInput,
  ) -> Result<database::DatabaseRecordObjectType> {
    database::trash_database(ctx, input).await
  }

  pub(crate) async fn restore_database(
    &self,
    ctx: &Context<'_>,
    input: database::DatabaseLifecycleInput,
  ) -> Result<database::DatabaseRecordObjectType> {
    database::restore_database(ctx, input).await
  }

  pub(crate) async fn delete_database_permanently(
    &self,
    ctx: &Context<'_>,
    input: database::DatabaseLifecycleInput,
  ) -> Result<bool> {
    database::delete_database_permanently(ctx, input).await
  }

  pub(crate) async fn set_database_row_reminder(
    &self,
    ctx: &Context<'_>,
    input: database::SetDatabaseRowReminderInput,
  ) -> Result<database::DatabaseRowReminderObjectType> {
    database::set_database_row_reminder(ctx, input).await
  }

  pub(crate) async fn delete_database_row_reminder(
    &self,
    ctx: &Context<'_>,
    input: database::DeleteDatabaseRowReminderInput,
  ) -> Result<bool> {
    database::delete_database_row_reminder(ctx, input).await
  }

  pub(crate) async fn create_database_field(
    &self,
    ctx: &Context<'_>,
    input: database::CreateDatabaseFieldInput,
  ) -> Result<database::DatabaseFieldObjectType> {
    database::create_database_field(ctx, input).await
  }

  pub(crate) async fn update_database_field(
    &self,
    ctx: &Context<'_>,
    input: database::UpdateDatabaseFieldInput,
  ) -> Result<database::DatabaseFieldObjectType> {
    database::update_database_field(ctx, input).await
  }

  pub(crate) async fn delete_database_field(
    &self,
    ctx: &Context<'_>,
    input: database::DeleteDatabaseFieldInput,
  ) -> Result<bool> {
    database::delete_database_field(ctx, input).await
  }

  pub(crate) async fn reorder_database_fields(
    &self,
    ctx: &Context<'_>,
    input: database::ReorderDatabaseFieldsInput,
  ) -> Result<Vec<database::DatabaseFieldObjectType>> {
    database::reorder_database_fields(ctx, input).await
  }

  pub(crate) async fn create_database_view(
    &self,
    ctx: &Context<'_>,
    input: database::CreateDatabaseViewInput,
  ) -> Result<database::DatabaseViewObjectType> {
    database::create_database_view(ctx, input).await
  }

  pub(crate) async fn update_database_view(
    &self,
    ctx: &Context<'_>,
    input: database::UpdateDatabaseViewInput,
  ) -> Result<database::DatabaseViewObjectType> {
    database::update_database_view(ctx, input).await
  }

  pub(crate) async fn upsert_database_view_user_state(
    &self,
    ctx: &Context<'_>,
    input: database::UpsertDatabaseViewUserStateInput,
  ) -> Result<database::DatabaseViewUserStateObjectType> {
    database::upsert_database_view_user_state(ctx, input).await
  }

  pub(crate) async fn reset_database_view_user_state(
    &self,
    ctx: &Context<'_>,
    input: database::ResetDatabaseViewUserStateInput,
  ) -> Result<bool> {
    database::reset_database_view_user_state(ctx, input).await
  }

  pub(crate) async fn save_database_view_user_state(
    &self,
    ctx: &Context<'_>,
    input: database::SaveDatabaseViewUserStateInput,
  ) -> Result<database::DatabaseViewObjectType> {
    database::save_database_view_user_state(ctx, input).await
  }

  pub(crate) async fn delete_database_view(
    &self,
    ctx: &Context<'_>,
    input: database::DeleteDatabaseViewInput,
  ) -> Result<bool> {
    database::delete_database_view(ctx, input).await
  }

  pub(crate) async fn reorder_database_views(
    &self,
    ctx: &Context<'_>,
    input: database::ReorderDatabaseViewsInput,
  ) -> Result<Vec<database::DatabaseViewObjectType>> {
    database::reorder_database_views(ctx, input).await
  }

  pub(crate) async fn create_database_task_from_source(
    &self,
    ctx: &Context<'_>,
    input: database::CreateDatabaseTaskFromSourceInput,
  ) -> Result<database::DatabaseTaskCaptureResultObjectType> {
    database::create_database_task_from_source(ctx, input).await
  }

  pub(crate) async fn move_database_tasks(
    &self,
    ctx: &Context<'_>,
    input: database::DatabaseTaskMoveInput,
  ) -> Result<database::DatabaseTaskMoveResultObjectType> {
    database::move_database_tasks(ctx, input).await
  }

  pub(crate) async fn create_database_row(
    &self,
    ctx: &Context<'_>,
    input: database::CreateDatabaseRowInput,
  ) -> Result<database::DatabaseRowRecordObjectType> {
    database::create_database_row(ctx, input).await
  }

  pub(crate) async fn create_database_row_template(
    &self,
    ctx: &Context<'_>,
    input: database::CreateDatabaseRowTemplateInput,
  ) -> Result<database::DatabaseRowTemplateBindingObjectType> {
    database::create_database_row_template(ctx, input).await
  }

  pub(crate) async fn update_database_row_template(
    &self,
    ctx: &Context<'_>,
    input: database::UpdateDatabaseRowTemplateInput,
  ) -> Result<database::DatabaseRowTemplateBindingObjectType> {
    database::update_database_row_template(ctx, input).await
  }

  pub(crate) async fn delete_database_row_template(
    &self,
    ctx: &Context<'_>,
    input: database::DeleteDatabaseRowTemplateInput,
  ) -> Result<bool> {
    database::delete_database_row_template(ctx, input).await
  }

  pub(crate) async fn create_database_row_from_template(
    &self,
    ctx: &Context<'_>,
    input: database::CreateDatabaseRowFromTemplateInput,
  ) -> Result<database::DatabaseRowRecordObjectType> {
    database::create_database_row_from_template(ctx, input).await
  }

  pub(crate) async fn update_database_row_title(
    &self,
    ctx: &Context<'_>,
    input: database::UpdateDatabaseRowTitleInput,
  ) -> Result<database::DatabaseCellValueObjectType> {
    database::update_database_row_title(ctx, input).await
  }

  pub(crate) async fn update_database_row_position(
    &self,
    ctx: &Context<'_>,
    input: database::UpdateDatabaseRowPositionInput,
  ) -> Result<database::DatabaseRowRecordObjectType> {
    database::update_database_row_position(ctx, input).await
  }

  pub(crate) async fn update_database_cell_value(
    &self,
    ctx: &Context<'_>,
    input: database::UpdateDatabaseCellValueInput,
  ) -> Result<database::DatabaseCellValueObjectType> {
    database::update_database_cell_value(ctx, input).await
  }

  pub(crate) async fn clear_database_cell_value(
    &self,
    ctx: &Context<'_>,
    input: database::ClearDatabaseCellValueInput,
  ) -> Result<database::DatabaseCellRevisionObjectType> {
    database::clear_database_cell_value(ctx, input).await
  }

  pub(crate) async fn delete_database_row(
    &self,
    ctx: &Context<'_>,
    input: database::DeleteDatabaseRowInput,
  ) -> Result<bool> {
    database::delete_database_row(ctx, input).await
  }

  // P-DB-26: bulk operation mutations. The underlying service methods are
  // atomic; per-row diagnostics surface in the returned
  // `DatabaseBulkOperationResultObjectType`.
  pub(crate) async fn bulk_set_database_cell_value(
    &self,
    ctx: &Context<'_>,
    input: database::BulkSetDatabaseCellValueInput,
  ) -> Result<database::DatabaseBulkOperationResultObjectType> {
    database::bulk_set_database_cell_value(ctx, input).await
  }

  pub(crate) async fn bulk_clear_database_cell_value(
    &self,
    ctx: &Context<'_>,
    input: database::BulkClearDatabaseCellValueInput,
  ) -> Result<database::DatabaseBulkOperationResultObjectType> {
    database::bulk_clear_database_cell_value(ctx, input).await
  }

  pub(crate) async fn bulk_apply_database_cell_patches(
    &self,
    ctx: &Context<'_>,
    input: database::BulkApplyDatabaseCellPatchesInput,
  ) -> Result<database::DatabaseBulkOperationResultObjectType> {
    database::bulk_apply_database_cell_patches(ctx, input).await
  }

  pub(crate) async fn bulk_delete_database_rows(
    &self,
    ctx: &Context<'_>,
    input: database::BulkDeleteDatabaseRowsInput,
  ) -> Result<database::DatabaseBulkOperationResultObjectType> {
    database::bulk_delete_database_rows(ctx, input).await
  }

  pub(crate) async fn bulk_restore_database_rows(
    &self,
    ctx: &Context<'_>,
    input: database::BulkRestoreDatabaseRowsInput,
  ) -> Result<database::DatabaseBulkOperationResultObjectType> {
    database::bulk_restore_database_rows(ctx, input).await
  }

  pub(crate) async fn bulk_update_database_row_positions(
    &self,
    ctx: &Context<'_>,
    input: database::BulkUpdateDatabaseRowPositionsInput,
  ) -> Result<database::DatabaseBulkOperationResultObjectType> {
    database::bulk_update_database_row_positions(ctx, input).await
  }

  pub(crate) async fn preview_database_csv_import(
    &self,
    ctx: &Context<'_>,
    file: Upload,
    input: database::PreviewDatabaseCsvImportInput,
  ) -> Result<database::DatabaseCsvPreviewObjectType> {
    database::preview_database_csv_import(ctx, file, input).await
  }

  pub(crate) async fn import_database_csv(
    &self,
    ctx: &Context<'_>,
    file: Upload,
    input: database::ImportDatabaseCsvInput,
  ) -> Result<database::DatabaseCsvImportResultObjectType> {
    database::import_database_csv(ctx, file, input).await
  }

  pub(crate) async fn preview_database_json_import(
    &self,
    ctx: &Context<'_>,
    file: Upload,
    input: database::PreviewDatabaseJsonImportInput,
  ) -> Result<database::DatabaseJsonPreviewObjectType> {
    database::preview_database_json_import(ctx, file, input).await
  }

  pub(crate) async fn import_database_json(
    &self,
    ctx: &Context<'_>,
    file: Upload,
    input: database::ImportDatabaseJsonInput,
  ) -> Result<database::DatabaseJsonImportResultObjectType> {
    database::import_database_json(ctx, file, input).await
  }

  pub(crate) async fn preview_database_notion_import(
    &self,
    ctx: &Context<'_>,
    file: Upload,
    input: database::PreviewDatabaseJsonImportInput,
  ) -> Result<database::DatabaseJsonPreviewObjectType> {
    database::preview_database_notion_import(ctx, file, input).await
  }

  pub(crate) async fn import_database_notion(
    &self,
    ctx: &Context<'_>,
    file: Upload,
    input: database::ImportDatabaseJsonInput,
  ) -> Result<database::DatabaseJsonImportResultObjectType> {
    database::import_database_notion(ctx, file, input).await
  }

  pub(crate) async fn export_database_csv(
    &self,
    ctx: &Context<'_>,
    input: database::ExportDatabaseCsvInput,
  ) -> Result<database::DatabaseCsvExportObjectType> {
    database::export_database_csv(ctx, input).await
  }

  /// P-DB-27: save (or update) a CSV mapping template. Saving under
  /// an existing name creates a new revision.
  pub(crate) async fn save_database_csv_mapping_template(
    &self,
    ctx: &Context<'_>,
    input: database::SaveDatabaseCsvMappingTemplateInput,
  ) -> Result<database::DatabaseCsvMappingTemplateObjectType> {
    database::save_database_csv_mapping_template(ctx, input).await
  }

  /// P-DB-27: load the current revision of a saved CSV mapping
  /// template by name. Returns `null` if no template exists under
  /// that name.
  pub(crate) async fn load_database_csv_mapping_template(
    &self,
    ctx: &Context<'_>,
    input: database::LoadDatabaseCsvMappingTemplateInput,
  ) -> Result<Option<database::DatabaseCsvMappingTemplateObjectType>> {
    database::load_database_csv_mapping_template(ctx, input).await
  }

  /// P-DB-27: delete every revision of a saved CSV mapping
  /// template by name. Returns whether at least one revision was
  /// removed.
  pub(crate) async fn delete_database_csv_mapping_template(
    &self,
    ctx: &Context<'_>,
    input: database::DeleteDatabaseCsvMappingTemplateInput,
  ) -> Result<bool> {
    database::delete_database_csv_mapping_template(ctx, input).await
  }

  pub(crate) async fn export_database_json(
    &self,
    ctx: &Context<'_>,
    input: database::ExportDatabaseJsonInput,
  ) -> Result<database::DatabaseJsonExportObjectType> {
    database::export_database_json(ctx, input).await
  }

  /// Create and attach a normal workspace document as optional Row content.
  pub(crate) async fn create_database_row_content_document(
    &self,
    ctx: &Context<'_>,
    input: database::CreateDatabaseRowContentDocumentInput,
  ) -> Result<database::DatabaseRowRecordObjectType> {
    database::create_database_row_content_document(ctx, input).await
  }

  /// Attach an existing readable document as optional Row content.
  pub(crate) async fn attach_database_row_content_document(
    &self,
    ctx: &Context<'_>,
    input: database::AttachDatabaseRowContentDocumentInput,
  ) -> Result<database::DatabaseRowRecordObjectType> {
    database::attach_database_row_content_document(ctx, input).await
  }

  /// Detach optional Row content without deleting the document.
  pub(crate) async fn detach_database_row_content_document(
    &self,
    ctx: &Context<'_>,
    input: database::DetachDatabaseRowContentDocumentInput,
  ) -> Result<database::DatabaseRowRecordObjectType> {
    database::detach_database_row_content_document(ctx, input).await
  }

  /// Atomically unlink and permanently delete an owned `database_row` content document.
  pub(crate) async fn delete_database_row_content_document(
    &self,
    ctx: &Context<'_>,
    input: database::DeleteDatabaseRowContentDocumentInput,
  ) -> Result<database::DatabaseRowRecordObjectType> {
    database::delete_database_row_content_document(ctx, input).await
  }

  /// Atomically promote an owned `database_row` content document into a standalone `content` document.
  pub(crate) async fn promote_database_row_content_document(
    &self,
    ctx: &Context<'_>,
    input: database::PromoteDatabaseRowContentDocumentInput,
  ) -> Result<database::DatabaseRowRecordObjectType> {
    database::promote_database_row_content_document(ctx, input).await
  }
}
