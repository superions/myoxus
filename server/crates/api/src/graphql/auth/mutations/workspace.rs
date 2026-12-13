// SPDX-License-Identifier: AGPL-3.0-or-later
//! Workspace lifecycle, member, invite, content-operation, import, permanent-delete, and template GraphQL mutation handlers.

use async_graphql::{Context, ID, Result, Upload};
use chrono::Utc;
use tracing::{info, instrument, warn};
use uuid::Uuid;

use myoxus_application::audit::{AuditActor, AuditCategory, AuditEvent, AuditTarget};
use myoxus_application::auth::AuthError;
use myoxus_application::doc::{PermanentDeleteMode, PermanentDeleteRequest};
use myoxus_application::metrics::MetricsCategory;
use myoxus_application::permission::{AccessController, DocResource, WorkspaceResource};
use myoxus_application::workspace::{UserWorkspaceSettingsInput, workspace_invite_url};
use myoxus_domain::document_key::DocumentKey;
use myoxus_domain::entities::WorkspaceRole as WorkspaceRoleModel;
use myoxus_domain::permission::{DocAction, WorkspaceAction};

use crate::graphql::utils::{map_gql_error, require_session};

use super::super::{
  DeleteDocumentPermanentlyInput, DeleteDocumentsPermanentlyInput, DeleteDocumentsPermanentlyPayload,
  EmptyWorkspaceTrashInput, InviteLinkType, InviteResult, UpdateWorkspaceInput, WorkspaceInviteLinkExpireTime,
  WorkspaceInviteLinkType, WorkspaceRole, WorkspaceType, database,
};
use super::helpers::{
  map_delete_summary, map_workspace_import_result, parse_workspace_import_id, record_permanent_delete_audit,
  validate_workspace_import_manifest, workspace_import_service,
};

#[instrument(skip_all)]
pub(super) async fn workspace_content_preflight(
  ctx: &Context<'_>,
  input: super::super::WorkspaceContentPreflightInput,
) -> Result<super::super::WorkspaceContentPreflightType> {
  let (state, snapshot) = require_session(ctx).await?;
  let service = state
    .workspace_content_control_service()
    .ok_or_else(|| async_graphql::Error::new("workspace content operations are unavailable"))?;
  let (idempotency_id, request) = input
    .into_request(snapshot.user.id)
    .map_err(super::super::workspace_content_operation::map_workspace_content_error)?;
  let result = service
    .preflight(snapshot.user.id, idempotency_id, request)
    .await
    .map_err(super::super::workspace_content_operation::map_workspace_content_error)?;
  super::super::WorkspaceContentPreflightType::from_result(result, None)
    .map_err(super::super::workspace_content_operation::map_workspace_content_error)
}

#[instrument(skip_all)]
pub(super) async fn execute_workspace_content_operation(
  ctx: &Context<'_>,
  input: super::super::WorkspaceContentExecuteInput,
) -> Result<super::super::WorkspaceContentOperationType> {
  let (state, snapshot) = require_session(ctx).await?;
  let service = state
    .workspace_content_control_service()
    .ok_or_else(|| async_graphql::Error::new("workspace content operations are unavailable"))?;
  let confirmations = input
    .confirmations
    .into_iter()
    .map(super::super::WorkspaceContentConfirmationInput::into_domain)
    .collect::<myoxus_application::auth::AuthResult<Vec<_>>>()
    .inspect_err(|error| {
      if let AuthError::InvalidInput(value) = error
        && let Some(cause) = myoxus_domain::workspace_content_operation::WorkspaceContentErrorCode::parse(value)
      {
        tracing::error!(operation_id = %input.operation_id, phase = "request_validation",
          cause = cause.as_str(), error_kind = "confirmation_invalid",
          "workspace_content.request_rejected");
      }
    })
    .map_err(super::super::workspace_content_operation::map_workspace_content_error)?;
  service
    .execute(input.operation_id, snapshot.user.id, input.revision, confirmations)
    .await
    .map_err(super::super::workspace_content_operation::map_workspace_content_error)?;
  service
    .status(input.operation_id, snapshot.user.id)
    .await
    .map(super::super::WorkspaceContentOperationType::from_projection)
    .map_err(super::super::workspace_content_operation::map_workspace_content_error)
}

#[instrument(skip_all)]
pub(super) async fn cancel_workspace_content_operation(
  ctx: &Context<'_>,
  operation_id: Uuid,
) -> Result<super::super::WorkspaceContentOperationType> {
  let (state, snapshot) = require_session(ctx).await?;
  let service = state
    .workspace_content_control_service()
    .ok_or_else(|| async_graphql::Error::new("workspace content operations are unavailable"))?;
  service
    .cancel(operation_id, snapshot.user.id)
    .await
    .map_err(super::super::workspace_content_operation::map_workspace_content_error)?;
  service
    .status(operation_id, snapshot.user.id)
    .await
    .map(super::super::WorkspaceContentOperationType::from_projection)
    .map_err(super::super::workspace_content_operation::map_workspace_content_error)
}

#[instrument(skip_all)]
pub(super) async fn retry_workspace_content_operation(
  ctx: &Context<'_>,
  operation_id: Uuid,
) -> Result<super::super::WorkspaceContentOperationType> {
  let (state, snapshot) = require_session(ctx).await?;
  let service = state
    .workspace_content_control_service()
    .ok_or_else(|| async_graphql::Error::new("workspace content operations are unavailable"))?;
  service
    .retry(operation_id, snapshot.user.id)
    .await
    .map_err(super::super::workspace_content_operation::map_workspace_content_error)?;
  service
    .status(operation_id, snapshot.user.id)
    .await
    .map(super::super::WorkspaceContentOperationType::from_projection)
    .map_err(super::super::workspace_content_operation::map_workspace_content_error)
}

