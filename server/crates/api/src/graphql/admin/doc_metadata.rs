// SPDX-License-Identifier: AGPL-3.0-or-later
//! Admin document metadata policy, versioning settings, and document-cache GraphQL resolvers.

use std::sync::Arc;

use async_graphql::{Context, Result};
use tracing::{debug, info, instrument};
use uuid::Uuid;

use crate::state::ApiState;

use super::helpers::{
  ensure_admin, ensure_admin_user_id, load_document_versioning_defaults, map_document_metadata_policy_repo_error,
  map_document_versioning_workspace_row, record_admin_document_metadata_policy_audit,
  require_document_metadata_policy_repo_admin, resolve_audit_actor,
};
use super::types::{
  AdminDocumentRuntimeOverviewType, AdminDocumentVersioningDefaultsType, AdminDocumentVersioningWorkspaceSettingsType,
  AdminUpdateDocumentMetadataFieldDefinitionInput, AdminUpdateDocumentVersioningWorkspaceSettingsInput,
  AdminUpsertDocumentMetadataValueDefinitionInput, AdminUpsertDocumentStatusSchemaInput,
  AdminUpsertDocumentStatusTransitionInput, AdminUpsertDocumentStatusValueInput, AdminUpsertDocumentTypeInput,
  AdminUpsertDocumentVersionPolicyInput,
};

#[instrument(skip(ctx))]
pub(super) async fn document_versioning_workspace_settings(
  ctx: &Context<'_>,
) -> Result<Vec<AdminDocumentVersioningWorkspaceSettingsType>> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  let defaults = load_document_versioning_defaults(state).await?;
  let settings_repo = state
    .document_version_settings_repo()
    .ok_or_else(|| async_graphql::Error::new("document version settings repository missing"))?;
  let rows = settings_repo
    .list_workspace_overrides()
    .await
    .map_err(|error| async_graphql::Error::new(error.to_string()))?;
  let runtime_available = match rows.first() {
    Some(row) => {
      settings_repo
        .edit_capture_runtime_status(row.workspace_id)
        .await
        .map_err(|error| async_graphql::Error::new(error.to_string()))?
        .available
    }
    None => false,
  };

  let settings = rows
    .into_iter()
    .map(|row| map_document_versioning_workspace_row(row, &defaults, runtime_available))
    .collect::<Result<Vec<_>>>()?;
  debug!(
    count = settings.len(),
    "admin document-versioning workspace settings loaded"
  );
  Ok(settings)
}

