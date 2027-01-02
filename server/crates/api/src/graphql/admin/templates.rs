// SPDX-License-Identifier: AGPL-3.0-or-later
//! Admin template catalog, revision, assignment, reconcile, and policy GraphQL resolvers.

use std::sync::Arc;

use async_graphql::{Context, ID, Result, Upload};
use tracing::{debug, info, instrument};
use uuid::Uuid;

use myoxus_application::auth::AuthError;

use crate::graphql::utils::map_gql_error;
use crate::state::ApiState;

use super::helpers::{
  ensure_admin, ensure_admin_user_id, map_template_transition_error, resolve_audit_actor, template_registry_request_id,
};

#[instrument(skip_all)]
pub(super) async fn workspace_template_sources(
  ctx: &Context<'_>,
  workspace_id: ID,
  skip: i32,
  take: i32,
) -> Result<crate::graphql::template_registry::WorkspaceTemplateSourcePageType> {
  use myoxus_application::document_template::{DocumentTemplateError, DocumentTemplateSourceRequest};

  let actor_id = ensure_admin_user_id(ctx).await?;
  let workspace_id = Uuid::parse_str(workspace_id.as_str())
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspaceId".into())))?;
  let offset =
    usize::try_from(skip).map_err(|_| map_gql_error(AuthError::InvalidInput("invalid source offset".into())))?;
  let limit =
    usize::try_from(take).map_err(|_| map_gql_error(AuthError::InvalidInput("invalid source limit".into())))?;
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let service = state
    .document_template_service()
    .ok_or("Workspace template discovery is unavailable")?;
  let metadata = state
    .document_metadata_service()
    .ok_or("Document metadata is unavailable")?;
  let registry = state.template_registry();
  let page = service
    .list_sources(
      DocumentTemplateSourceRequest {
        actor_id,
        workspace_id,
        limit,
        offset,
      },
      &metadata,
      registry,
    )
    .await
    .map_err(|error| match error {
      // Admin authentication has passed. Hide unavailable workspace/document
      // grants behind the existing missing-resource contract, preserving the session.
      DocumentTemplateError::Forbidden => {
        map_gql_error(AuthError::NotFound("workspace template sources unavailable".into()))
      }
      DocumentTemplateError::InvalidPagination => {
        map_gql_error(AuthError::InvalidInput("invalid source pagination".into()))
      }
      error => async_graphql::Error::new(error.to_string()),
    })?;
  Ok(crate::graphql::template_registry::WorkspaceTemplateSourcePageType {
    sources: page.sources.into_iter().map(Into::into).collect(),
    next_offset: page.next_offset.map(|offset| offset as i64),
  })
}

pub(super) async fn template_catalog(
  ctx: &Context<'_>,
  skip: i64,
  take: i64,
  status: Option<crate::graphql::template_registry::TemplateStatusType>,
  kind: Option<String>,
) -> Result<Vec<crate::graphql::template_registry::TemplateCatalogEntryType>> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let request_id = template_registry_request_id(ctx);
  ensure_admin(ctx).await?;
  let Some(service) = crate::graphql::template_registry::optional_template_registry(state).await else {
    return Ok(vec![]);
  };
  let domain_status = status.map(|s| s.into());
  let entries = service
    .store()
    .list_catalog_entries_with_kind(domain_status, kind.as_deref(), skip.max(0), take.clamp(1, 500))
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  debug!(
    request_id = %request_id.as_deref().unwrap_or("unavailable"),
    request_id_available = request_id.is_some(),
    skip = skip,
    take = take,
    status = ?status,
    kind = ?kind,
    count = entries.len(),
    "template catalog listed via GraphQL"
  );
  Ok(
    entries
      .into_iter()
      .map(crate::graphql::template_registry::TemplateCatalogEntryType::from)
      .collect(),
  )
}

pub(super) async fn template_catalog_count(
  ctx: &Context<'_>,
  status: Option<crate::graphql::template_registry::TemplateStatusType>,
  kind: Option<String>,
) -> Result<i64> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let request_id = template_registry_request_id(ctx);
  ensure_admin(ctx).await?;
  let Some(service) = crate::graphql::template_registry::optional_template_registry(state).await else {
    return Ok(0);
  };
  let domain_status = status.map(|s| s.into());
  let count = service
    .store()
    .count_catalog_entries_with_kind(domain_status, kind.as_deref())
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  debug!(
    request_id = %request_id.as_deref().unwrap_or("unavailable"),
    request_id_available = request_id.is_some(),
    status = ?status,
    kind = ?kind,
    count = count,
    "template catalog count listed via GraphQL"
  );
  Ok(count)
}

pub(super) async fn template_revisions(
  ctx: &Context<'_>,
  template_id: ID,
  skip: i64,
  take: i64,
) -> Result<Vec<crate::graphql::template_registry::TemplateRevisionType>> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let request_id = template_registry_request_id(ctx);
  ensure_admin(ctx).await?;
  let Some(service) = crate::graphql::template_registry::optional_template_registry(state).await else {
    return Ok(vec![]);
  };
  let tid = Uuid::parse_str(template_id.as_str()).map_err(|_| async_graphql::Error::new("invalid template ID"))?;
  let revisions = service
    .store()
    .list_revisions(tid, skip, take)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  debug!(
    request_id = %request_id.as_deref().unwrap_or("unavailable"),
    request_id_available = request_id.is_some(),
    template_id = %tid,
    skip = skip,
    take = take,
    count = revisions.len(),
    "template revisions listed via GraphQL"
  );
  Ok(
    revisions
      .into_iter()
      .map(crate::graphql::template_registry::TemplateRevisionType::from)
      .collect(),
  )
}

pub(super) async fn template_assignments(
  ctx: &Context<'_>,
  workspace_id: String,
  skip: i64,
  take: i64,
) -> Result<Vec<crate::graphql::template_registry::WorkspaceTemplatePolicyType>> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let request_id = template_registry_request_id(ctx);
  ensure_admin(ctx).await?;
  let Some(service) = crate::graphql::template_registry::optional_template_registry(state).await else {
    return Ok(vec![]);
  };
  let ws_id = Uuid::parse_str(&workspace_id).map_err(|_| async_graphql::Error::new("invalid workspace ID"))?;
  let policies = service
    .store()
    .list_policies_for_workspace(ws_id)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  let paginated: Vec<_> = policies
    .into_iter()
    .skip(skip.max(0) as usize)
    .take(take.clamp(1, 500) as usize)
    .map(crate::graphql::template_registry::WorkspaceTemplatePolicyType::from)
    .collect();
  debug!(
    request_id = %request_id.as_deref().unwrap_or("unavailable"),
    request_id_available = request_id.is_some(),
    workspace_id = %ws_id,
    skip = skip,
    take = take,
    count = paginated.len(),
    "template assignments listed via GraphQL"
  );
  Ok(paginated)
}