#[instrument(skip_all)]
pub(super) async fn undo_workspace_content_operation(
  ctx: &Context<'_>,
  origin_operation_id: Uuid,
  idempotency_id: Uuid,
) -> Result<super::super::WorkspaceContentPreflightType> {
  let (state, snapshot) = require_session(ctx).await?;
  let service = state
    .workspace_content_control_service()
    .ok_or_else(|| async_graphql::Error::new("workspace content operations are unavailable"))?;
  let result = service
    .undo_preflight(snapshot.user.id, origin_operation_id, idempotency_id)
    .await
    .map_err(super::super::workspace_content_operation::map_workspace_content_error)?;
  super::super::WorkspaceContentPreflightType::from_result(result, Some(origin_operation_id))
    .map_err(super::super::workspace_content_operation::map_workspace_content_error)
}

#[allow(clippy::too_many_arguments)]
#[instrument(skip_all)]
pub(super) async fn create_workspace_import_upload(
  ctx: &Context<'_>,
  source_size_bytes: i64,
  source_hash: String,
  parts: Vec<super::super::WorkspaceImportPartManifestInput>,
  source_format: Option<super::super::WorkspaceImportSourceFormatInput>,
  target_mode: Option<super::super::WorkspaceImportTargetModeInput>,
  target_workspace_id: Option<ID>,
  target_folder_id: Option<String>,
  placement_mode: Option<super::super::WorkspaceImportPlacementModeInput>,
) -> Result<super::super::WorkspaceImportUploadType> {
  let (state, snapshot) = require_session(ctx).await?;
  let service = state
    .workspace_import_service()
    .ok_or_else(|| async_graphql::Error::new("workspace import service is not configured"))?;
  let policy = service.current_policy().await;
  validate_workspace_import_manifest(source_size_bytes, &source_hash, &parts, policy.limits.max_upload_bytes)
    .map_err(map_gql_error)?;
  let parsed_target_workspace_id = target_workspace_id
    .map(|id| {
      Uuid::parse_str(id.as_str())
        .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid targetWorkspaceId".into())))
    })
    .transpose()?;
  let upload = service
    .create_upload_with_options(
      snapshot.user.id,
      myoxus_application::workspace_import::CreateWorkspaceImportUploadOptions {
        selected_format: source_format.map(Into::into),
        target_mode: target_mode.map(Into::into).unwrap_or_default(),
        target_workspace_id: parsed_target_workspace_id,
        target_folder_id,
        placement_mode: placement_mode.map(Into::into).unwrap_or_default(),
      },
    )
    .await
    .map_err(map_gql_error)?;
  let ttl = (upload.expires_at - Utc::now()).num_seconds().clamp(1, 3_600) as u64;
  let signed_parts = parts
    .into_iter()
    .map(|part| {
      let upload_url = state
        .blob()
        .create_signed_workspace_import_part_upload_url(
          "/api/workspace-import/upload-part",
          snapshot.user.id,
          upload.import_id,
          part.part_number,
          part.size_bytes,
          &part.content_hash,
          ttl,
        )
        .map_err(map_gql_error)?;
      Ok(super::super::WorkspaceImportPartUploadType {
        part_number: part.part_number,
        size_bytes: part.size_bytes,
        content_hash: part.content_hash,
        upload_url,
      })
    })
    .collect::<Result<Vec<_>>>()?;
  Ok(super::super::WorkspaceImportUploadType {
    workspace_import_id: ID(upload.import_id.to_string()),
    part_size_bytes: myoxus_application::workspace_import::WORKSPACE_IMPORT_PART_BYTES as i64,
    expires_at: upload.expires_at,
    parts: signed_parts,
  })
}

#[instrument(skip_all)]
pub(super) async fn complete_workspace_import_upload(
  ctx: &Context<'_>,
  workspace_import_id: ID,
  source_size_bytes: i64,
  source_hash: String,
) -> Result<super::super::WorkspaceImportType> {
  let (state, snapshot) = require_session(ctx).await?;
  let import_id = parse_workspace_import_id(&workspace_import_id)?;
  let service = workspace_import_service(&state)?;
  let record = service
    .complete_upload(snapshot.user.id, import_id, source_size_bytes, &source_hash)
    .await
    .map_err(map_gql_error)?;
  map_workspace_import_result(record)
}

#[instrument(skip_all)]
pub(super) async fn retry_workspace_import_cleanup(
  ctx: &Context<'_>,
  workspace_import_id: ID,
) -> Result<super::super::WorkspaceImportType> {
  let (state, snapshot) = require_session(ctx).await?;
  if !snapshot.user.is_admin {
    return Err(map_gql_error(AuthError::ActionForbidden));
  }
  let import_id = parse_workspace_import_id(&workspace_import_id)?;
  let record = workspace_import_service(&state)?
    .retry_cleanup(import_id)
    .await
    .map_err(map_gql_error)?;
  state
    .audit_recorder()
    .record(AuditEvent::mutation(
      "workspace_import.cleanup.retry",
      AuditCategory::Workspace,
      Some(AuditTarget::entity("workspace_import", import_id, None::<String>)),
      AuditActor::user(snapshot.user.id, Some(snapshot.user.email.clone())),
      None,
      Some(serde_json::json!({ "status": record.status.as_str() })),
    ))
    .await;
  map_workspace_import_result(record)
}