#[instrument(skip(ctx, input))]
pub(super) async fn update_document_versioning_workspace_settings(
  ctx: &Context<'_>,
  input: AdminUpdateDocumentVersioningWorkspaceSettingsInput,
) -> Result<AdminDocumentVersioningWorkspaceSettingsType> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let actor_id = ensure_admin_user_id(ctx).await?;
  let workspace_id =
    Uuid::parse_str(input.workspace_id.as_str()).map_err(|_| async_graphql::Error::new("invalid workspace id"))?;
  let retention_count = input.retention_count;
  if let Some(n) = retention_count
    && !(1..=50).contains(&n)
  {
    return Err(async_graphql::Error::new("retentionCount must be between 1 and 50"));
  }
  let settings_repo = state
    .document_version_settings_repo()
    .ok_or_else(|| async_graphql::Error::new("document version settings repository missing"))?;
  let current = settings_repo
    .get_workspace_override(workspace_id)
    .await
    .map_err(|error| async_graphql::Error::new(error.to_string()))?
    .ok_or_else(|| async_graphql::Error::new("workspace not found"))?;
  let mut triggers = current.auto_version_on.unwrap_or_default();
  triggers.retain(|trigger| *trigger != myoxus_domain::entities::AutoVersionTrigger::OnPdfExport);
  let trigger_override = match input.auto_version_on_pdf_export {
    Some(enabled) => {
      if enabled {
        triggers.push(myoxus_domain::entities::AutoVersionTrigger::OnPdfExport);
      }
      Some(triggers)
    }
    None if triggers.is_empty() => None,
    None => Some(triggers),
  };

  let clears_override = input.enabled.is_none() && trigger_override.is_none() && retention_count.is_none();
  let row = settings_repo
    .set_workspace_override(workspace_id, input.enabled, trigger_override, retention_count, actor_id)
    .await
    .map_err(|error| async_graphql::Error::new(error.to_string()))?
    .ok_or_else(|| async_graphql::Error::new("workspace not found"))?;
  if clears_override {
    info!(%workspace_id, %actor_id, "document-versioning workspace override cleared");
  } else {
    info!(
      %workspace_id,
      %actor_id,
      enabled = ?input.enabled,
      auto_version_on_pdf_export = ?input.auto_version_on_pdf_export,
      retention_count = ?retention_count,
      "document-versioning workspace override updated"
    );
  }
  let workspace_name = row.workspace_name.clone();
  let defaults = load_document_versioning_defaults(state).await?;
  let runtime_available = settings_repo
    .edit_capture_runtime_status(workspace_id)
    .await
    .map_err(|error| async_graphql::Error::new(error.to_string()))?
    .available;
  let result = map_document_versioning_workspace_row(row, &defaults, runtime_available)?;
  let actor = resolve_audit_actor(ctx).await;
  state
    .audit_recorder()
    .record(myoxus_domain::audit::AuditEvent {
      event_key: "document_versioning.workspace_settings.update".to_string(),
      category: myoxus_domain::audit::AuditCategory::Config,
      target: Some(myoxus_domain::audit::AuditTarget::entity(
        "workspace",
        workspace_id,
        workspace_name,
      )),
      old_value: None,
      new_value: Some(serde_json::json!({
        "enabled": input.enabled,
        "autoVersionOnPdfExport": input.auto_version_on_pdf_export,
        "retentionCount": retention_count,
        "effectiveEnabled": result.effective_enabled,
        "effectiveAutoVersionOnPdfExport": result.effective_auto_version_on_pdf_export,
        "effectiveRetentionCount": result.effective_retention_count
      })),
      actor,
      metadata: Some(serde_json::json!({"surface": "admin.pdf-export.settings.document-versioning"})),
      target_unit_id: None,
    })
    .await;
  Ok(result)
}

#[instrument(skip(ctx, input), fields(key = %input.key))]
pub(super) async fn update_document_metadata_field_definition(
  ctx: &Context<'_>,
  input: AdminUpdateDocumentMetadataFieldDefinitionInput,
) -> Result<crate::graphql::document_metadata_policy::DocumentMetadataFieldDefinitionType> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let actor_id = ensure_admin_user_id(ctx).await?;
  let key = input.key.clone();
  let patch = input.into_patch(actor_id);
  let definition = require_document_metadata_policy_repo_admin(state)?
    .update_metadata_field_definition(&key, &patch)
    .await
    .map_err(map_document_metadata_policy_repo_error)?;
  record_admin_document_metadata_policy_audit(
    ctx,
    state,
    "document_metadata.policy.update",
    &key,
    serde_json::json!({
      "key": definition.key,
      "label": definition.label,
      "enabled": definition.enabled,
      "visibleInHeader": definition.visible_in_header,
      "visibleInProperties": definition.visible_in_properties,
      "visibleInLists": definition.visible_in_lists,
      "exportMode": definition.export_mode
    }),
  )
  .await;
  Ok(definition.into())
}

#[instrument(skip(ctx, input), fields(field_key = %input.field_key, key = %input.key))]
pub(super) async fn upsert_document_metadata_value_definition(
  ctx: &Context<'_>,
  input: AdminUpsertDocumentMetadataValueDefinitionInput,
) -> Result<crate::graphql::document_metadata_policy::DocumentMetadataValueDefinitionType> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  let repo = require_document_metadata_policy_repo_admin(state)?;
  let value = repo
    .upsert_metadata_value_definition(&input.into_value()?)
    .await
    .map_err(map_document_metadata_policy_repo_error)?;
  record_admin_document_metadata_policy_audit(
    ctx,
    state,
    "document_metadata.value.create",
    &format!("{}:{}", value.field_key, value.key),
    serde_json::json!({
      "id": value.id,
      "fieldKey": value.field_key,
      "key": value.key,
      "label": value.label,
      "isActive": value.is_active
    }),
  )
  .await;
  Ok(value.into())
}