pub(super) async fn workspace_template_instances(
  ctx: &Context<'_>,
  workspace_id: String,
) -> Result<Vec<crate::graphql::template_registry::WorkspaceTemplateInstanceType>> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let request_id = template_registry_request_id(ctx);
  ensure_admin(ctx).await?;
  let Some(service) = crate::graphql::template_registry::optional_template_registry(state).await else {
    return Ok(vec![]);
  };
  let ws_id = Uuid::parse_str(&workspace_id).map_err(|_| async_graphql::Error::new("invalid workspace ID"))?;
  let instances = service
    .store()
    .list_instances_for_workspace(ws_id)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  debug!(
    request_id = %request_id.as_deref().unwrap_or("unavailable"),
    request_id_available = request_id.is_some(),
    workspace_id = %ws_id,
    count = instances.len(),
    "workspace template instances listed via GraphQL"
  );
  Ok(
    instances
      .into_iter()
      .map(crate::graphql::template_registry::WorkspaceTemplateInstanceType::from)
      .collect(),
  )
}

pub(super) async fn template_jobs(
  ctx: &Context<'_>,
  skip: i64,
  take: i64,
) -> Result<Vec<crate::graphql::template_registry::TemplateJobType>> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let request_id = template_registry_request_id(ctx);
  ensure_admin(ctx).await?;
  let Some(service) = crate::graphql::template_registry::optional_template_registry(state).await else {
    return Ok(vec![]);
  };
  let import_jobs = service
    .store()
    .list_import_jobs(0, take + skip)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  let import_job_count = import_jobs.len();
  let reconcile_jobs = service
    .store()
    .list_reconcile_jobs(0, take + skip)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  let reconcile_job_count = reconcile_jobs.len();
  let mut unified: Vec<crate::graphql::template_registry::TemplateJobType> =
    Vec::with_capacity(import_jobs.len() + reconcile_jobs.len());
  for j in import_jobs {
    let template_id_str = if let Some(rev_id) = j.result_revision_id {
      if let Ok(Some(rev)) = service.store().get_revision(rev_id).await {
        debug!(
          request_id = %request_id.as_deref().unwrap_or("unavailable"),
          request_id_available = request_id.is_some(),
          job_id = %j.id,
          revision_id = %rev.id,
          template_id = %rev.template_id,
          "import template job resolved revision correlation via GraphQL"
        );
        Some(rev.template_id.to_string())
      } else {
        None
      }
    } else {
      None
    };
    let summary = j.validation_report.map(|v| v.to_string());
    debug!(
      request_id = %request_id.as_deref().unwrap_or("unavailable"),
      request_id_available = request_id.is_some(),
      job_id = %j.id,
      template_id = ?template_id_str,
      "template import job listed via GraphQL"
    );
    unified.push(crate::graphql::template_registry::TemplateJobType {
      id: ID::from(j.id),
      job_type: crate::graphql::template_registry::TemplateJobKind::Import,
      state: j.state.into(),
      template_id: template_id_str,
      workspace_id: None,
      started_at: j.started_at,
      finished_at: j.finished_at,
      summary_json: summary,
    });
  }
  for j in reconcile_jobs {
    let summary = j.summary.map(|v| v.to_string());
    debug!(
      request_id = %request_id.as_deref().unwrap_or("unavailable"),
      request_id_available = request_id.is_some(),
      job_id = %j.id,
      template_id = ?j.template_id,
      workspace_id = ?j.workspace_id,
      "template reconcile job listed via GraphQL"
    );
    unified.push(crate::graphql::template_registry::TemplateJobType {
      id: ID::from(j.id),
      job_type: crate::graphql::template_registry::TemplateJobKind::Reconcile,
      state: j.state.into(),
      template_id: j.template_id.map(|id| id.to_string()),
      workspace_id: j.workspace_id.map(|id| id.to_string()),
      started_at: j.started_at,
      finished_at: j.finished_at,
      summary_json: summary,
    });
  }
  unified.sort_by_key(|job| std::cmp::Reverse(job.started_at));
  let paginated: Vec<_> = unified
    .into_iter()
    .skip(skip.max(0) as usize)
    .take(take.clamp(1, 100) as usize)
    .collect();
  debug!(
    request_id = %request_id.as_deref().unwrap_or("unavailable"),
    request_id_available = request_id.is_some(),
    job_count = paginated.len(),
    import_job_count = import_job_count,
    reconcile_job_count = reconcile_job_count,
    "template jobs listed via GraphQL"
  );
  Ok(paginated)
}