#[instrument(skip_all)]
pub(super) async fn delete_document_permanently(
  ctx: &Context<'_>,
  input: DeleteDocumentPermanentlyInput,
) -> Result<DeleteDocumentsPermanentlyPayload> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(input.workspace_id.as_str()).map_err(|_| "Invalid workspace id")?;
  let document_key = DocumentKey::parse(input.doc_id.clone()).map_err(|e| map_gql_error(AuthError::InvalidInput(e)))?;
  let doc_id = state
    .doc()
    .resolve_document_key(
      workspace_uuid,
      myoxus_application::doc::DocSpaceKind::Workspace,
      &document_key,
    )
    .await
    .map_err(map_gql_error)?
    .unwrap_or(Uuid::nil());

  state
    .permission_service()
    .assert(
      &DocResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
        doc_id,
      },
      DocAction::Delete,
    )
    .await
    .map_err(map_gql_error)?;

  let summary = state
    .doc()
    .permanently_delete_documents(PermanentDeleteRequest {
      workspace_id: workspace_uuid,
      actor_user_id: Some(snapshot.user.id),
      mode: PermanentDeleteMode::SelectedDocs,
      doc_ids: vec![input.doc_id],
    })
    .await
    .map_err(map_gql_error)?;
  state.metrics().record(
    MetricsCategory::Doc,
    "doc_deleted_permanent",
    &[("source", "graphql"), ("mode", "single")],
  );
  record_permanent_delete_audit(
    state.as_ref(),
    snapshot.user.id,
    Some(snapshot.user.email),
    workspace_uuid,
    "single",
    &summary,
  )
  .await;
  crate::websocket::publish_workspace_doc_deletions(state.as_ref(), workspace_uuid, &summary).await;
  Ok(map_delete_summary(summary))
}

#[instrument(skip_all)]
pub(super) async fn delete_documents_permanently(
  ctx: &Context<'_>,
  input: DeleteDocumentsPermanentlyInput,
) -> Result<DeleteDocumentsPermanentlyPayload> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(input.workspace_id.as_str()).map_err(|_| "Invalid workspace id")?;
  if input.doc_ids.is_empty() {
    return Err(map_gql_error(AuthError::InvalidInput(
      "docIds must not be empty".to_string(),
    )));
  }

  for external_id in &input.doc_ids {
    let document_key =
      DocumentKey::parse(external_id.clone()).map_err(|e| map_gql_error(AuthError::InvalidInput(e)))?;
    let doc_id = state
      .doc()
      .resolve_document_key(
        workspace_uuid,
        myoxus_application::doc::DocSpaceKind::Workspace,
        &document_key,
      )
      .await
      .map_err(map_gql_error)?
      .unwrap_or(Uuid::nil());
    state
      .permission_service()
      .assert(
        &DocResource {
          user_id: snapshot.user.id,
          workspace_id: workspace_uuid,
          doc_id,
        },
        DocAction::Delete,
      )
      .await
      .map_err(map_gql_error)?;
  }

  let summary = state
    .doc()
    .permanently_delete_documents(PermanentDeleteRequest {
      workspace_id: workspace_uuid,
      actor_user_id: Some(snapshot.user.id),
      mode: PermanentDeleteMode::SelectedDocs,
      doc_ids: input.doc_ids,
    })
    .await
    .map_err(map_gql_error)?;
  state.metrics().record(
    MetricsCategory::Doc,
    "doc_deleted_permanent",
    &[("source", "graphql"), ("mode", "bulk")],
  );
  record_permanent_delete_audit(
    state.as_ref(),
    snapshot.user.id,
    Some(snapshot.user.email),
    workspace_uuid,
    "bulk",
    &summary,
  )
  .await;
  crate::websocket::publish_workspace_doc_deletions(state.as_ref(), workspace_uuid, &summary).await;
  Ok(map_delete_summary(summary))
}

#[instrument(skip_all)]
pub(super) async fn empty_workspace_trash(
  ctx: &Context<'_>,
  input: EmptyWorkspaceTrashInput,
) -> Result<DeleteDocumentsPermanentlyPayload> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(input.workspace_id.as_str()).map_err(|_| "Invalid workspace id")?;

  state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
      },
      WorkspaceAction::CreateDoc,
    )
    .await
    .map_err(map_gql_error)?;

  let summary = state
    .doc()
    .permanently_delete_documents(PermanentDeleteRequest {
      workspace_id: workspace_uuid,
      actor_user_id: Some(snapshot.user.id),
      mode: PermanentDeleteMode::AllTrashed,
      doc_ids: input.client_visible_doc_ids.unwrap_or_default(),
    })
    .await
    .map_err(map_gql_error)?;
  state.metrics().record(
    MetricsCategory::Doc,
    "doc_deleted_permanent",
    &[("source", "graphql"), ("mode", "empty_trash")],
  );
  record_permanent_delete_audit(
    state.as_ref(),
    snapshot.user.id,
    Some(snapshot.user.email),
    workspace_uuid,
    "empty_trash",
    &summary,
  )
  .await;
  crate::websocket::publish_workspace_doc_deletions(state.as_ref(), workspace_uuid, &summary).await;
  Ok(map_delete_summary(summary))
}