#[instrument(skip(ctx, input), fields(key = %input.key))]
pub(super) async fn upsert_document_status_schema(
  ctx: &Context<'_>,
  input: AdminUpsertDocumentStatusSchemaInput,
) -> Result<crate::graphql::document_metadata_policy::DocumentStatusSchemaType> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  let schema = require_document_metadata_policy_repo_admin(state)?
    .upsert_status_schema(&input.into_schema()?)
    .await
    .map_err(map_document_metadata_policy_repo_error)?;
  record_admin_document_metadata_policy_audit(
    ctx,
    state,
    "document_metadata.status_schema.upsert",
    &schema.key,
    serde_json::json!({
      "id": schema.id,
      "key": schema.key,
      "label": schema.label,
      "complexity": schema.complexity,
      "isActive": schema.is_active
    }),
  )
  .await;
  Ok(schema.into())
}

#[instrument(skip(ctx, input), fields(schema_id = ?input.schema_id, key = %input.key))]
pub(super) async fn upsert_document_status_value(
  ctx: &Context<'_>,
  input: AdminUpsertDocumentStatusValueInput,
) -> Result<crate::graphql::document_metadata_policy::DocumentStatusValueType> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  let okf_status = input
    .okf_status
    .as_ref()
    .map(|value| {
      serde_json::from_value(serde_json::Value::String(value.clone()))
        .map_err(|_| async_graphql::Error::new("okfStatus must be draft, stable or deprecated"))
    })
    .transpose()?;
  let value = require_document_metadata_policy_repo_admin(state)?
    .upsert_status_value(&input.into_value()?, okf_status)
    .await
    .map_err(map_document_metadata_policy_repo_error)?;
  record_admin_document_metadata_policy_audit(
    ctx,
    state,
    "document_metadata.status_value.upsert",
    &value.key,
    serde_json::json!({
      "id": value.id,
      "schemaId": value.schema_id,
      "key": value.key,
      "label": value.label,
      "terminal": value.terminal,
      "okfStatus": value.okf_status,
      "isActive": value.is_active
    }),
  )
  .await;
  Ok(value.into())
}

#[instrument(skip(ctx, input), fields(from_status_id = ?input.from_status_id, to_status_id = ?input.to_status_id))]
pub(super) async fn upsert_document_status_transition(
  ctx: &Context<'_>,
  input: AdminUpsertDocumentStatusTransitionInput,
) -> Result<crate::graphql::document_metadata_policy::DocumentStatusTransitionType> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  let transition = require_document_metadata_policy_repo_admin(state)?
    .upsert_status_transition(&input.into_transition()?)
    .await
    .map_err(map_document_metadata_policy_repo_error)?;
  record_admin_document_metadata_policy_audit(
    ctx,
    state,
    "document_metadata.status_transition.upsert",
    &format!("{}:{}", transition.from_status_id, transition.to_status_id),
    serde_json::json!({
      "fromStatusId": transition.from_status_id,
      "toStatusId": transition.to_status_id,
      "createsVersion": transition.creates_version,
      "requiredRoles": transition.required_roles,
      "requiredMetadataFields": transition.required_metadata_fields
    }),
  )
  .await;
  Ok(transition.into())
}

#[instrument(skip(ctx, input), fields(key = %input.key))]
pub(super) async fn upsert_document_type(
  ctx: &Context<'_>,
  input: AdminUpsertDocumentTypeInput,
) -> Result<crate::graphql::document_metadata_policy::DocumentTypeDefinitionType> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  ensure_admin(ctx).await?;
  let doc_type = require_document_metadata_policy_repo_admin(state)?
    .upsert_document_type(&input.into_type()?)
    .await
    .map_err(map_document_metadata_policy_repo_error)?;
  record_admin_document_metadata_policy_audit(
    ctx,
    state,
    "document_metadata.document_type.upsert",
    &doc_type.key,
    serde_json::json!({
      "id": doc_type.id,
      "key": doc_type.key,
      "label": doc_type.label,
      "isActive": doc_type.is_active,
      "isSuggested": doc_type.is_suggested
    }),
  )
  .await;
  Ok(doc_type.into())
}