#[instrument(skip(ctx, file))]
pub(super) async fn import_template(
  ctx: &Context<'_>,
  file: Upload,
) -> Result<crate::graphql::template_registry::TemplateImportResultType> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let request_id = template_registry_request_id(ctx);
  let user_id = ensure_admin_user_id(ctx).await?;
  let service = crate::graphql::template_registry::require_template_registry(state).await?;
  let max_size_bytes = state.config.template_registry.import_max_bundle_size_mb * 1024 * 1024;
  let upload = file
    .value(ctx)
    .map_err(|e| async_graphql::Error::new(format!("invalid upload: {e}")))?;
  let mut data = Vec::new();
  use std::io::Read;
  let mut reader = upload.content.take(max_size_bytes.saturating_add(1));
  reader
    .read_to_end(&mut data)
    .map_err(|e| async_graphql::Error::new(format!("failed to read uploaded file: {e}")))?;
  if data.len() as u64 > max_size_bytes {
    return Err(async_graphql::Error::new(format!(
      "bundle exceeds maximum size of {} MB",
      state.config.template_registry.import_max_bundle_size_mb
    )));
  }
  // Content-first format detection: canonical template bundles always take precedence over
  // transport filename hints, and OOXML `.potx`/`.pptx` archives are recognized by content
  // even when uploaded with a `.zip` extension.
  let zip_limits = myoxus_application::template_registry::bundle::TemplateBundleZipLimits {
    max_entries: state.config.template_registry.zip_limits.max_entries as usize,
    max_single_file_size: state.config.template_registry.zip_limits.max_entry_uncompressed_size_mb * 1024 * 1024,
    max_total_uncompressed_size: state.config.template_registry.zip_limits.max_total_uncompressed_size_mb * 1024 * 1024,
    max_compression_ratio: state.config.template_registry.zip_limits.max_compression_ratio,
    max_path_length: state.config.template_registry.zip_limits.max_path_length as usize,
  };
  let detected_bundle =
    myoxus_application::template_registry::bundle::detect_template_format_with_limits(&data, zip_limits).ok();
  let is_canonical_bundle = detected_bundle.as_ref().is_some_and(|d| {
    matches!(
      d.format,
      myoxus_application::template_registry::bundle::TemplateInputFormat::PresentationTemplateBundle
        | myoxus_application::template_registry::bundle::TemplateInputFormat::DiagramTemplateBundle
        | myoxus_application::template_registry::bundle::TemplateInputFormat::TemplateBundle
        | myoxus_application::template_registry::bundle::TemplateInputFormat::LegacyTemplateBundle
    )
  });
  let is_potx_upload = !is_canonical_bundle
    && (myoxus_application::pptx::codec::sniff(&data) || myoxus_application::pptx::codec::is_encrypted(&data));

  let (result, detected_format, normalized) = if is_potx_upload {
    let approved_fonts = crate::handlers::docx::load_global_approved_pptx_fonts(state).await;
    let filename_owned = upload.filename.clone();
    let max_upload_bytes = usize::try_from(max_size_bytes).unwrap_or(usize::MAX);
    let normalized_bundle = tokio::task::spawn_blocking(move || {
      myoxus_application::pptx::normalize_potx_to_presentation_bundle_with_limits(
        &data,
        &filename_owned,
        &approved_fonts,
        &myoxus_application::pptx::PotxTemplateOverrides::default(),
        max_upload_bytes,
        zip_limits,
      )
    })
    .await
    .map_err(|_| async_graphql::Error::new("failed to normalize PowerPoint template"))?
    .map_err(crate::graphql::utils::map_gql_error)?;
    let bundle_name = format!(
      "{}-{}.zip",
      normalized_bundle.manifest.template_id, normalized_bundle.manifest.version
    );
    let outcome = service
      .import_from_bundle_with_filename_detailed(&normalized_bundle.bundle_bytes, &bundle_name, user_id)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    (outcome, "potx_presentation_template", true)
  } else {
    let outcome = service
      .import_from_bundle_with_filename_detailed(&data, &upload.filename, user_id)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    let format = outcome.detected_format.as_str();
    let norm = outcome.normalized;
    (outcome, format, norm)
  };
  info!(request_id = %request_id.as_deref().unwrap_or("unavailable"),
    template_id = %result.entry.id, revision_id = %result.revision.id,
    detected_format, "template document imported via GraphQL");
  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent, AuditTarget};
    let actor = resolve_audit_actor(ctx).await;
    let target = Some(AuditTarget::entity(
      "template",
      result.entry.id,
      result.entry.title.clone(),
    ));
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "template.import",
        AuditCategory::Template,
        target,
        actor,
        None,
        Some(serde_json::json!({
          "templateId": result.entry.id.to_string(), "revisionId": result.revision.id.to_string(),
          "format": detected_format,
        })),
      ))
      .await;
  }
  let revision_type = crate::graphql::template_registry::TemplateRevisionType::from(result.revision);
  let mut entry_type = crate::graphql::template_registry::TemplateCatalogEntryType::from(result.entry);
  entry_type.kind = revision_type.kind.clone();
  Ok(crate::graphql::template_registry::TemplateImportResultType {
    entry: Some(entry_type.clone()),
    revision: Some(revision_type.clone()),
    documents: vec![crate::graphql::template_registry::TemplateImportedDocumentType {
      entry: entry_type,
      revision: revision_type,
    }],
    warnings: result
      .warnings
      .into_iter()
      .map(crate::graphql::template_registry::ValidationErrorType::from)
      .collect(),
    detected_format: detected_format.to_string(),
    normalized,
    ignored_entries_count: result.ignored_entries_count as i32,
    error_catalog_version: myoxus_application::template_registry::TEMPLATE_REGISTRY_ERROR_CATALOG_VERSION.to_string(),
    package: None,
    job_id: None,
    error: None,
  })
}

#[instrument(skip(ctx))]
pub(super) async fn publish_revision(
  ctx: &Context<'_>,
  revision_id: ID,
) -> Result<crate::graphql::template_registry::TemplateRevisionType> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let request_id = template_registry_request_id(ctx);
  ensure_admin(ctx).await?;
  let service = crate::graphql::template_registry::require_template_registry(state).await?;
  let user_id = ensure_admin_user_id(ctx).await?;
  let rid = Uuid::parse_str(revision_id.as_str()).map_err(|_| async_graphql::Error::new("invalid revision ID"))?;
  let revision = service
    .publish_revision_with_actor(rid, Some(user_id))
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  info!(
    request_id = %request_id.as_deref().unwrap_or("unavailable"),
    request_id_available = request_id.is_some(),
    actor_user_id = %user_id,
    template_id = %revision.template_id,
    revision_id = %revision.id,
    "template revision published via GraphQL"
  );
  // P113-AUDIT: record template.publish event
  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent, AuditTarget};
    let actor = resolve_audit_actor(ctx).await;
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "template.publish",
        AuditCategory::Template,
        Some(AuditTarget::entity("template", revision.template_id, None)),
        actor,
        None,
        Some(serde_json::json!({
          "templateId": revision.template_id.to_string(),
          "revisionId": revision.id.to_string(),
        })),
      ))
      .await;
  }
  Ok(revision.into())
}

#[instrument(skip(ctx))]
pub(super) async fn assign_template_to_workspace(
  ctx: &Context<'_>,
  workspace_id: String,
  template_id: ID,
  selection_mode: crate::graphql::template_registry::SelectionModeType,
  selected_revision_id: Option<ID>,
  provisioning_mode: crate::graphql::template_registry::ProvisioningModeType,
) -> Result<crate::graphql::template_registry::WorkspaceTemplatePolicyType> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let request_id = template_registry_request_id(ctx);
  ensure_admin(ctx).await?;
  let service = crate::graphql::template_registry::require_template_registry(state).await?;
  let user_id = ensure_admin_user_id(ctx).await?;
  let ws_id = Uuid::parse_str(&workspace_id).map_err(|_| async_graphql::Error::new("invalid workspace ID"))?;
  let tid = Uuid::parse_str(template_id.as_str()).map_err(|_| async_graphql::Error::new("invalid template ID"))?;
  let selected_revision_id = selected_revision_id
    .map(|id| Uuid::parse_str(id.as_str()).map_err(|_| async_graphql::Error::new("invalid revision ID")))
    .transpose()?;
  let policy = service
    .assign_template_to_workspace_with_actor(
      ws_id,
      tid,
      selection_mode.into(),
      selected_revision_id,
      provisioning_mode.into(),
      Some(user_id),
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  let entry = service
    .get_catalog_entry_for_binding(tid)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  if entry.is_some_and(|entry| entry.source != myoxus_domain::template_registry::TemplateSource::Builtin) {
    let target_revision = match policy.selection_mode {
      myoxus_domain::template_registry::SelectionMode::PinnedRevision => match policy.selected_revision_id {
        Some(rev_id) => service.store().get_revision(rev_id).await.ok().flatten(),
        None => None,
      },
      myoxus_domain::template_registry::SelectionMode::Published => {
        service.store().get_latest_published_revision(tid).await.ok().flatten()
      }
    };
    let is_catalog_only = target_revision
      .as_ref()
      .and_then(|rev| rev.manifest.as_ref())
      .and_then(|m| m.get("kind"))
      .and_then(serde_json::Value::as_str)
      .is_some_and(|kind| matches!(kind, "presentation" | "diagram"));
    if !is_catalog_only {
      // A successful document bundle assignment must leave a usable source. Keep the
      // policy when materialization fails so the existing reconcile operation
      // can retry it, but surface the failure to the administrator.
      let instances = service
        .reconcile_workspace_templates(ws_id)
        .await
        .map_err(crate::graphql::utils::map_gql_error)?;
      if !instances
        .iter()
        .any(|instance| instance.template_id == tid && instance.workspace_doc_key.is_some())
      {
        return Err(async_graphql::Error::new(
          "template assignment was retained, but workspace source materialization failed; trigger reconcile to retry",
        ));
      }
    }
  }
  info!(
    request_id = %request_id.as_deref().unwrap_or("unavailable"),
    request_id_available = request_id.is_some(),
    actor_user_id = %user_id,
    workspace_id = %ws_id,
    template_id = %tid,
    policy_id = %policy.id,
    selected_revision_id = ?policy.selected_revision_id,
    selection_mode = ?policy.selection_mode,
    provisioning_mode = ?policy.provisioning_mode,
    "template assigned to workspace via GraphQL"
  );
  // P113-AUDIT: record template.assign event
  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent, AuditTarget};
    let actor = resolve_audit_actor(ctx).await;
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "template.assign",
        AuditCategory::Template,
        Some(AuditTarget::entity("workspace", ws_id, None)),
        actor,
        None,
        Some(serde_json::json!({
          "templateId": tid.to_string(),
          "workspaceId": ws_id.to_string(),
          "policyId": policy.id.to_string(),
        })),
      ))
      .await;
  }
  Ok(policy.into())
}