#[instrument(skip_all)]
pub(super) async fn create_workspace(
  ctx: &Context<'_>,
  init: Option<Upload>,
  input: Option<super::super::CreateWorkspaceInput>,
) -> Result<WorkspaceType> {
  let (state, snapshot) = require_session(ctx).await?;
  let session_user_exists = state
    .auth()
    .get_user_by_id(snapshot.user.id)
    .await
    .map_err(map_gql_error)?
    .is_some();
  if !session_user_exists {
    state.auth().sign_out(snapshot.session.id).await.ok();
    return Err(map_gql_error(AuthError::AuthenticationRequired));
  }
  if let Some(input) = input {
    if init.is_some() {
      return Err(map_gql_error(AuthError::InvalidInput(
        "init and input cannot be combined".into(),
      )));
    }
    let request_id = Uuid::parse_str(input.request_id.as_str())
      .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid requestId".into())))?;
    // Confirmation freezes the prepared locale. Resolving a mutable account
    // default again on replay would change the same request's fingerprint.
    if input.project.as_ref().is_some_and(|project| project.locale.is_none()) {
      return Err(map_gql_error(AuthError::InvalidInput(
        "confirmed Project setup requires its prepared locale".into(),
      )));
    }
    let confirmation = input.assistant_confirmation;
    let project = database::workspace_project_input(&state, snapshot.user.id, input.project).await?;
    let setup = database::workspace_setup_input(input.setup)?;
    let outcome = state
      .workspace()
      .create_workspace_starter(
        snapshot.user.id,
        myoxus_application::workspace::WorkspaceStarterInput {
          request_id,
          name: input.name,
          initial_content: myoxus_application::workspace::WorkspaceInitialContent::Empty,
          assistance_mode: input.assistance_mode.into(),
          package: confirmation.identity.into(),
          answers: super::super::database::package_answers(confirmation.answers.0)?,
          plan_digest: confirmation.plan_digest,
          project,
          setup,
          admission_confirmation: input.admission_confirmation,
        },
        state.assistant_packages().as_deref(),
        state.auth(),
      )
      .await
      .map_err(super::super::workspace::map_workspace_starter_error)?;
    let creation = super::super::WorkspaceCreationResultType::try_from(&outcome)?;
    let mut result: WorkspaceType = outcome.allocation.workspace.into();
    result.creation = Some(creation);
    return Ok(result);
  }
  let mut init_data = None;
  if let Some(upload) = init {
    let u = upload.value(ctx)?;
    use std::io::Read;
    let mut buffer = Vec::new();
    let mut file = u.content;
    file.read_to_end(&mut buffer).map_err(|e| {
      tracing::error!(user_id = %snapshot.user.id, error = %e, "failed to read workspace init upload content");
      map_gql_error(AuthError::Storage(e.to_string()))
    })?;
    init_data = Some(buffer);
  }
  let w = state
    .workspace()
    .create_workspace(snapshot.user.id, None, init_data)
    .await
    .map_err(map_gql_error)?;
  info!(user_id = %snapshot.user.id, workspace_id = %w.id, "successfully created workspace via graphql");
  state.metrics().record(
    MetricsCategory::Workspace,
    "workspace_created",
    &[("source", "graphql")],
  );
  Ok(w.into())
}

#[instrument(skip_all)]
pub(super) async fn update_workspace(ctx: &Context<'_>, input: UpdateWorkspaceInput) -> Result<WorkspaceType> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_id = Uuid::parse_str(&input.id).map_err(|_| "Invalid id")?;
  let w = state
    .workspace_settings_service()
    .update(
      snapshot.user.id,
      workspace_id,
      UserWorkspaceSettingsInput {
        overview: input
          .overview
          .map(|value| value.into_patch(workspace_id))
          .transpose()
          .map_err(map_gql_error)?,
        name: input.name,
        description: input.description,
        public: input.public,
        enable_ai: input.enable_ai,
        enable_sharing: input.enable_sharing,
        enable_url_preview: input.enable_url_preview,
        enable_doc_embedding: input.enable_doc_embedding,
        ..Default::default()
      },
    )
    .await
    .map_err(map_gql_error)?;
  info!(user_id = %snapshot.user.id, workspace_id = %w.id, "successfully updated workspace via graphql");
  state
    .metrics()
    .record(MetricsCategory::Workspace, "workspace_updated", &[]);
  Ok(w.into())
}

#[instrument(skip_all)]
pub(super) async fn create_overview_document(
  ctx: &Context<'_>,
  workspace_id: String,
  folder_id: Option<String>,
) -> Result<super::super::WorkspaceOverviewMutationResult> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_id = Uuid::parse_str(&workspace_id).map_err(|_| "Invalid workspaceId")?;
  let lifecycle = state
    .workspace_overview_lifecycle_service()
    .ok_or_else(|| map_gql_error(AuthError::Storage("workspace overview lifecycle unavailable".into())))?;
  let (overview, overview_revision) = lifecycle
    .create_overview_document(snapshot.user.id, workspace_id, folder_id.as_deref())
    .await
    .map_err(map_gql_error)?;
  state.resource_updates.wake(workspace_id);
  crate::document_broadcast_outbox::wake_workspace_doc_broadcast_consumer(state.clone());
  let published = overview.public_mode.is_some();
  Ok(super::super::WorkspaceOverviewMutationResult {
    overview: overview.into(),
    published,
    overview_revision,
  })
}