#[instrument(skip(ctx, input), fields(scope = %input.scope, name = %input.name))]
pub(super) async fn upsert_document_version_policy(
  ctx: &Context<'_>,
  input: AdminUpsertDocumentVersionPolicyInput,
) -> Result<crate::graphql::document_version::DocumentVersionPolicyType> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let actor_id = ensure_admin_user_id(ctx).await?;
  let repo = state
    .document_version_repo()
    .ok_or_else(|| async_graphql::Error::new("document version repository is not configured on this server"))?;
  let policy = repo
    .upsert_policy(&input.into_policy(actor_id)?)
    .await
    .map_err(|error| async_graphql::Error::new(error.to_string()))?;
  record_admin_document_metadata_policy_audit(
    ctx,
    state,
    "document_metadata.version_policy.upsert",
    &policy.id.to_string(),
    serde_json::json!({
      "id": policy.id,
      "scope": policy.scope,
      "workspaceId": policy.workspace_id,
      "name": policy.name,
      "isDefault": policy.is_default,
      "enabledByDefault": policy.enabled_by_default
    }),
  )
  .await;
  Ok(policy.into())
}

pub(super) async fn admin_flush_doc_snapshot_cache(ctx: &Context<'_>) -> Result<i32> {
  ensure_admin(ctx).await?;
  let state = ctx.data::<Arc<ApiState>>()?.clone();
  let count = if let Some(cache) = state.doc().doc_cache() {
    cache.flush_snapshot_cache().await as i32
  } else {
    0
  };
  // P113-AUDIT: record cache.flushDocSnapshot event
  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent};
    let actor = resolve_audit_actor(ctx).await;
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "cache.flushDocSnapshot",
        AuditCategory::Cache,
        None,
        actor,
        None,
        Some(serde_json::json!({ "deletedKeys": count })),
      ))
      .await;
  }
  Ok(count)
}

pub(super) async fn admin_flush_doc_metadata_cache(ctx: &Context<'_>) -> Result<i32> {
  ensure_admin(ctx).await?;
  let state = ctx.data::<Arc<ApiState>>()?.clone();
  let count = if let Some(cache) = state.doc().doc_cache() {
    cache.flush_metadata_cache().await as i32
  } else {
    0
  };
  // P113-AUDIT: record cache.flushDocMetadata event
  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent};
    let actor = resolve_audit_actor(ctx).await;
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "cache.flushDocMetadata",
        AuditCategory::Cache,
        None,
        actor,
        None,
        Some(serde_json::json!({ "deletedKeys": count })),
      ))
      .await;
  }
  Ok(count)
}

pub(super) async fn admin_flush_doc_metadata_projection_cache(ctx: &Context<'_>) -> Result<i32> {
  ensure_admin(ctx).await?;
  let state = ctx.data::<Arc<ApiState>>()?.clone();
  let count = if let Some(cache) = state.doc().doc_cache() {
    cache.flush_metadata_projection_cache().await as i32
  } else {
    0
  };
  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent};
    let actor = resolve_audit_actor(ctx).await;
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "cache.flushDocMetadataProjection",
        AuditCategory::Cache,
        None,
        actor,
        None,
        Some(serde_json::json!({ "deletedKeys": count })),
      ))
      .await;
  }
  Ok(count)
}

pub(super) async fn admin_flush_all_doc_caches(ctx: &Context<'_>) -> Result<i32> {
  ensure_admin(ctx).await?;
  let state = ctx.data::<Arc<ApiState>>()?.clone();
  let count = if let Some(cache) = state.doc().doc_cache() {
    cache.flush_all_doc_caches().await as i32
  } else {
    0
  };
  // P113-AUDIT: record cache.flushAllDoc event
  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent};
    let actor = resolve_audit_actor(ctx).await;
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "cache.flushAllDoc",
        AuditCategory::Cache,
        None,
        actor,
        None,
        Some(serde_json::json!({ "deletedKeys": count })),
      ))
      .await;
  }
  Ok(count)
}