#[instrument(skip(ctx))]
pub(super) async fn apply_template_manual_update(
  ctx: &Context<'_>,
  workspace_id: String,
  template_id: ID,
  revision_id: ID,
) -> Result<crate::graphql::template_registry::WorkspaceTemplateInstanceType> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let request_id = template_registry_request_id(ctx);
  ensure_admin(ctx).await?;
  let service = crate::graphql::template_registry::require_template_registry(state).await?;
  let user_id = ensure_admin_user_id(ctx).await?;
  let ws_id = Uuid::parse_str(&workspace_id).map_err(|_| async_graphql::Error::new("invalid workspace ID"))?;
  let tid = Uuid::parse_str(template_id.as_str()).map_err(|_| async_graphql::Error::new("invalid template ID"))?;
  let rid = Uuid::parse_str(revision_id.as_str()).map_err(|_| async_graphql::Error::new("invalid revision ID"))?;
  let instance = service
    .apply_manual_update(ws_id, tid, rid)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  info!(
    request_id = %request_id.as_deref().unwrap_or("unavailable"),
    request_id_available = request_id.is_some(),
    actor_user_id = %user_id,
    workspace_id = %ws_id,
    template_id = %tid,
    revision_id = %rid,
    instance_id = %instance.id,
    "manual template update applied via GraphQL"
  );
  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent, AuditTarget};
    let actor = resolve_audit_actor(ctx).await;
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "template.manual_update",
        AuditCategory::Template,
        Some(AuditTarget::entity("workspace", ws_id, None)),
        actor,
        None,
        Some(serde_json::json!({
          "templateId": tid.to_string(),
          "revisionId": rid.to_string(),
          "instanceId": instance.id.to_string(),
        })),
      ))
      .await;
  }
  Ok(instance.into())
}

#[instrument(skip(ctx))]
pub(super) async fn remove_template_assignment(ctx: &Context<'_>, policy_id: ID) -> Result<bool> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let request_id = template_registry_request_id(ctx);
  ensure_admin(ctx).await?;
  let service = crate::graphql::template_registry::require_template_registry(state).await?;
  let user_id = ensure_admin_user_id(ctx).await?;
  let pid = Uuid::parse_str(policy_id.as_str()).map_err(|_| async_graphql::Error::new("invalid policy ID"))?;
  service
    .remove_template_assignment_with_actor(pid, Some(user_id))
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  info!(
    request_id = %request_id.as_deref().unwrap_or("unavailable"),
    request_id_available = request_id.is_some(),
    actor_user_id = %user_id,
    policy_id = %pid,
    "template assignment removed via GraphQL"
  );
  // P113-AUDIT: record template.unassign event
  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent, AuditTarget};
    let actor = resolve_audit_actor(ctx).await;
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "template.unassign",
        AuditCategory::Template,
        Some(AuditTarget::entity("policy", pid, None)),
        actor,
        None,
        Some(serde_json::json!({ "policyId": pid.to_string() })),
      ))
      .await;
  }
  Ok(true)
}

#[instrument(skip(ctx))]
pub(super) async fn trigger_reconcile(ctx: &Context<'_>, workspace_id: String) -> Result<bool> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let request_id = template_registry_request_id(ctx);
  ensure_admin(ctx).await?;
  let _service = crate::graphql::template_registry::require_template_registry(state).await?;
  let ws_id = Uuid::parse_str(&workspace_id).map_err(|_| async_graphql::Error::new("invalid workspace ID"))?;
  let queue = state
    .redis_queue()
    .ok_or_else(|| async_graphql::Error::new("job queue not available"))?;
  let job_id = queue
    .enqueue(
      "template-registry",
      "template-registry.reconcileWorkspace",
      serde_json::json!({ "workspaceId": ws_id.to_string() }),
      myoxus_worker::JobOptions::default(),
    )
    .await
    .map_err(|e| async_graphql::Error::new(format!("failed to enqueue reconcile job: {e}")))?;
  info!(
    request_id = %request_id.as_deref().unwrap_or("unavailable"),
    request_id_available = request_id.is_some(),
    workspace_id = %ws_id,
    job_id = %job_id,
    "reconcile job enqueued via GraphQL"
  );
  Ok(true)
}

#[instrument(skip(ctx))]
pub(super) async fn retire_template_assignment(ctx: &Context<'_>, policy_id: ID) -> Result<bool> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let request_id = template_registry_request_id(ctx);
  ensure_admin(ctx).await?;
  let service = crate::graphql::template_registry::require_template_registry(state).await?;
  let user_id = ensure_admin_user_id(ctx).await?;
  let pid = Uuid::parse_str(policy_id.as_str()).map_err(|_| async_graphql::Error::new("invalid policy ID"))?;
  service
    .retire_template_assignment_with_actor(pid, Some(user_id))
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  info!(
    request_id = %request_id.as_deref().unwrap_or("unavailable"),
    request_id_available = request_id.is_some(),
    actor_user_id = %user_id,
    policy_id = %pid,
    "template assignment retired via GraphQL"
  );
  // P113-AUDIT: record template.retire event
  {
    use myoxus_domain::audit::{AuditCategory, AuditEvent, AuditTarget};
    let actor = resolve_audit_actor(ctx).await;
    state
      .audit_recorder()
      .record(AuditEvent::mutation(
        "template.retire",
        AuditCategory::Template,
        Some(AuditTarget::entity("policy", pid, None)),
        actor,
        None,
        Some(serde_json::json!({ "policyId": pid.to_string() })),
      ))
      .await;
  }
  Ok(true)
}