#[instrument(skip_all)]
pub(super) async fn delete_overview_document(
  ctx: &Context<'_>,
  workspace_id: String,
  folder_id: Option<String>,
) -> Result<super::super::DeleteOverviewDocumentResult> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_id = Uuid::parse_str(&workspace_id).map_err(|_| "Invalid workspaceId")?;
  let lifecycle = state
    .workspace_overview_lifecycle_service()
    .ok_or_else(|| map_gql_error(AuthError::Storage("workspace overview lifecycle unavailable".into())))?;
  let result = lifecycle
    .delete_overview_document(snapshot.user.id, workspace_id, folder_id.as_deref())
    .await
    .map_err(map_gql_error)?;
  state.resource_updates.wake(workspace_id);
  crate::document_broadcast_outbox::wake_workspace_doc_broadcast_consumer(state.clone());
  Ok(super::super::DeleteOverviewDocumentResult {
    deleted: true,
    deleted_doc_id: result.deleted_doc_id.to_string(),
    deleted_external_id: result.deleted_doc_external_id,
    overview_revision: result.overview_revision,
  })
}

#[instrument(skip_all)]
pub(super) async fn set_overview_publication(
  ctx: &Context<'_>,
  workspace_id: String,
  folder_id: Option<String>,
  published: bool,
) -> Result<super::super::WorkspaceOverviewMutationResult> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_id = Uuid::parse_str(&workspace_id).map_err(|_| "Invalid workspaceId")?;
  let lifecycle = state
    .workspace_overview_lifecycle_service()
    .ok_or_else(|| map_gql_error(AuthError::Storage("workspace overview lifecycle unavailable".into())))?;
  let (overview, overview_revision) = lifecycle
    .set_overview_publication(snapshot.user.id, workspace_id, folder_id.as_deref(), published)
    .await
    .map_err(map_gql_error)?;
  let is_published = overview.public_mode.is_some();
  Ok(super::super::WorkspaceOverviewMutationResult {
    overview: overview.into(),
    published: is_published,
    overview_revision,
  })
}

#[instrument(skip_all)]
pub(super) async fn delete_folder(
  ctx: &Context<'_>,
  workspace_id: String,
  folder_id: String,
) -> Result<super::super::DeleteFolderResult> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_id = Uuid::parse_str(&workspace_id).map_err(|_| "Invalid workspaceId")?;
  let lifecycle = state
    .workspace_overview_lifecycle_service()
    .ok_or_else(|| map_gql_error(AuthError::Storage("workspace overview lifecycle unavailable".into())))?;
  let result = lifecycle
    .delete_folder(snapshot.user.id, workspace_id, &folder_id)
    .await
    .map_err(map_gql_error)?;
  state.resource_updates.wake(workspace_id);
  crate::document_broadcast_outbox::wake_workspace_doc_broadcast_consumer(state.clone());
  Ok(super::super::DeleteFolderResult {
    deleted_ids: result.deleted_ids,
    deleted_folder_ids: result.deleted_folder_ids,
    soft_deleted_overview_doc_ids: result
      .soft_deleted_overview_doc_ids
      .into_iter()
      .map(|id| id.to_string())
      .collect(),
    overview_revision: result.overview_revision,
  })
}

#[instrument(skip_all)]
pub(super) async fn delete_workspace(ctx: &Context<'_>, id: String) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_id = Uuid::parse_str(&id).map_err(|_| "Invalid id")?;
  let pc = state.permission_service();
  pc.assert(
    &WorkspaceResource {
      user_id: snapshot.user.id,
      workspace_id,
    },
    WorkspaceAction::Delete,
  )
  .await
  .map_err(map_gql_error)?;

  // This is trash, not permanent deletion: retain blob metadata and bytes
  // so administrative lifecycle recovery restores the same content.
  state
    .workspace()
    .delete_workspace(workspace_id)
    .await
    .map_err(map_gql_error)?;

  state.metrics().record(
    MetricsCategory::Workspace,
    "workspace_deleted",
    &[("source", "graphql")],
  );
  info!(user_id = %snapshot.user.id, workspace_id = %workspace_id, "successfully trashed workspace via graphql");

  Ok(true)
}

#[instrument(skip_all)]
pub(super) async fn invite_members(
  ctx: &Context<'_>,
  workspace_id: String,
  emails: Vec<String>,
) -> Result<Vec<InviteResult>> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id).map_err(|_| "Invalid id")?;

  let pc = state.permission_service();
  pc.assert(
    &WorkspaceResource {
      user_id: snapshot.user.id,
      workspace_id: workspace_uuid,
    },
    WorkspaceAction::UsersManage,
  )
  .await
  .map_err(map_gql_error)?;

  let invite_results = state
    .workspace()
    .invite_members(
      workspace_uuid,
      snapshot.user.id,
      emails.clone(),
      state.auth().store.clone(),
    )
    .await
    .map_err(map_gql_error)?;

  let mut results = Vec::new();
  let mut sent_ok: u64 = 0;
  let mut sent_fail: u64 = 0;
  for (email, res) in emails.into_iter().zip(invite_results) {
    match res {
      Ok(m) => {
        sent_ok += 1;
        results.push(InviteResult {
          email,
          invite_id: m.invite_id.map(|id| id.to_string()),
          sent_success: true,
          error: None,
        });
      }
      Err(e) => {
        sent_fail += 1;
        warn!(email = %email, error = %e, "failed to invite member");
        results.push(InviteResult {
          email,
          invite_id: None,
          sent_success: false,
          error: Some(e.to_string()),
        });
      }
    }
  }
  if sent_ok > 0 {
    state.metrics().record_with(
      MetricsCategory::Workspace,
      "invite_sent",
      Default::default(),
      sent_ok as f64,
    );
  }
  if sent_fail > 0 {
    state.metrics().record_with(
      MetricsCategory::Workspace,
      "invite_failed",
      Default::default(),
      sent_fail as f64,
    );
  }
  Ok(results)
}