// Merged into `AdminRoot` via `MergedObject`.
#[derive(Default)]
pub(super) struct AdminDocMetadataRoot;

#[async_graphql::Object]
impl AdminDocMetadataRoot {
  /// Admin-only render-job list for the PDF Export diagnostics tab.
  ///
  /// The user-facing PDF export lifecycle remains on the public root
  /// (`exportPdf`, `pdfExportJob`, `documentPdfExportHistory`) because regular
  /// workspace members start and poll their own jobs. Operator diagnostics and
  /// configuration data live here so the admin frontend has one auth/cache
  /// contract for business data.
  #[graphql(name = "pdfExportJobs")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn pdf_export_jobs(
    &self,
    ctx: &Context<'_>,
    filter: Option<crate::graphql::pdf_export::AdminPdfExportJobsFilterInput>,
  ) -> Result<Vec<crate::graphql::pdf_export::PdfExportAdminJobType>> {
    crate::graphql::pdf_export::PdfExportQueryRoot
      .admin_pdf_export_jobs(ctx, filter)
      .await
  }

  /// Render an admin-side template preview PDF with representative document content.
  #[graphql(name = "pdfTemplatePreviewPdf")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn pdf_template_preview_pdf(
    &self,
    ctx: &Context<'_>,
    template_id: String,
    locale: Option<String>,
  ) -> Result<String> {
    crate::graphql::pdf_export::PdfExportQueryRoot
      .pdf_template_preview_pdf(ctx, template_id, locale, None)
      .await
  }

  /// Cancel a queued PDF export job from the admin diagnostics view.
  #[graphql(name = "cancelPdfExportJob")]
  #[instrument(skip(self, ctx), level = "debug")]
  async fn cancel_pdf_export_job(&self, ctx: &Context<'_>, job_id: String) -> Result<bool> {
    super::helpers::ensure_admin(ctx).await?;
    crate::graphql::pdf_export::PdfExportMutationRoot
      .cancel_pdf_export_job(ctx, job_id)
      .await
  }

  /// Global document-versioning defaults, used only when a document has no
  /// explicit settings row and its workspace has no override for a field.
  #[graphql(name = "documentVersioningDefaults")]
  #[instrument(skip(self, ctx))]
  async fn document_versioning_defaults(&self, ctx: &Context<'_>) -> Result<AdminDocumentVersioningDefaultsType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
    let defaults = load_document_versioning_defaults(state).await?;
    debug!(?defaults, "admin document-versioning defaults loaded");
    Ok(defaults)
  }

  /// Workspace override matrix for document-versioning defaults.
  ///
  /// Null override fields mean the workspace currently inherits the global
  /// default. Effective fields are materialised so the UI can show the actual
  /// runtime policy without duplicating inheritance rules.
  #[graphql(name = "documentVersioningWorkspaceSettings")]
  async fn document_versioning_workspace_settings(
    &self,
    ctx: &Context<'_>,
  ) -> Result<Vec<AdminDocumentVersioningWorkspaceSettingsType>> {
    self::document_versioning_workspace_settings(ctx).await
  }

  /// Replace the Admin-owned workspace overrides without changing Web-owned
  /// edit-capture fields or non-PDF event triggers.
  #[graphql(name = "updateDocumentVersioningWorkspaceSettings")]
  async fn update_document_versioning_workspace_settings(
    &self,
    ctx: &Context<'_>,
    input: AdminUpdateDocumentVersioningWorkspaceSettingsInput,
  ) -> Result<AdminDocumentVersioningWorkspaceSettingsType> {
    self::update_document_versioning_workspace_settings(ctx, input).await
  }

  #[graphql(name = "documentMetadataFieldDefinitions")]
  #[instrument(skip(self, ctx))]
  async fn admin_document_metadata_field_definitions(
    &self,
    ctx: &Context<'_>,
  ) -> Result<Vec<crate::graphql::document_metadata_policy::DocumentMetadataFieldDefinitionType>> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
    Ok(
      require_document_metadata_policy_repo_admin(state)?
        .list_metadata_field_definitions()
        .await
        .map_err(map_document_metadata_policy_repo_error)?
        .into_iter()
        .map(Into::into)
        .collect(),
    )
  }

  #[graphql(name = "documentMetadataValueDefinitions")]
  #[instrument(skip(self, ctx))]
  async fn admin_document_metadata_value_definitions(
    &self,
    ctx: &Context<'_>,
    field_key: String,
  ) -> Result<Vec<crate::graphql::document_metadata_policy::DocumentMetadataValueDefinitionType>> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
    Ok(
      require_document_metadata_policy_repo_admin(state)?
        .list_metadata_value_definitions(&field_key)
        .await
        .map_err(map_document_metadata_policy_repo_error)?
        .into_iter()
        .map(Into::into)
        .collect(),
    )
  }

  #[graphql(name = "documentStatusSchemas")]
  #[instrument(skip(self, ctx))]
  async fn admin_document_status_schemas(
    &self,
    ctx: &Context<'_>,
  ) -> Result<Vec<crate::graphql::document_metadata_policy::DocumentStatusSchemaType>> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
    Ok(
      require_document_metadata_policy_repo_admin(state)?
        .list_status_schemas()
        .await
        .map_err(map_document_metadata_policy_repo_error)?
        .into_iter()
        .map(Into::into)
        .collect(),
    )
  }

  #[graphql(name = "documentStatusValues")]
  #[instrument(skip(self, ctx))]
  async fn admin_document_status_values(
    &self,
    ctx: &Context<'_>,
    schema_key: String,
  ) -> Result<Vec<crate::graphql::document_metadata_policy::DocumentStatusValueType>> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
    Ok(
      require_document_metadata_policy_repo_admin(state)?
        .list_status_values(&schema_key)
        .await
        .map_err(map_document_metadata_policy_repo_error)?
        .into_iter()
        .map(Into::into)
        .collect(),
    )
  }

  #[graphql(name = "documentTypes")]
  #[instrument(skip(self, ctx))]
  async fn admin_document_types(
    &self,
    ctx: &Context<'_>,
  ) -> Result<Vec<crate::graphql::document_metadata_policy::DocumentTypeDefinitionType>> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
    Ok(
      require_document_metadata_policy_repo_admin(state)?
        .list_document_types()
        .await
        .map_err(map_document_metadata_policy_repo_error)?
        .into_iter()
        .map(Into::into)
        .collect(),
    )
  }

  #[graphql(name = "documentRuntimeOverview")]
  #[instrument(skip(self, ctx))]
  async fn admin_document_runtime_overview(&self, ctx: &Context<'_>) -> Result<AdminDocumentRuntimeOverviewType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
    let overview = require_document_metadata_policy_repo_admin(state)?
      .document_runtime_overview()
      .await
      .map_err(map_document_metadata_policy_repo_error)?;
    debug!(
      total_documents = overview.total_documents,
      "loaded admin document runtime overview"
    );
    Ok(overview.into())
  }

  #[graphql(name = "documentVersionPolicies")]
  #[instrument(skip(self, ctx))]
  async fn admin_document_version_policies(
    &self,
    ctx: &Context<'_>,
  ) -> Result<Vec<crate::graphql::document_version::DocumentVersionPolicyType>> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
    let repo = state
      .document_version_repo()
      .ok_or_else(|| async_graphql::Error::new("document version repository is not configured on this server"))?;
    Ok(
      repo
        .list_policies()
        .await
        .map_err(|error| async_graphql::Error::new(error.to_string()))?
        .into_iter()
        .map(Into::into)
        .collect(),
    )
  }

  #[graphql(name = "updateDocumentMetadataFieldDefinition")]
  async fn update_document_metadata_field_definition(
    &self,
    ctx: &Context<'_>,
    input: AdminUpdateDocumentMetadataFieldDefinitionInput,
  ) -> Result<crate::graphql::document_metadata_policy::DocumentMetadataFieldDefinitionType> {
    self::update_document_metadata_field_definition(ctx, input).await
  }

  #[graphql(name = "upsertDocumentMetadataValueDefinition")]
  async fn upsert_document_metadata_value_definition(
    &self,
    ctx: &Context<'_>,
    input: AdminUpsertDocumentMetadataValueDefinitionInput,
  ) -> Result<crate::graphql::document_metadata_policy::DocumentMetadataValueDefinitionType> {
    self::upsert_document_metadata_value_definition(ctx, input).await
  }

  #[graphql(name = "upsertDocumentStatusSchema")]
  async fn upsert_document_status_schema(
    &self,
    ctx: &Context<'_>,
    input: AdminUpsertDocumentStatusSchemaInput,
  ) -> Result<crate::graphql::document_metadata_policy::DocumentStatusSchemaType> {
    self::upsert_document_status_schema(ctx, input).await
  }

  #[graphql(name = "upsertDocumentStatusValue")]
  async fn upsert_document_status_value(
    &self,
    ctx: &Context<'_>,
    input: AdminUpsertDocumentStatusValueInput,
  ) -> Result<crate::graphql::document_metadata_policy::DocumentStatusValueType> {
    self::upsert_document_status_value(ctx, input).await
  }

  #[graphql(name = "upsertDocumentStatusTransition")]
  async fn upsert_document_status_transition(
    &self,
    ctx: &Context<'_>,
    input: AdminUpsertDocumentStatusTransitionInput,
  ) -> Result<crate::graphql::document_metadata_policy::DocumentStatusTransitionType> {
    self::upsert_document_status_transition(ctx, input).await
  }

  #[graphql(name = "upsertDocumentType")]
  async fn upsert_document_type(
    &self,
    ctx: &Context<'_>,
    input: AdminUpsertDocumentTypeInput,
  ) -> Result<crate::graphql::document_metadata_policy::DocumentTypeDefinitionType> {
    self::upsert_document_type(ctx, input).await
  }

  #[graphql(name = "upsertDocumentVersionPolicy")]
  async fn upsert_document_version_policy(
    &self,
    ctx: &Context<'_>,
    input: AdminUpsertDocumentVersionPolicyInput,
  ) -> Result<crate::graphql::document_version::DocumentVersionPolicyType> {
    self::upsert_document_version_policy(ctx, input).await
  }

  /// Flush the doc snapshot Redis cache.
  ///
  /// Deletes all `doc_snapshot:*` keys in Redis. Returns the number of
  /// deleted keys (or 0 when the cache is not configured). Requires admin.
  #[graphql(name = "adminFlushDocSnapshotCache")]
  async fn admin_flush_doc_snapshot_cache(&self, ctx: &Context<'_>) -> Result<i32> {
    self::admin_flush_doc_snapshot_cache(ctx).await
  }

  /// Flush the doc metadata Redis cache.
  ///
  /// Deletes all `doc_meta:*` keys in Redis. Returns the number of deleted
  /// keys. Requires admin.
  #[graphql(name = "adminFlushDocMetadataCache")]
  async fn admin_flush_doc_metadata_cache(&self, ctx: &Context<'_>) -> Result<i32> {
    self::admin_flush_doc_metadata_cache(ctx).await
  }

  /// Flush the canonical document metadata projection Redis cache.
  ///
  /// Deletes all `doc_metadata_projection:*` keys in Redis. Returns the number
  /// of deleted keys. Requires admin.
  #[graphql(name = "adminFlushDocMetadataProjectionCache")]
  async fn admin_flush_doc_metadata_projection_cache(&self, ctx: &Context<'_>) -> Result<i32> {
    self::admin_flush_doc_metadata_projection_cache(ctx).await
  }

  /// Flush all doc Redis caches (snapshot, metadata, timestamps, compaction
  /// locks). Returns the total number of deleted keys. Requires admin.
  #[graphql(name = "adminFlushAllDocCaches")]
  async fn admin_flush_all_doc_caches(&self, ctx: &Context<'_>) -> Result<i32> {
    self::admin_flush_all_doc_caches(ctx).await
  }
}