pub(super) async fn catalog_entry_type_with_kind(
  service: &myoxus_application::template_registry::TemplateRegistryService,
  entry: myoxus_domain::template_registry::TemplateCatalogEntry,
) -> crate::graphql::template_registry::TemplateCatalogEntryType {
  let mut out = crate::graphql::template_registry::TemplateCatalogEntryType::from(entry.clone());
  if let Ok(revisions) = service.store().list_revisions(entry.id, 0, 20).await {
    let preferred = revisions
      .iter()
      .find(|rev| rev.state == myoxus_domain::template_registry::RevisionState::Published)
      .or_else(|| revisions.first());
    if let Some(rev) = preferred {
      out.kind = rev
        .manifest
        .as_ref()
        .and_then(|m| m.get("kind"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .or_else(|| Some("page".to_string()));
    }
  }
  out
}

#[instrument(skip(ctx))]
pub(super) async fn archive_template(
  ctx: &Context<'_>,
  template_id: ID,
) -> Result<crate::graphql::template_registry::TemplateCatalogEntryType> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let request_id = template_registry_request_id(ctx);
  ensure_admin(ctx).await?;
  let service = crate::graphql::template_registry::require_template_registry(state).await?;
  let tid = Uuid::parse_str(template_id.as_str()).map_err(|_| async_graphql::Error::new("invalid template ID"))?;
  let actor = resolve_audit_actor(ctx).await;
  let entry = service
    .transition_catalog(
      tid,
      myoxus_domain::template_registry::TemplateStatus::Archived,
      false,
      actor,
      state.audit_recorder(),
      "graphql",
    )
    .await
    .map_err(map_template_transition_error)?;
  info!(
    request_id = %request_id.as_deref().unwrap_or("unavailable"),
    request_id_available = request_id.is_some(),
    template_id = %tid,
    "template archived via GraphQL"
  );
  Ok(catalog_entry_type_with_kind(service, entry).await)
}

#[instrument(skip(ctx))]
pub(super) async fn disable_template(
  ctx: &Context<'_>,
  template_id: ID,
) -> Result<crate::graphql::template_registry::TemplateCatalogEntryType> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let request_id = template_registry_request_id(ctx);
  ensure_admin(ctx).await?;
  let service = crate::graphql::template_registry::require_template_registry(state).await?;
  let tid = Uuid::parse_str(template_id.as_str()).map_err(|_| async_graphql::Error::new("invalid template ID"))?;
  let actor = resolve_audit_actor(ctx).await;
  let entry = service
    .transition_catalog(
      tid,
      myoxus_domain::template_registry::TemplateStatus::Disabled,
      false,
      actor,
      state.audit_recorder(),
      "graphql",
    )
    .await
    .map_err(map_template_transition_error)?;
  info!(
    request_id = %request_id.as_deref().unwrap_or("unavailable"),
    request_id_available = request_id.is_some(),
    template_id = %tid,
    "template disabled via GraphQL"
  );
  Ok(catalog_entry_type_with_kind(service, entry).await)
}

#[instrument(skip(ctx))]
pub(super) async fn enable_template(
  ctx: &Context<'_>,
  template_id: ID,
) -> Result<crate::graphql::template_registry::TemplateCatalogEntryType> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let request_id = template_registry_request_id(ctx);
  ensure_admin(ctx).await?;
  let service = crate::graphql::template_registry::require_template_registry(state).await?;
  let tid = Uuid::parse_str(template_id.as_str()).map_err(|_| async_graphql::Error::new("invalid template ID"))?;
  let actor = resolve_audit_actor(ctx).await;
  let entry = service
    .transition_catalog(
      tid,
      myoxus_domain::template_registry::TemplateStatus::Active,
      false,
      actor,
      state.audit_recorder(),
      "graphql",
    )
    .await
    .map_err(map_template_transition_error)?;
  info!(
    request_id = %request_id.as_deref().unwrap_or("unavailable"),
    request_id_available = request_id.is_some(),
    template_id = %tid,
    "template enabled via GraphQL"
  );
  Ok(catalog_entry_type_with_kind(service, entry).await)
}

#[instrument(skip(ctx))]
pub(super) async fn export_revision(
  ctx: &Context<'_>,
  revision_id: ID,
) -> Result<crate::graphql::template_registry::TemplateRevisionType> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let request_id = template_registry_request_id(ctx);
  ensure_admin(ctx).await?;
  let service = crate::graphql::template_registry::require_template_registry(state).await?;
  let rid = Uuid::parse_str(revision_id.as_str()).map_err(|_| async_graphql::Error::new("invalid revision ID"))?;
  let revision = service
    .store()
    .get_revision(rid)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?
    .ok_or_else(|| async_graphql::Error::new("revision not found"))?;
  if revision.state != myoxus_domain::template_registry::RevisionState::Published
    && revision.state != myoxus_domain::template_registry::RevisionState::Deprecated
  {
    return Err(async_graphql::Error::new(format!(
      "cannot export revision in state '{}' — only Published or Deprecated revisions can be exported",
      revision.state
    )));
  }
  info!(
    request_id = %request_id.as_deref().unwrap_or("unavailable"),
    request_id_available = request_id.is_some(),
    template_id = %revision.template_id,
    revision_id = %revision.id,
    revision_state = ?revision.state,
    "template revision metadata exported via GraphQL"
  );
  Ok(revision.into())
}

#[instrument(skip(ctx))]
pub(super) async fn trigger_drift_scan(ctx: &Context<'_>, workspace_id: String) -> Result<bool> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let request_id = template_registry_request_id(ctx);
  ensure_admin(ctx).await?;
  let _service = crate::graphql::template_registry::require_template_registry(state).await?;
  let ws_id = Uuid::parse_str(&workspace_id).map_err(|_| async_graphql::Error::new("invalid workspace ID"))?;
  let queue = state
    .redis_queue()
    .ok_or_else(|| async_graphql::Error::new("job queue not available"))?;
  let job_id = queue
    .enqueue(
      "template-registry",
      "template-registry.driftScanWorkspace",
      serde_json::json!({ "workspaceId": ws_id.to_string() }),
      myoxus_worker::JobOptions::default(),
    )
    .await
    .map_err(|e| async_graphql::Error::new(format!("failed to enqueue drift scan job: {e}")))?;
  info!(
    request_id = %request_id.as_deref().unwrap_or("unavailable"),
    request_id_available = request_id.is_some(),
    workspace_id = %ws_id,
    job_id = %job_id,
    "drift scan job enqueued via GraphQL"
  );
  Ok(true)
}