#[instrument(skip_all)]
pub(super) async fn invite_server_user_by_id(
  ctx: &Context<'_>,
  workspace_id: String,
  user_id: String,
  _role: Option<String>,
) -> Result<String> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id).map_err(|_| "Invalid workspace id")?;
  let target_user_id = Uuid::parse_str(&user_id).map_err(|_| "Invalid user id")?;

  let pc = state.permission_service();
  pc.assert(
    &WorkspaceResource {
      user_id: snapshot.user.id,
      workspace_id: workspace_uuid,
    },
    WorkspaceAction::UsersManage,
  )
  .await
  .map_err(map_gql_error)?;

  // Verify the target user exists.
  state
    .auth()
    .get_user_by_id(target_user_id)
    .await
    .map_err(map_gql_error)?
    .ok_or_else(|| map_gql_error(AuthError::InvalidInput("UserNotFound".to_string())))?;

  let member = state
    .workspace()
    .invite_member_by_id(workspace_uuid, snapshot.user.id, target_user_id)
    .await
    .map_err(map_gql_error)?;

  member
    .invite_id
    .map(|id| id.to_string())
    .ok_or_else(|| async_graphql::Error::new("Invitation ID missing"))
}

#[instrument(skip_all)]
pub(super) async fn accept_invite_by_id(ctx: &Context<'_>, workspace_id: String, invite_id: String) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id).map_err(|_| "Invalid id")?;
  let invite_uuid = Uuid::parse_str(&invite_id).map_err(|_| "Invalid invite id")?;

  let member = state
    .workspace()
    .get_member_by_invite_id(invite_uuid)
    .await
    .map_err(map_gql_error)?
    .ok_or_else(|| map_gql_error(AuthError::InvalidInput("InvalidInvitation".to_string())))?;
  if member.workspace_id != workspace_uuid {
    return Err(map_gql_error(AuthError::InvalidInput("InvalidInvitation".to_string())));
  }
  let result = state
    .workspace()
    .accept_invite_by_id(snapshot.user.id, invite_uuid)
    .await
    .map_err(map_gql_error)?;
  state
    .metrics()
    .record(MetricsCategory::Workspace, "invite_accepted", &[]);
  Ok(result)
}

#[instrument(skip_all)]
pub(super) async fn create_workspace_invite_link(
  ctx: &Context<'_>,
  workspace_id: String,
  expire_time: f64,
) -> Result<WorkspaceInviteLinkType> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id).map_err(|_| "Invalid id")?;

  let pc = state.permission_service();
  pc.assert(
    &WorkspaceResource {
      user_id: snapshot.user.id,
      workspace_id: workspace_uuid,
    },
    WorkspaceAction::UsersManage,
  )
  .await
  .map_err(map_gql_error)?;

  let link = state
    .workspace()
    .create_invite_link(workspace_uuid, snapshot.user.id, expire_time as i64)
    .await
    .map_err(map_gql_error)?;
  Ok(WorkspaceInviteLinkType {
    workspace_id,
    invite_id: link.token_hash,
    expire_time,
  })
}

#[instrument(skip_all)]
pub(super) async fn create_invite_link(
  ctx: &Context<'_>,
  workspace_id: String,
  expire_time: WorkspaceInviteLinkExpireTime,
) -> Result<InviteLinkType> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id).map_err(|_| "Invalid id")?;

  let pc = state.permission_service();
  pc.assert(
    &WorkspaceResource {
      user_id: snapshot.user.id,
      workspace_id: workspace_uuid,
    },
    WorkspaceAction::UsersManage,
  )
  .await
  .map_err(map_gql_error)?;

  let link = state
    .workspace()
    .create_invite_link(workspace_uuid, snapshot.user.id, expire_time.milliseconds())
    .await
    .map_err(map_gql_error)?;
  let server_origin = state.effective_config().await.server_origin();
  Ok(InviteLinkType {
    link: workspace_invite_url(&server_origin, &link.token_hash),
    expire_time: link.expires_at.unwrap_or_else(Utc::now),
  })
}

#[instrument(skip_all)]
pub(super) async fn revoke_workspace_invite_link(ctx: &Context<'_>, workspace_id: String) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id).map_err(|_| "Invalid id")?;

  let pc = state.permission_service();
  pc.assert(
    &WorkspaceResource {
      user_id: snapshot.user.id,
      workspace_id: workspace_uuid,
    },
    WorkspaceAction::UsersManage,
  )
  .await
  .map_err(map_gql_error)?;

  state
    .workspace()
    .revoke_invite_link(workspace_uuid)
    .await
    .map_err(map_gql_error)?;
  Ok(true)
}