#[instrument(skip(ctx))]
pub(super) async fn bump_builder_version(
  ctx: &Context<'_>,
  slug: String,
) -> Result<crate::graphql::template_registry::BumpBuilderVersionResult> {
  ensure_admin(ctx).await?;
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let service = crate::graphql::template_registry::require_template_registry(state).await?;
  let (new_version, workspace_ids) = service
    .bump_builder_version(&slug)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;

  // The shared owner already attempted fanout; this is a target count.
  let workspaces_notified = workspace_ids.len() as i32;

  info!(slug = %slug, new_version, workspaces_notified, "builder version bumped via admin GQL");
  Ok(crate::graphql::template_registry::BumpBuilderVersionResult {
    slug,
    new_version: new_version as i32,
    workspaces_notified,
  })
}

#[instrument(skip(ctx))]
pub(super) async fn set_template_default_policy(
  ctx: &Context<'_>,
  input: crate::graphql::template_registry::SetTemplateDefaultPolicyInput,
) -> Result<bool> {
  ensure_admin(ctx).await?;
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let service = crate::graphql::template_registry::require_template_registry(state).await?;
  let template_id = Uuid::parse_str(&input.template_id).map_err(|_| "invalid template_id")?;
  let now = chrono::Utc::now();
  let policy = myoxus_domain::template_registry::TemplateDefaultPolicy {
    template_id,
    apply_to_new_workspaces: input.apply_to_new_workspaces,
    selection_mode: myoxus_domain::template_registry::SelectionMode::from(input.selection_mode),
    provisioning_mode: myoxus_domain::template_registry::ProvisioningMode::from(input.provisioning_mode),
    created_at: now,
    updated_at: now,
  };
  service
    .set_default_policy(policy)
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  Ok(true)
}

#[instrument(skip(ctx, input))]
pub(super) async fn set_workspace_template_override(
  ctx: &Context<'_>,
  input: crate::graphql::template_registry::SetWorkspaceTemplateOverrideInput,
) -> Result<bool> {
  let admin_user_id = ensure_admin_user_id(ctx).await?;
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
  let service = crate::graphql::template_registry::require_template_registry(state).await?;
  let workspace_uuid = Uuid::parse_str(&input.workspace_id).map_err(|_| "invalid workspace_id")?;
  let template_uuid = Uuid::parse_str(&input.template_id).map_err(|_| "invalid template_id")?;
  let provisioning_mode = input
    .provisioning_mode
    .map(myoxus_domain::template_registry::ProvisioningMode::from);

  service
    .set_workspace_template_override(
      workspace_uuid,
      template_uuid,
      input.is_enabled,
      provisioning_mode,
      Some(admin_user_id),
    )
    .await
    .map_err(crate::graphql::utils::map_gql_error)?;
  info!(
    workspace_id = %workspace_uuid,
    template_id = %template_uuid,
    enabled = input.is_enabled,
    admin_user_id = %admin_user_id,
    "admin set workspace template override"
  );
  Ok(true)
}

// Merged into `AdminRoot` via `MergedObject`.
#[derive(Default)]
pub(super) struct AdminTemplatesRoot;

#[async_graphql::Object]
impl AdminTemplatesRoot {
  /// List every editable template slot diagnostic for `mail` or standard `html` pages. Admin-only.
  #[graphql(name = "templateSlotOverrides")]
  async fn template_slot_overrides(
    &self,
    ctx: &Context<'_>,
    scope: crate::graphql::template_slot_overrides::TemplateSlotScopeGql,
  ) -> Result<Vec<crate::graphql::template_slot_overrides::TemplateSlotDiagnosticType>> {
    super::helpers::ensure_admin(ctx).await?;
    crate::graphql::template_slot_overrides::TemplateSlotOverridesRoot
      .template_slot_overrides(ctx, scope)
      .await
  }

  /// Fetch system default, effective merged, and raw override UTF-8 contents for one editable slot. Admin-only.
  #[graphql(name = "templateSlotContent")]
  async fn template_slot_content(
    &self,
    ctx: &Context<'_>,
    scope: crate::graphql::template_slot_overrides::TemplateSlotScopeGql,
    slot_path: String,
  ) -> Result<crate::graphql::template_slot_overrides::TemplateSlotContentType> {
    super::helpers::ensure_admin(ctx).await?;
    crate::graphql::template_slot_overrides::TemplateSlotOverridesRoot
      .template_slot_content(ctx, scope, slot_path)
      .await
  }

  /// Strictly validate and persist a single Mail or Standard HTML sparse slot override
  /// (auto-deleting when equivalent to the system default). Admin-only.
  #[graphql(name = "upsertTemplateSlotOverride")]
  async fn upsert_template_slot_override(
    &self,
    ctx: &Context<'_>,
    scope: crate::graphql::template_slot_overrides::TemplateSlotScopeGql,
    slot_path: String,
    content: String,
  ) -> Result<crate::graphql::template_slot_overrides::TemplateSlotDiagnosticType> {
    super::helpers::ensure_admin(ctx).await?;
    crate::graphql::template_slot_overrides::TemplateSlotOverridesRoot
      .upsert_template_slot_override(ctx, scope, slot_path, content)
      .await
  }

  /// Transactionally import a sparse `.zip` archive of Mail or Standard HTML slot overrides. Admin-only.
  #[graphql(name = "importTemplateSlotOverridesZip")]
  async fn import_template_slot_overrides_zip(
    &self,
    ctx: &Context<'_>,
    scope: crate::graphql::template_slot_overrides::TemplateSlotScopeGql,
    file: Upload,
  ) -> Result<crate::graphql::template_slot_overrides::TemplateSlotZipImportResultType> {
    super::helpers::ensure_admin(ctx).await?;
    crate::graphql::template_slot_overrides::TemplateSlotOverridesRoot
      .import_template_slot_overrides_zip(ctx, scope, file)
      .await
  }

  /// Reset one Mail or Standard HTML template slot override back to the release system default. Admin-only.
  #[graphql(name = "resetTemplateSlotOverride")]
  async fn reset_template_slot_override(
    &self,
    ctx: &Context<'_>,
    scope: crate::graphql::template_slot_overrides::TemplateSlotScopeGql,
    slot_path: String,
  ) -> Result<crate::graphql::template_slot_overrides::TemplateSlotDiagnosticType> {
    super::helpers::ensure_admin(ctx).await?;
    crate::graphql::template_slot_overrides::TemplateSlotOverridesRoot
      .reset_template_slot_override(ctx, scope, slot_path)
      .await
  }

  /// Reset all Mail or Standard HTML template slot overrides for a scope back to system defaults. Admin-only.
  #[graphql(name = "resetAllTemplateSlotOverrides")]
  async fn reset_all_template_slot_overrides(
    &self,
    ctx: &Context<'_>,
    scope: crate::graphql::template_slot_overrides::TemplateSlotScopeGql,
  ) -> Result<i32> {
    super::helpers::ensure_admin(ctx).await?;
    crate::graphql::template_slot_overrides::TemplateSlotOverridesRoot
      .reset_all_template_slot_overrides(ctx, scope)
      .await
  }

  /// Compile and render a live deterministic sample preview for an editable Mail slot without persisting. Admin-only.
  #[graphql(name = "previewMailTemplateSlot")]
  async fn preview_mail_template_slot(
    &self,
    ctx: &Context<'_>,
    slot_path: String,
    draft_content: Option<String>,
    locale: Option<String>,
  ) -> Result<crate::graphql::template_slot_overrides::MailTemplateSlotPreviewType> {
    super::helpers::ensure_admin(ctx).await?;
    crate::graphql::template_slot_overrides::TemplateSlotOverridesRoot
      .preview_mail_template_slot(ctx, slot_path, draft_content, locale)
      .await
  }

  /// Render a draft or effective Mail template slot and send a live test email to the current admin. Admin-only.
  #[graphql(name = "sendMailTemplateSlotTest")]
  async fn send_mail_template_slot_test(
    &self,
    ctx: &Context<'_>,
    slot_path: String,
    draft_content: Option<String>,
    locale: Option<String>,
  ) -> Result<bool> {
    super::helpers::ensure_admin(ctx).await?;
    crate::graphql::template_slot_overrides::TemplateSlotOverridesRoot
      .send_mail_template_slot_test(ctx, slot_path, draft_content, locale)
      .await
  }

  /// Compile and render a live deterministic sample preview for a standard HTML slot without persisting. Admin-only.
  #[graphql(name = "previewHtmlTemplateSlot")]
  async fn preview_html_template_slot(
    &self,
    ctx: &Context<'_>,
    slot_path: String,
    draft_content: Option<String>,
    locale: Option<String>,
  ) -> Result<crate::graphql::template_slot_overrides::HtmlTemplateSlotPreviewType> {
    super::helpers::ensure_admin(ctx).await?;
    crate::graphql::template_slot_overrides::TemplateSlotOverridesRoot
      .preview_html_template_slot(ctx, slot_path, draft_content, locale)
      .await
  }

  /// Read native workspace templates without importing or materializing sources.
  #[graphql(name = "workspaceTemplateSources")]
  async fn workspace_template_sources(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    #[graphql(default = 0)] skip: i32,
    #[graphql(default = 50)] take: i32,
  ) -> Result<crate::graphql::template_registry::WorkspaceTemplateSourcePageType> {
    self::workspace_template_sources(ctx, workspace_id, skip, take).await
  }

  /// List template catalog entries (replaces `templateRegistry { templateCatalog(...) }`).
  #[graphql(name = "templateCatalog")]
  async fn template_catalog(
    &self,
    ctx: &Context<'_>,
    #[graphql(default = 0)] skip: i64,
    #[graphql(default = 20)] take: i64,
    status: Option<crate::graphql::template_registry::TemplateStatusType>,
    kind: Option<String>,
  ) -> Result<Vec<crate::graphql::template_registry::TemplateCatalogEntryType>> {
    self::template_catalog(ctx, skip, take, status, kind).await
  }

  /// Count template catalog entries (replaces `templateRegistry { templateCatalogCount(...) }`).
  #[graphql(name = "templateCatalogCount")]
  async fn template_catalog_count(
    &self,
    ctx: &Context<'_>,
    status: Option<crate::graphql::template_registry::TemplateStatusType>,
    kind: Option<String>,
  ) -> Result<i64> {
    self::template_catalog_count(ctx, status, kind).await
  }

  /// List revisions for a template (replaces `templateRegistry { templateRevisions(...) }`).
  #[graphql(name = "templateRevisions")]
  async fn template_revisions(
    &self,
    ctx: &Context<'_>,
    template_id: ID,
    #[graphql(default = 0)] skip: i64,
    #[graphql(default = 20)] take: i64,
  ) -> Result<Vec<crate::graphql::template_registry::TemplateRevisionType>> {
    self::template_revisions(ctx, template_id, skip, take).await
  }

  /// List template assignments for a workspace (replaces `templateRegistry { templateAssignments(...) }`).
  #[graphql(name = "templateAssignments")]
  async fn template_assignments(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    #[graphql(default = 0)] skip: i64,
    #[graphql(default = 20)] take: i64,
  ) -> Result<Vec<crate::graphql::template_registry::WorkspaceTemplatePolicyType>> {
    self::template_assignments(ctx, workspace_id, skip, take).await
  }

  /// List template instances for a workspace (replaces `templateRegistry { workspaceTemplateInstances(...) }`).
  #[graphql(name = "workspaceTemplateInstances")]
  async fn workspace_template_instances(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
  ) -> Result<Vec<crate::graphql::template_registry::WorkspaceTemplateInstanceType>> {
    self::workspace_template_instances(ctx, workspace_id).await
  }

  /// List template jobs (replaces `templateRegistry { templateJobs(...) }`).
  #[graphql(name = "templateJobs")]
  async fn template_jobs(
    &self,
    ctx: &Context<'_>,
    #[graphql(default = 0)] skip: i64,
    #[graphql(default = 40)] take: i64,
  ) -> Result<Vec<crate::graphql::template_registry::TemplateJobType>> {
    self::template_jobs(ctx, skip, take).await
  }