#[instrument(skip_all)]
pub(super) async fn accept_workspace_invite(
  ctx: &Context<'_>,
  workspace_id: String,
  // `invite_id` carries the token_hash for join links.
  invite_id: String,
) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id).map_err(|_| "Invalid id")?;

  let link = state
    .workspace()
    .get_invite_link_by_token(&invite_id)
    .await
    .map_err(map_gql_error)?
    .ok_or_else(|| map_gql_error(AuthError::InvalidToken))?;
  if link.workspace_id != workspace_uuid {
    return Err(map_gql_error(AuthError::InvalidInput("InvalidInvitation".to_string())));
  }
  state
    .workspace()
    .accept_invite_by_link(snapshot.user.id, &invite_id)
    .await
    .map_err(map_gql_error)
}

#[instrument(skip_all)]
pub(super) async fn revoke_member(ctx: &Context<'_>, workspace_id: String, user_id: String) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id).map_err(|_| "Invalid id")?;
  let target_user_id = Uuid::parse_str(&user_id).map_err(|_| "Invalid user id")?;

  let required = state
    .workspace()
    .membership_mutation_action(workspace_uuid, snapshot.user.id, target_user_id, None)
    .await
    .map_err(map_gql_error)?;
  let pc = state.permission_service();
  pc.assert(
    &WorkspaceResource {
      user_id: snapshot.user.id,
      workspace_id: workspace_uuid,
    },
    required,
  )
  .await
  .map_err(map_gql_error)?;

  state
    .workspace()
    .revoke_member(workspace_uuid, target_user_id)
    .await
    .map_err(map_gql_error)
}

#[instrument(skip_all)]
pub(super) async fn leave_workspace(
  ctx: &Context<'_>,
  workspace_id: String,
  send_leave_mail: Option<bool>,
  workspace_name: Option<String>,
) -> Result<bool> {
  let _ = send_leave_mail;
  let _ = workspace_name;
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id).map_err(|_| "Invalid id")?;

  state
    .workspace()
    .leave_workspace(snapshot.user.id, workspace_uuid)
    .await
    .map_err(map_gql_error)
}

#[instrument(skip_all)]
pub(super) async fn grant_member(
  ctx: &Context<'_>,
  workspace_id: String,
  user_id: String,
  permission: WorkspaceRole,
) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id).map_err(|_| "Invalid id")?;
  let target_user_id = Uuid::parse_str(&user_id).map_err(|_| "Invalid user id")?;

  let role = match permission {
    WorkspaceRole::Owner => WorkspaceRoleModel::Owner,
    WorkspaceRole::Admin => WorkspaceRoleModel::Admin,
    WorkspaceRole::Manager => WorkspaceRoleModel::Manager,
    WorkspaceRole::Collaborator => WorkspaceRoleModel::Collaborator,
    WorkspaceRole::Commenter => WorkspaceRoleModel::Commenter,
    WorkspaceRole::Reader => WorkspaceRoleModel::Reader,
    WorkspaceRole::External => WorkspaceRoleModel::External,
  };

  let required = state
    .workspace()
    .membership_mutation_action(workspace_uuid, snapshot.user.id, target_user_id, Some(role))
    .await
    .map_err(map_gql_error)?;
  let pc = state.permission_service();
  pc.assert(
    &WorkspaceResource {
      user_id: snapshot.user.id,
      workspace_id: workspace_uuid,
    },
    required,
  )
  .await
  .map_err(map_gql_error)?;

  if role == WorkspaceRoleModel::Owner {
    return state
      .workspace()
      .transfer_ownership(workspace_uuid, snapshot.user.id, target_user_id)
      .await
      .map_err(map_gql_error);
  }
  state
    .workspace()
    .update_member_role(workspace_uuid, target_user_id, role)
    .await
    .map_err(map_gql_error)
}

#[instrument(skip_all)]
pub(super) async fn approve_member(ctx: &Context<'_>, workspace_id: String, user_id: String) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id).map_err(|_| "Invalid id")?;
  let target_user_id = Uuid::parse_str(&user_id).map_err(|_| "Invalid user id")?;

  let pc = state.permission_service();
  pc.assert(
    &WorkspaceResource {
      user_id: snapshot.user.id,
      workspace_id: workspace_uuid,
    },
    WorkspaceAction::UsersManage,
  )
  .await
  .map_err(map_gql_error)?;
  state
    .workspace()
    .approve_member(workspace_uuid, target_user_id)
    .await
    .map_err(map_gql_error)
}

#[instrument(skip_all)]
pub(super) async fn workspace_template_reconcile_slugs(
  ctx: &Context<'_>,
  workspace_id: String,
  locale: String,
  provision_sources: Option<bool>,
) -> Result<Vec<crate::graphql::template_registry::BuiltinReconcileEntryType>> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id).map_err(|_| "invalid workspace_id")?;
  let pc = state.permission_service();
  pc.assert(
    &WorkspaceResource {
      user_id: snapshot.user.id,
      workspace_id: workspace_uuid,
    },
    WorkspaceAction::Read,
  )
  .await
  .map_err(map_gql_error)?;

  let Some(service) = crate::graphql::template_registry::optional_template_registry(&state).await else {
    return Ok(vec![]);
  };
  if provision_sources.unwrap_or(false) {
    pc.assert(
      &WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
      },
      WorkspaceAction::CreateDoc,
    )
    .await
    .map_err(map_gql_error)?;
    let instances = service
      .reconcile_workspace_templates(workspace_uuid)
      .await
      .map_err(map_gql_error)?;
    if instances.iter().any(|instance| {
      instance.state == myoxus_domain::template_registry::InstanceState::Error
        || (instance.state == myoxus_domain::template_registry::InstanceState::Detached
          && instance.workspace_doc_key.is_none())
    }) {
      return Err(map_gql_error(AuthError::Storage(
        "assigned template sources could not be prepared".into(),
      )));
    }
  }
  let entries = service
    .query_builtin_reconcile_slugs(workspace_uuid, &locale)
    .await
    .map_err(map_gql_error)?;
  Ok(entries.into_iter().map(Into::into).collect())
}