  /// List all template default policies (admin only).
  ///
  /// Returns every configured template default policy. Used by the
  /// Default-Policies admin tab (P125-TPL-A-06).
  #[graphql(name = "templateDefaultPolicies")]
  #[instrument(skip(self, ctx))]
  async fn template_default_policies(
    &self,
    ctx: &Context<'_>,
  ) -> Result<Vec<crate::graphql::template_registry::TemplateDefaultPolicyType>> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    super::helpers::ensure_admin(ctx).await?;
    let Some(service) = crate::graphql::template_registry::optional_template_registry(state).await else {
      return Ok(vec![]);
    };
    let policies = service
      .list_default_policies()
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    info!(count = policies.len(), "template default policies listed via GraphQL");
    Ok(policies.into_iter().map(|p| p.into()).collect())
  }

  /// Import a template bundle (replaces `templateRegistry { importTemplate(...) }`).
  #[graphql(name = "importTemplate")]
  async fn import_template(
    &self,
    ctx: &Context<'_>,
    file: Upload,
  ) -> Result<crate::graphql::template_registry::TemplateImportResultType> {
    self::import_template(ctx, file).await
  }

  /// Publish a template revision (replaces `templateRegistry { publishRevision(...) }`).
  #[graphql(name = "publishRevision")]
  async fn publish_revision(
    &self,
    ctx: &Context<'_>,
    revision_id: ID,
  ) -> Result<crate::graphql::template_registry::TemplateRevisionType> {
    self::publish_revision(ctx, revision_id).await
  }

  /// Assign a template to a workspace (replaces `templateRegistry { assignTemplateToWorkspace(...) }`).
  #[graphql(name = "assignTemplateToWorkspace")]
  async fn assign_template_to_workspace(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    template_id: ID,
    selection_mode: crate::graphql::template_registry::SelectionModeType,
    selected_revision_id: Option<ID>,
    provisioning_mode: crate::graphql::template_registry::ProvisioningModeType,
  ) -> Result<crate::graphql::template_registry::WorkspaceTemplatePolicyType> {
    self::assign_template_to_workspace(
      ctx,
      workspace_id,
      template_id,
      selection_mode,
      selected_revision_id,
      provisioning_mode,
    )
    .await
  }

  /// Apply a selected usable revision to an existing manual-update assignment.
  #[graphql(name = "applyTemplateManualUpdate")]
  async fn apply_template_manual_update(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    template_id: ID,
    revision_id: ID,
  ) -> Result<crate::graphql::template_registry::WorkspaceTemplateInstanceType> {
    self::apply_template_manual_update(ctx, workspace_id, template_id, revision_id).await
  }

  /// Remove a template assignment (replaces `templateRegistry { removeTemplateAssignment(...) }`).
  #[graphql(name = "removeTemplateAssignment")]
  async fn remove_template_assignment(&self, ctx: &Context<'_>, policy_id: ID) -> Result<bool> {
    self::remove_template_assignment(ctx, policy_id).await
  }

  /// Trigger template reconcile for a workspace (replaces `templateRegistry { triggerReconcile(...) }`).
  #[graphql(name = "triggerReconcile")]
  async fn trigger_reconcile(&self, ctx: &Context<'_>, workspace_id: String) -> Result<bool> {
    self::trigger_reconcile(ctx, workspace_id).await
  }

  /// Retire a template assignment (replaces `templateRegistry { retireTemplateAssignment(...) }`).
  #[graphql(name = "retireTemplateAssignment")]
  async fn retire_template_assignment(&self, ctx: &Context<'_>, policy_id: ID) -> Result<bool> {
    self::retire_template_assignment(ctx, policy_id).await
  }

  /// Archive a template (replaces `templateRegistry { archiveTemplate(...) }`).
  #[graphql(name = "archiveTemplate")]
  async fn archive_template(
    &self,
    ctx: &Context<'_>,
    template_id: ID,
  ) -> Result<crate::graphql::template_registry::TemplateCatalogEntryType> {
    self::archive_template(ctx, template_id).await
  }

  /// Disable a template (replaces `templateRegistry { disableTemplate(...) }`).
  #[graphql(name = "disableTemplate")]
  async fn disable_template(
    &self,
    ctx: &Context<'_>,
    template_id: ID,
  ) -> Result<crate::graphql::template_registry::TemplateCatalogEntryType> {
    self::disable_template(ctx, template_id).await
  }

  /// Enable a template (replaces `templateRegistry { enableTemplate(...) }`).
  #[graphql(name = "enableTemplate")]
  async fn enable_template(
    &self,
    ctx: &Context<'_>,
    template_id: ID,
  ) -> Result<crate::graphql::template_registry::TemplateCatalogEntryType> {
    self::enable_template(ctx, template_id).await
  }

  /// Export a revision's metadata (replaces `templateRegistry { exportRevision(...) }`).
  #[graphql(name = "exportRevision")]
  async fn export_revision(
    &self,
    ctx: &Context<'_>,
    revision_id: ID,
  ) -> Result<crate::graphql::template_registry::TemplateRevisionType> {
    self::export_revision(ctx, revision_id).await
  }

  /// Trigger drift scan for a workspace (replaces `templateRegistry { triggerDriftScan(...) }`).
  #[graphql(name = "triggerDriftScan")]
  async fn trigger_drift_scan(&self, ctx: &Context<'_>, workspace_id: String) -> Result<bool> {
    self::trigger_drift_scan(ctx, workspace_id).await
  }

  /// Bump the builder_version of a builtin template slug.
  ///
  /// The shared owner commits one increment and attempts a reconcile hint.
  /// Returns the current version and target count, not delivery acknowledgements.
  #[graphql(name = "bumpBuilderVersion")]
  async fn bump_builder_version(
    &self,
    ctx: &Context<'_>,
    slug: String,
  ) -> Result<crate::graphql::template_registry::BumpBuilderVersionResult> {
    self::bump_builder_version(ctx, slug).await
  }

  /// Set a template default policy (admin only).
  ///
  /// Creates or updates the template catalog policy that drives
  /// automatic seeding of new workspaces.
  #[graphql(name = "setTemplateDefaultPolicy")]
  async fn set_template_default_policy(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::template_registry::SetTemplateDefaultPolicyInput,
  ) -> Result<bool> {
    self::set_template_default_policy(ctx, input).await
  }

  /// Set a per-workspace builtin-template override from the admin surface.
  ///
  /// The workspace-facing mutation is intentionally not used by the
  /// adminfrontend: operator actions must run through the AdminRoot auth
  /// contract and must not depend on the admin user being a member of the
  /// target workspace.
  #[graphql(name = "setWorkspaceTemplateOverride")]
  async fn set_workspace_template_override(
    &self,
    ctx: &Context<'_>,
    input: crate::graphql::template_registry::SetWorkspaceTemplateOverrideInput,
  ) -> Result<bool> {
    self::set_workspace_template_override(ctx, input).await
  }

  /// Update category/tags of a builtin template (admin only).
  ///
  /// Title/description/slug are locked for builtins — only category and tags
  /// are writable (§6.4 of the design doc).
  #[graphql(name = "updateBuiltinTemplateMetadata")]
  #[instrument(skip(self, ctx))]
  async fn update_builtin_template_metadata(
    &self,
    ctx: &Context<'_>,
    template_id: ID,
    category: Option<String>,
    tags: Option<Vec<String>>,
  ) -> Result<crate::graphql::template_registry::TemplateCatalogEntryType> {
    let state = ctx.data::<Arc<ApiState>>().map_err(|_| "ApiState missing")?;
    let user_id = super::helpers::ensure_admin_user_id(ctx).await?;
    let service = crate::graphql::template_registry::require_template_registry(state).await?;
    let tid = Uuid::parse_str(template_id.as_str()).map_err(|_| "invalid template_id")?;
    let entry = service
      .update_builtin_metadata(tid, category, tags, Some(user_id))
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    Ok(self::catalog_entry_type_with_kind(service, entry).await)
  }
}