#[instrument(skip_all)]
pub(super) async fn report_template_builder_applied(
  ctx: &Context<'_>,
  input: crate::graphql::template_registry::ReportBuilderAppliedInput,
) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&input.workspace_id).map_err(|_| "invalid workspace_id")?;
  let pc = state.permission_service();
  pc.assert(
    &WorkspaceResource {
      user_id: snapshot.user.id,
      workspace_id: workspace_uuid,
    },
    WorkspaceAction::CreateDoc,
  )
  .await
  .map_err(map_gql_error)?;

  let Some(service) = crate::graphql::template_registry::optional_template_registry(&state).await else {
    return Ok(false);
  };
  let document_key = input
    .doc_id
    .as_deref()
    .ok_or_else(|| map_gql_error(AuthError::InvalidInput("doc_id is required".to_string())))?;
  let workspace_doc_id = crate::graphql::utils::resolve_doc_id(&state, workspace_uuid, document_key).await?;
  pc.assert(
    &DocResource {
      user_id: snapshot.user.id,
      workspace_id: workspace_uuid,
      doc_id: workspace_doc_id,
    },
    DocAction::Update,
  )
  .await
  .map_err(map_gql_error)?;
  service
    .report_builder_applied(
      workspace_uuid,
      &input.slug,
      &input.applied_hash,
      &input.locale,
      Some(document_key),
    )
    .await
    .map_err(map_gql_error)?;
  Ok(true)
}

#[instrument(skip_all)]
pub(super) async fn report_template_builder_trashed(
  ctx: &Context<'_>,
  workspace_id: String,
  slug: String,
) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id).map_err(|_| "invalid workspace_id")?;
  let pc = state.permission_service();
  pc.assert(
    &WorkspaceResource {
      user_id: snapshot.user.id,
      workspace_id: workspace_uuid,
    },
    WorkspaceAction::CreateDoc,
  )
  .await
  .map_err(map_gql_error)?;

  let Some(service) = crate::graphql::template_registry::optional_template_registry(&state).await else {
    return Ok(false);
  };
  service
    .report_builder_trashed(workspace_uuid, &slug)
    .await
    .map_err(map_gql_error)?;
  Ok(true)
}

#[instrument(skip_all)]
pub(super) async fn set_workspace_template_override(
  ctx: &Context<'_>,
  input: crate::graphql::template_registry::SetWorkspaceTemplateOverrideInput,
) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&input.workspace_id).map_err(|_| "invalid workspace_id")?;
  let template_uuid = Uuid::parse_str(&input.template_id).map_err(|_| "invalid template_id")?;
  let pc = state.permission_service();
  pc.assert(
    &WorkspaceResource {
      user_id: snapshot.user.id,
      workspace_id: workspace_uuid,
    },
    WorkspaceAction::SettingsUpdate,
  )
  .await
  .map_err(map_gql_error)?;

  let service = crate::graphql::template_registry::require_template_registry(&state).await?;
  let provisioning_mode = input
    .provisioning_mode
    .map(myoxus_domain::template_registry::ProvisioningMode::from);
  service
    .set_workspace_template_override(
      workspace_uuid,
      template_uuid,
      input.is_enabled,
      provisioning_mode,
      Some(snapshot.user.id),
    )
    .await
    .map_err(map_gql_error)?;
  Ok(true)
}

#[instrument(skip_all)]
pub(super) async fn retry_workspace_creation(
  ctx: &Context<'_>,
  input: super::super::RetryWorkspaceCreationInput,
) -> Result<Option<super::super::WorkspaceCreationResultType>> {
  let (state, snapshot) = require_session(ctx).await?;
  let request = Uuid::parse_str(input.request_id.as_str())
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid requestId".into())))?;
  let packages = state.assistant_packages();
  let outcome = state
    .workspace()
    .retry_workspace_creation(snapshot.user.id, request, packages.as_deref(), state.auth())
    .await
    .map_err(super::super::workspace::map_workspace_starter_error)?;
  outcome
    .as_ref()
    .map(super::super::WorkspaceCreationResultType::try_from)
    .transpose()
}

#[instrument(skip_all)]
pub(super) async fn stop_workspace_creation(
  ctx: &Context<'_>,
  input: super::super::StopWorkspaceCreationInput,
) -> Result<Option<super::super::WorkspaceCreationResultType>> {
  let (state, snapshot) = require_session(ctx).await?;
  let request = Uuid::parse_str(input.request_id.as_str())
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid requestId".into())))?;
  let packages = state.assistant_packages();
  let outcome = state
    .workspace()
    .stop_workspace_creation(snapshot.user.id, request, packages.as_deref())
    .await
    .map_err(super::super::workspace::map_workspace_starter_error)?;
  outcome
    .as_ref()
    .map(super::super::WorkspaceCreationResultType::try_from)
    .transpose()
}
