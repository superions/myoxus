//! Authenticated native template bundle downloads.
//!
//! `GET /api/admin/templates/export/{revision_id}` — admin-only binary download.
//! `POST /api/admin/templates/workspace-source/export` — current transactional source capture.

use std::sync::{Arc, OnceLock};

use axum::{
  body::Body,
  extract::{Path, Query, State},
  http::{HeaderMap, StatusCode, header},
  response::{IntoResponse, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use myoxus_application::template_registry::bundle;
use myoxus_application::{
  document_metadata::DocumentMetadataServiceError,
  document_template::{DocumentTemplateCaptureError, DocumentTemplateCaptureRequest, DocumentTemplateError},
  template_registry::source_export::{
    DocumentTemplateBundleMetadata, DocumentTemplateSourceExportError, LocalizedDocumentTemplateCapture,
    compose_source_export,
  },
};
use myoxus_domain::template_registry::{RevisionState, SelectionMode, TemplateRevision, TemplateStatus};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;
use tracing::{instrument, warn};
use uuid::Uuid;

static TEMPLATE_ASSET_PERMITS: OnceLock<Arc<Semaphore>> = OnceLock::new();

use crate::request_id::REQUEST_ID_HEADER;
use crate::state::ApiState;

/// Response header carrying the SHA-256 of the exported ZIP bytes.
const EXPORT_CONTAINER_CHECKSUM_HEADER: header::HeaderName =
  header::HeaderName::from_static("x-template-export-container-sha256");
/// Response header carrying the SHA-256 of the `content.template.zip` payload used for export.
const EXPORT_CONTENT_CHECKSUM_HEADER: header::HeaderName =
  header::HeaderName::from_static("x-template-export-content-sha256");

/// This endpoint accepts selection metadata, never uploaded document bodies.
pub(crate) const MAX_WORKSPACE_SOURCE_EXPORT_REQUEST_BYTES: usize = 64 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WorkspaceTemplateSourceSelection {
  doc_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WorkspaceTemplateSourceLocale {
  locale: String,
  source: WorkspaceTemplateSourceSelection,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WorkspaceTemplateSourceExportRequest {
  workspace_id: Uuid,
  source: WorkspaceTemplateSourceSelection,
  metadata: DocumentTemplateBundleMetadata,
  #[serde(default)]
  localized_sources: Vec<WorkspaceTemplateSourceLocale>,
}

type SourceExportFailure = (StatusCode, axum::Json<serde_json::Value>);

/// Download current persisted workspace sources without importing or publishing
/// them. The server captures current sources in one transaction and applies
/// ordinary source/asset ACLs. Discovery revisions are not preconditions.
#[instrument(skip_all)]
pub(crate) async fn workspace_template_source_export_handler(
  State(state): State<ApiState>,
  headers: HeaderMap,
  axum::Json(request): axum::Json<WorkspaceTemplateSourceExportRequest>,
) -> Result<impl IntoResponse, SourceExportFailure> {
  let actor_id = crate::require_admin_user(&state, &headers)
    .await
    .map_err(|status| source_export_failure(status, "UNAUTHORIZED", "Admin access is required", None))?;
  if !crate::graphql::template_registry::is_template_registry_enabled(&state).await {
    return Err(source_export_failure(
      StatusCode::SERVICE_UNAVAILABLE,
      "TEMPLATES_UNAVAILABLE",
      "template registry is not enabled",
      None,
    ));
  }
  let registry = state.template_registry().ok_or_else(|| {
    source_export_failure(
      StatusCode::SERVICE_UNAVAILABLE,
      "TEMPLATES_UNAVAILABLE",
      "template registry is unavailable",
      None,
    )
  })?;
  let limits = registry.zip_limits();
  if request.localized_sources.len() as u64 + 2 > limits.max_entries {
    return Err(source_export_failure(
      StatusCode::PAYLOAD_TOO_LARGE,
      "BUNDLE_LIMIT_EXCEEDED",
      "too many native language sources",
      None,
    ));
  }
  let templates = state.document_template_service().ok_or_else(|| {
    source_export_failure(
      StatusCode::SERVICE_UNAVAILABLE,
      "TEMPLATES_UNAVAILABLE",
      "document template service is unavailable",
      None,
    )
  })?;
  let assets = state.blob_service();
  let external_ids = std::iter::once(request.source.doc_id)
    .chain(
      request
        .localized_sources
        .iter()
        .map(|variant| variant.source.doc_id.clone()),
    )
    .collect();
  let captured = templates
    .capture_sources(
      DocumentTemplateCaptureRequest {
        actor_id,
        workspace_id: request.workspace_id,
        external_ids,
      },
      assets.as_ref(),
      limits,
    )
    .await
    .map_err(|error| source_capture_failure(error, "/source"))?;
  let mut captured = captured.into_iter();
  let source = captured.next().expect("capture includes its primary source");
  let localized = request
    .localized_sources
    .into_iter()
    .zip(captured)
    .map(|(variant, source)| LocalizedDocumentTemplateCapture {
      locale: variant.locale,
      source,
    })
    .collect::<Vec<_>>();
  let exported = compose_source_export(request.metadata, &source, &localized, limits).map_err(|error| match error {
    DocumentTemplateSourceExportError::InvalidMetadata(findings) => (
      StatusCode::UNPROCESSABLE_ENTITY,
      axum::Json(
        serde_json::json!({"code":"INVALID_METADATA", "error":"invalid native bundle metadata", "findings":findings}),
      ),
    ),
    DocumentTemplateSourceExportError::InvalidLocale => source_export_failure(
      StatusCode::UNPROCESSABLE_ENTITY,
      "INVALID_LOCALE_MAPPING",
      "each language requires exactly one selected native source",
      Some("/localizedSources"),
    ),
    DocumentTemplateSourceExportError::UnsupportedSource => source_export_failure(
      StatusCode::UNPROCESSABLE_ENTITY,
      "UNSUPPORTED_SOURCE",
      "only Page template sources can be exported",
      None,
    ),
    DocumentTemplateSourceExportError::InvalidContent => source_export_failure(
      StatusCode::UNPROCESSABLE_ENTITY,
      "INVALID_CONTENT",
      "native source bundle validation failed",
      None,
    ),
    DocumentTemplateSourceExportError::LimitExceeded => source_export_failure(
      StatusCode::PAYLOAD_TOO_LARGE,
      "BUNDLE_LIMIT_EXCEEDED",
      "native bundle exceeds configured archive limits",
      None,
    ),
  })?;
  tracing::info!(%actor_id, workspace_id = %request.workspace_id, locale_sources = localized.len(), "workspace template source bundle exported");
  Ok((
    StatusCode::OK,
    [
      (EXPORT_CONTAINER_CHECKSUM_HEADER, exported.container_checksum),
      (EXPORT_CONTENT_CHECKSUM_HEADER, exported.content_checksum),
      (header::CACHE_CONTROL, "no-store".to_owned()),
      (header::CONTENT_TYPE, "application/zip".to_owned()),
      (
        header::CONTENT_DISPOSITION,
        format!("attachment; filename=\"{}\"", exported.filename),
      ),
    ],
    exported.bytes,
  ))
}

fn source_capture_failure(error: DocumentTemplateCaptureError, path: &str) -> SourceExportFailure {
  use DocumentTemplateCaptureError as Error;
  let (status, code, message) = match error {
    // A source-scoped denial must not invalidate the valid global Admin session.
    Error::Template(DocumentTemplateError::Forbidden | DocumentTemplateError::NotFound)
    | Error::Template(DocumentTemplateError::Metadata(DocumentMetadataServiceError::NotFound)) => (
      StatusCode::NOT_FOUND,
      "SOURCE_UNAVAILABLE",
      "workspace template source is no longer available",
    ),
    Error::Template(DocumentTemplateError::InvalidDocumentKey) => (
      StatusCode::BAD_REQUEST,
      "INVALID_SOURCE",
      "invalid workspace template source identity",
    ),
    Error::UnsupportedContent
    | Error::Template(DocumentTemplateError::Content | DocumentTemplateError::InvalidVariables) => (
      StatusCode::UNPROCESSABLE_ENTITY,
      "UNSUPPORTED_CONTENT",
      "workspace template source contains unsupported native content",
    ),
    Error::UnsupportedReference => (
      StatusCode::UNPROCESSABLE_ENTITY,
      "UNSUPPORTED_REFERENCE",
      "workspace template source has unsupported or private dependencies",
    ),
    Error::AssetUnavailable => (
      StatusCode::UNPROCESSABLE_ENTITY,
      "ASSET_UNAVAILABLE",
      "a referenced source file is missing, deleted or incomplete",
    ),
    Error::LimitExceeded => (
      StatusCode::PAYLOAD_TOO_LARGE,
      "BUNDLE_LIMIT_EXCEEDED",
      "workspace template source exceeds configured archive limits",
    ),
    Error::Template(_) => (
      StatusCode::INTERNAL_SERVER_ERROR,
      "SOURCE_CAPTURE_FAILED",
      "workspace template source capture failed",
    ),
  };
  source_export_failure(status, code, message, Some(path))
}

fn source_export_failure(status: StatusCode, code: &str, message: &str, path: Option<&str>) -> SourceExportFailure {
  (
    status,
    axum::Json(serde_json::json!({"code":code, "error":message, "path":path})),
  )
}

/// Compute a hex-encoded SHA-256 digest for the provided bytes.
fn sha256_hex(bytes: &[u8]) -> String {
  let mut hasher = Sha256::new();
  hasher.update(bytes);
  hex::encode(hasher.finalize())
}

/// `GET /api/admin/templates/export/{revision_id}` — export a template revision as a ZIP bundle.
///
/// Admin-only. Validates the revision is in Published or Deprecated state,
/// reads the bundle content from blob storage, reconstructs the ZIP via
/// `TemplateRegistryService::export_revision`, and returns it with
/// `Content-Disposition: attachment`.
#[instrument(skip_all)]
pub async fn template_export_handler(
  State(state): State<ApiState>,
  Path(revision_id): Path<String>,
  headers: HeaderMap,
) -> Result<impl IntoResponse, (StatusCode, axum::Json<serde_json::Value>)> {
  let request_id = request_id_from_headers(&headers);
  // Admin auth check
  crate::require_admin_user(&state, &headers).await.map_err(|status| {
    warn!(
      request_id = %request_id.as_deref().unwrap_or("unavailable"),
      request_id_available = request_id.is_some(),
      status = %status.as_u16(),
      raw_revision_id = %revision_id,
      "unauthorized template export attempt"
    );
    (status, axum::Json(serde_json::json!({ "error": "unauthorized" })))
  })?;

  let rid = Uuid::parse_str(&revision_id).map_err(|_| {
    warn!(
      request_id = %request_id.as_deref().unwrap_or("unavailable"),
      request_id_available = request_id.is_some(),
      raw_revision_id = %revision_id,
      "invalid revision ID for template export"
    );
    (
      StatusCode::BAD_REQUEST,
      axum::Json(serde_json::json!({ "error": "invalid revision ID" })),
    )
  })?;

  if !crate::graphql::template_registry::is_template_registry_enabled(&state).await {
    warn!(
      request_id = %request_id.as_deref().unwrap_or("unavailable"),
      request_id_available = request_id.is_some(),
      revision_id = %rid,
      "template registry disabled during template export"
    );
    return Err((
      StatusCode::SERVICE_UNAVAILABLE,
      axum::Json(serde_json::json!({ "error": "template registry is not enabled" })),
    ));
  }

  let service = state.template_registry().ok_or_else(|| {
    warn!(
      request_id = %request_id.as_deref().unwrap_or("unavailable"),
      request_id_available = request_id.is_some(),
      revision_id = %rid,
      "template registry disabled during template export"
    );
    (
      StatusCode::SERVICE_UNAVAILABLE,
      axum::Json(serde_json::json!({ "error": "template registry is not enabled" })),
    )
  })?;

  // Load the revision
  let revision = service
    .store()
    .get_revision(rid)
    .await
    .map_err(|e| {
      warn!(
        request_id = %request_id.as_deref().unwrap_or("unavailable"),
        request_id_available = request_id.is_some(),
        error = %e,
        revision_id = %rid,
        "failed to load revision for export"
      );
      (
        StatusCode::INTERNAL_SERVER_ERROR,
        axum::Json(serde_json::json!({ "error": format!("failed to load revision: {e}") })),
      )
    })?
    .ok_or_else(|| {
      (
        StatusCode::NOT_FOUND,
        axum::Json(serde_json::json!({ "error": "revision not found" })),
      )
    })?;

  // Verify exportable state
  let rev_state = revision.state;
  if rev_state != myoxus_domain::template_registry::RevisionState::Published
    && rev_state != myoxus_domain::template_registry::RevisionState::Deprecated
  {
    warn!(
      request_id = %request_id.as_deref().unwrap_or("unavailable"),
      request_id_available = request_id.is_some(),
      revision_id = %rid,
      template_id = %revision.template_id,
      revision_state = ?rev_state,
      "template export rejected due to revision state"
    );
    return Err((
      StatusCode::CONFLICT,
      axum::Json(serde_json::json!({
          "error": format!("cannot export revision in state '{rev_state}' — only Published or Deprecated revisions can be exported")
      })),
    ));
  }

  // Read content blob
  let blob_id = revision.bundle_blob_id.as_deref().ok_or_else(|| {
    warn!(
      request_id = %request_id.as_deref().unwrap_or("unavailable"),
      request_id_available = request_id.is_some(),
      revision_id = %rid,
      template_id = %revision.template_id,
      "template export rejected because revision has no bundle blob"
    );
    (
      StatusCode::INTERNAL_SERVER_ERROR,
      axum::Json(serde_json::json!({ "error": "revision has no bundle_blob_id" })),
    )
  })?;

  let bundle_blob = state.storage().read_blob(blob_id).await.map_err(|e| {
    warn!(
      request_id = %request_id.as_deref().unwrap_or("unavailable"),
      request_id_available = request_id.is_some(),
      error = %e,
      revision_id = %rid,
      template_id = %revision.template_id,
      blob_id = %blob_id,
      "failed to read bundle blob for export"
    );
    (
      StatusCode::INTERNAL_SERVER_ERROR,
      axum::Json(serde_json::json!({ "error": format!("failed to read bundle blob: {e}") })),
    )
  })?;

  let zip_limits = revision_zip_limits(&state);
  let bundle_data = bundle_blob.data;
  let bundle_data_for_parse = bundle_data.clone();
  let parse_outcome =
    tokio::task::spawn_blocking(move || bundle::parse_bundle_with_limits(&bundle_data_for_parse, zip_limits))
      .await
      .map_err(|_| {
        (
          StatusCode::INTERNAL_SERVER_ERROR,
          axum::Json(serde_json::json!({ "error": "failed to parse stored template bundle" })),
        )
      })?;
  let parsed_bundle = match parse_outcome {
    Ok(parsed) => parsed,
    Err(e) => {
      // Backward compatibility: older revisions may still point to raw
      // content blobs instead of full bundle blobs.
      warn!(
        request_id = %request_id.as_deref().unwrap_or("unavailable"),
        request_id_available = request_id.is_some(),
        error = %e,
        revision_id = %rid,
        template_id = %revision.template_id,
        blob_id = %blob_id,
        "failed to parse stored template bundle for export, falling back to raw content blob"
      );
      bundle::ParsedBundle {
        manifest: bundle::Manifest {
          template_id: "legacy-template".to_string(),
          version: revision.version.clone(),
          title: "Legacy Template".to_string(),
          description: None,
          category: None,
          tags: Vec::new(),
          locale: None,
          kind: None,
          schema_version: None,
          min_server_version: None,
          checksum: None,
          preview_path: None,
          localized_contents: std::collections::BTreeMap::new(),
          title_policy: None,
          purpose: None,
          localized_titles: std::collections::BTreeMap::new(),
          localized_descriptions: std::collections::BTreeMap::new(),
          locales: std::collections::BTreeMap::new(),
          presentation: None,
          diagram: None,
        },
        content_bytes: bundle_data.to_vec(),
        localized_contents: std::collections::BTreeMap::new(),
        preview_bytes: None,
        layout_previews: std::collections::BTreeMap::new(),
        master_potx_bytes: None,
        diagram_sources: std::collections::BTreeMap::new(),
        diagram_previews: std::collections::BTreeMap::new(),
        format: bundle::BundleFormat::RawWorkspaceZip,
        ignored_entries: Vec::new(),
        bundle_checksum: String::new(),
        content_checksum: String::new(),
        parse_timings: bundle::ParseTimings {
          detect: std::time::Duration::from_secs(0),
          unpack: std::time::Duration::from_secs(0),
          normalize: std::time::Duration::from_secs(0),
        },
      }
    }
  };

  // Optionally read preview blob
  let preview_bytes = if let Some(preview_id) = revision.preview_blob_id.as_deref() {
    state
      .storage()
      .read_blob(preview_id)
      .await
      .ok()
      .map(|b| b.data.to_vec())
  } else {
    parsed_bundle.preview_bytes.clone()
  };

  // Build the export ZIP (preserving full presentation bundle entries when kind == "presentation")
  let zip_bytes = service
    .export_revision_bundle(rid, &parsed_bundle, preview_bytes.as_deref())
    .await
    .map_err(|e| {
      warn!(
        request_id = %request_id.as_deref().unwrap_or("unavailable"),
        request_id_available = request_id.is_some(),
        error = %e,
        revision_id = %rid,
        template_id = %revision.template_id,
        "failed to build export bundle"
      );
      (
        StatusCode::INTERNAL_SERVER_ERROR,
        axum::Json(serde_json::json!({ "error": format!("failed to build export bundle: {e}") })),
      )
    })?;

  // Look up the template slug for the filename
  let slug = service
    .store()
    .get_catalog_entry(revision.template_id)
    .await
    .ok()
    .flatten()
    .map(|e| e.slug)
    .unwrap_or_else(|| "template".to_string());

  let filename = format!("template-{}-{}.zip", slug, revision.version);
  // Keep the existing response contract intact; add explicit checksum headers.
  let container_checksum = sha256_hex(&zip_bytes);
  let content_checksum = if parsed_bundle.content_checksum.is_empty() {
    sha256_hex(&parsed_bundle.content_bytes)
  } else {
    parsed_bundle.content_checksum.clone()
  };
  tracing::info!(
    request_id = %request_id.as_deref().unwrap_or("unavailable"),
    request_id_available = request_id.is_some(),
    revision_id = %rid,
    template_id = %revision.template_id,
    template_slug = %slug,
    export_filename = %filename,
    container_checksum = %container_checksum,
    content_checksum = %content_checksum,
    "template export completed"
  );

  Ok((
    StatusCode::OK,
    [
      (EXPORT_CONTAINER_CHECKSUM_HEADER, container_checksum),
      (EXPORT_CONTENT_CHECKSUM_HEADER, content_checksum),
      (header::CACHE_CONTROL, "no-store".to_string()),
      (header::CONTENT_TYPE, "application/zip".to_string()),
      (
        header::CONTENT_DISPOSITION,
        format!("attachment; filename=\"{}\"", filename),
      ),
    ],
    zip_bytes,
  ))
}

/// `GET /api/admin/pdf-templates/export/{template_id}` — export a system or
/// custom PDF template bundle as a deterministic canonical `.zip`.
///
/// Admin-only. System-owned templates are packaged directly from the in-memory
/// system catalog (zero `pdf_template_files`/blob queries); custom uploads are
/// read from PostgreSQL + `PdfBlobStore`. Emits a durable `pdf_template.export`
/// audit event and returns `x-template-export-container-sha256`.
#[instrument(skip_all)]
pub async fn pdf_template_export_handler(
  State(state): State<ApiState>,
  Path(template_id): Path<String>,
  headers: HeaderMap,
) -> Result<impl IntoResponse, (StatusCode, axum::Json<serde_json::Value>)> {
  let request_id = request_id_from_headers(&headers);
  let admin_user_id = crate::require_admin_user(&state, &headers).await.map_err(|status| {
    warn!(
      request_id = %request_id.as_deref().unwrap_or("unavailable"),
      request_id_available = request_id.is_some(),
      status = %status.as_u16(),
      raw_template_id = %template_id,
      "unauthorized PDF template export attempt"
    );
    (status, axum::Json(serde_json::json!({ "error": "unauthorized" })))
  })?;

  let tid = Uuid::parse_str(&template_id).map_err(|_| {
    (
      StatusCode::BAD_REQUEST,
      axum::Json(serde_json::json!({ "error": "invalid PDF template ID" })),
    )
  })?;

  let repo = state.pdf_template_repo().ok_or_else(|| {
    (
      StatusCode::SERVICE_UNAVAILABLE,
      axum::Json(serde_json::json!({ "error": "PDF template repository is unavailable" })),
    )
  })?;

  let Some(tpl) = repo.get_by_id(tid).await.map_err(|e| {
    warn!(template_id = %tid, error = %e, "failed to load PDF template for export");
    (
      StatusCode::INTERNAL_SERVER_ERROR,
      axum::Json(serde_json::json!({ "error": format!("failed to load PDF template: {e}") })),
    )
  })?
  else {
    return Err((
      StatusCode::NOT_FOUND,
      axum::Json(serde_json::json!({ "error": "PDF template not found" })),
    ));
  };
  if tpl.deleted_at.is_some() {
    return Err((
      StatusCode::NOT_FOUND,
      axum::Json(serde_json::json!({ "error": "PDF template not found" })),
    ));
  }

  let permits = TEMPLATE_ASSET_PERMITS.get_or_init(|| Arc::new(Semaphore::new(8)));
  let _permit = permits.clone().acquire_owned().await.map_err(|_| {
    (
      StatusCode::SERVICE_UNAVAILABLE,
      axum::Json(serde_json::json!({ "error": "template export temporarily unavailable" })),
    )
  })?;

  let system_catalog = state.pdf_system_catalog();
  let (manifest_bytes, files) = if myoxus_infrastructure::pdf_export::is_system_pdf_template_row(&tpl) {
    let bundle = system_catalog
      .as_deref()
      .and_then(|catalog| catalog.get(&tpl.slug))
      .ok_or_else(|| {
        (
          StatusCode::INTERNAL_SERVER_ERROR,
          axum::Json(serde_json::json!({ "error": "system PDF template catalog unavailable" })),
        )
      })?;
    (bundle.manifest_bytes.clone(), bundle.files.clone())
  } else {
    let blob_store = state.pdf_blob_store().ok_or_else(|| {
      (
        StatusCode::SERVICE_UNAVAILABLE,
        axum::Json(serde_json::json!({ "error": "PDF blob store is unavailable" })),
      )
    })?;
    let pool = state.metrics_pool().ok_or_else(|| {
      (
        StatusCode::SERVICE_UNAVAILABLE,
        axum::Json(serde_json::json!({ "error": "database pool is unavailable" })),
      )
    })?;
    let manifest_bytes = serde_json::to_vec_pretty(&tpl.manifest).map_err(|e| {
      (
        StatusCode::INTERNAL_SERVER_ERROR,
        axum::Json(serde_json::json!({ "error": format!("failed to serialize PDF manifest: {e}") })),
      )
    })?;
    let rows = myoxus_infrastructure::pdf_export::list_files_for_template(&pool, tpl.id)
      .await
      .map_err(|e| {
        (
          StatusCode::INTERNAL_SERVER_ERROR,
          axum::Json(serde_json::json!({ "error": format!("failed to list PDF template files: {e}") })),
        )
      })?;
    let mut files = std::collections::BTreeMap::new();
    for row in rows {
      let bytes = blob_store.get_template_file(&row.blob_key).await.map_err(|e| {
        warn!(template_id = %tpl.id, file_path = %row.file_path, error = %e, "failed to read PDF template blob for export");
        (
          StatusCode::INTERNAL_SERVER_ERROR,
          axum::Json(serde_json::json!({ "error": format!("failed to read PDF template file: {e}") })),
        )
      })?;
      files.insert(row.file_path, bytes);
    }
    (manifest_bytes, files)
  };

  let slug_for_zip = tpl.slug.clone();
  let version_for_zip = tpl.version.clone();
  let exported = tokio::task::spawn_blocking(move || {
    myoxus_infrastructure::pdf_export::build_pdf_template_export_zip(
      &slug_for_zip,
      &version_for_zip,
      &manifest_bytes,
      &files,
    )
  })
  .await
  .map_err(|_| {
    (
      StatusCode::INTERNAL_SERVER_ERROR,
      axum::Json(serde_json::json!({ "error": "PDF template export task failed" })),
    )
  })?
  .map_err(|e| {
    (
      StatusCode::INTERNAL_SERVER_ERROR,
      axum::Json(serde_json::json!({ "error": format!("failed to build PDF template export ZIP: {e}") })),
    )
  })?;

  let actor = myoxus_domain::audit::AuditActor::user(admin_user_id, None);
  let audit_event = myoxus_domain::audit::AuditEvent::mutation(
    "pdf_template.export",
    myoxus_domain::audit::AuditCategory::PdfExportConfig,
    Some(myoxus_domain::audit::AuditTarget::entity(
      "pdf_template",
      tpl.id,
      Some(tpl.slug.clone()),
    )),
    actor,
    None,
    Some(serde_json::json!({
      "templateId": tpl.id.to_string(),
      "slug": tpl.slug,
      "version": tpl.version,
      "fileCount": exported.file_count,
      "containerSha256": exported.sha256,
    })),
  );
  state.audit_recorder().record(audit_event).await;

  tracing::info!(
    request_id = %request_id.as_deref().unwrap_or("unavailable"),
    request_id_available = request_id.is_some(),
    admin_user_id = %admin_user_id,
    template_id = %tpl.id,
    slug = %tpl.slug,
    version = %tpl.version,
    file_count = exported.file_count,
    container_checksum = %exported.sha256,
    "PDF template export completed"
  );

  Ok((
    StatusCode::OK,
    [
      (EXPORT_CONTAINER_CHECKSUM_HEADER, exported.sha256),
      (header::CACHE_CONTROL, "no-store".to_string()),
      (header::CONTENT_TYPE, "application/zip".to_string()),
      (
        header::CONTENT_DISPOSITION,
        format!("attachment; filename=\"{}\"", exported.filename),
      ),
    ],
    exported.bytes,
  ))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateSlotExportQuery {
  pub variant: Option<String>,
}

/// `GET /api/admin/templates/slots/{scope}/export?variant=system|effective` —
/// deterministic canonical `.zip` export of editable Mail or Standard HTML
/// template slots (`UT10-04`).
///
/// Admin-only. Excludes locked HTML OAuth/JS files and Mail binary assets so
/// exported archives can be edited locally and re-imported verbatim through
/// `importTemplateSlotOverridesZip` or `myoxus-cli templates overrides import`.
#[instrument(skip_all)]
pub async fn template_slot_export_handler(
  State(state): State<ApiState>,
  Path(scope_raw): Path<String>,
  Query(query): Query<TemplateSlotExportQuery>,
  headers: HeaderMap,
) -> Result<impl IntoResponse, (StatusCode, axum::Json<serde_json::Value>)> {
  let request_id = request_id_from_headers(&headers);
  let admin_user_id = crate::require_admin_user(&state, &headers).await.map_err(|status| {
    warn!(
      request_id = %request_id.as_deref().unwrap_or("unavailable"),
      request_id_available = request_id.is_some(),
      status = %status.as_u16(),
      scope = %scope_raw,
      "unauthorized template slot export attempt"
    );
    (status, axum::Json(serde_json::json!({ "error": "unauthorized" })))
  })?;

  let scope: myoxus_domain::template_slot_override::TemplateSlotScope =
    scope_raw
      .trim()
      .to_ascii_lowercase()
      .parse()
      .map_err(|err: String| (StatusCode::BAD_REQUEST, axum::Json(serde_json::json!({ "error": err }))))?;

  let variant = match query.variant.as_deref() {
    Some(raw) if !raw.trim().is_empty() => {
      myoxus_infrastructure::template_slot_override::TemplateSlotExportVariant::parse(raw)
        .map_err(|err| (StatusCode::BAD_REQUEST, axum::Json(serde_json::json!({ "error": err }))))?
    }
    _ => myoxus_infrastructure::template_slot_override::TemplateSlotExportVariant::Effective,
  };

  let permits = TEMPLATE_ASSET_PERMITS.get_or_init(|| Arc::new(Semaphore::new(8)));
  let _permit = permits.clone().acquire_owned().await.map_err(|_| {
    (
      StatusCode::SERVICE_UNAVAILABLE,
      axum::Json(serde_json::json!({ "error": "template export temporarily unavailable" })),
    )
  })?;

  let exported = match scope {
    myoxus_domain::template_slot_override::TemplateSlotScope::Mail => {
      let overlay = state.mail_overlay_catalog().ok_or_else(|| {
        (
          StatusCode::SERVICE_UNAVAILABLE,
          axum::Json(serde_json::json!({ "error": "mail template overlay catalog is unavailable" })),
        )
      })?;
      tokio::task::spawn_blocking(move || overlay.export_zip(variant))
        .await
        .map_err(|_| {
          (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(serde_json::json!({ "error": "mail slot export task failed" })),
          )
        })?
        .map_err(|err| {
          (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(serde_json::json!({ "error": err })),
          )
        })?
    }
    myoxus_domain::template_slot_override::TemplateSlotScope::Html => {
      let overlay = state.html_overlay_catalog().ok_or_else(|| {
        (
          StatusCode::SERVICE_UNAVAILABLE,
          axum::Json(serde_json::json!({ "error": "HTML template overlay catalog is unavailable" })),
        )
      })?;
      tokio::task::spawn_blocking(move || overlay.export_zip(variant))
        .await
        .map_err(|_| {
          (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(serde_json::json!({ "error": "HTML slot export task failed" })),
          )
        })?
        .map_err(|err| {
          (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(serde_json::json!({ "error": err })),
          )
        })?
    }
  };

  let actor = myoxus_domain::audit::AuditActor::user(admin_user_id, None);
  let target_id = scope.as_str().to_owned();
  state
    .audit_recorder()
    .record(myoxus_domain::audit::AuditEvent::mutation(
      "template_slot_override.export_zip",
      myoxus_domain::audit::AuditCategory::Template,
      Some(myoxus_domain::audit::AuditTarget {
        target_type: "template_slot_override".to_owned(),
        target_id: target_id.clone(),
        target_label: Some(target_id),
      }),
      actor,
      None,
      Some(serde_json::json!({
        "scope": scope.as_str(),
        "variant": variant.as_str(),
        "fileCount": exported.file_count,
        "containerSha256": exported.sha256,
      })),
    ))
    .await;

  tracing::info!(
    request_id = %request_id.as_deref().unwrap_or("unavailable"),
    request_id_available = request_id.is_some(),
    admin_user_id = %admin_user_id,
    scope = %scope,
    variant = variant.as_str(),
    file_count = exported.file_count,
    container_checksum = %exported.sha256,
    "template slot export completed"
  );

  Ok((
    StatusCode::OK,
    [
      (EXPORT_CONTAINER_CHECKSUM_HEADER, exported.sha256),
      (header::CACHE_CONTROL, "private, no-store".to_string()),
      (header::CONTENT_TYPE, "application/zip".to_string()),
      (
        header::CONTENT_DISPOSITION,
        format!("attachment; filename=\"{}\"", exported.filename),
      ),
    ],
    exported.bytes,
  ))
}

fn request_id_from_headers(headers: &HeaderMap) -> Option<String> {
  headers
    .get(REQUEST_ID_HEADER)
    .and_then(|value| value.to_str().ok())
    .filter(|value| !value.is_empty())
    .map(|value| value.to_string())
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplatePreviewQuery {
  #[serde(alias = "workspace_id")]
  pub workspace_id: Option<String>,
  #[allow(dead_code)]
  pub theme: Option<String>,
}

fn private_no_store_error(status: StatusCode) -> Response {
  (
    status,
    [(header::CACHE_CONTROL, "private, no-store"), (header::VARY, "Cookie")],
  )
    .into_response()
}

fn revision_zip_limits(state: &ApiState) -> bundle::TemplateBundleZipLimits {
  bundle::TemplateBundleZipLimits {
    max_entries: state.config.template_registry.zip_limits.max_entries as usize,
    max_single_file_size: state.config.template_registry.zip_limits.max_entry_uncompressed_size_mb * 1024 * 1024,
    max_total_uncompressed_size: state.config.template_registry.zip_limits.max_total_uncompressed_size_mb * 1024 * 1024,
    max_compression_ratio: state.config.template_registry.zip_limits.max_compression_ratio,
    max_path_length: state.config.template_registry.zip_limits.max_path_length as usize,
  }
}

async fn workspace_authorizes_revision(
  state: &ApiState,
  actor: Uuid,
  workspace_id: Uuid,
  revision: &TemplateRevision,
) -> Result<bool, StatusCode> {
  let Some(service) = state.template_registry() else {
    return Err(StatusCode::SERVICE_UNAVAILABLE);
  };
  if state
    .permission_service()
    .assert_template_catalog_read(actor, workspace_id)
    .await
    .is_err()
  {
    return Ok(false);
  }
  let policies = service
    .store()
    .list_policies_for_workspace(workspace_id)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
  let Some(policy) = policies
    .into_iter()
    .find(|policy| policy.is_enabled && policy.template_id == revision.template_id)
  else {
    return Ok(false);
  };
  match policy.selection_mode {
    SelectionMode::Published => Ok(revision.state == RevisionState::Published),
    SelectionMode::PinnedRevision => Ok(policy.selected_revision_id == Some(revision.id)),
  }
}

async fn authorize_template_revision_read(
  state: &ApiState,
  headers: &HeaderMap,
  revision_id_raw: &str,
  workspace_id_query: Option<&str>,
) -> Result<(TemplateRevision, String), StatusCode> {
  let cookies = crate::graphql::utils::parse_cookies(headers);
  let session_id = crate::graphql::utils::parse_uuid_cookie(&cookies, crate::graphql::utils::SESSION_COOKIE_NAME)
    .ok_or(StatusCode::UNAUTHORIZED)?;
  let snapshot = state
    .auth()
    .get_session_snapshot(session_id)
    .await
    .map_err(|_| StatusCode::UNAUTHORIZED)?
    .ok_or(StatusCode::UNAUTHORIZED)?;
  if snapshot.user.disabled {
    return Err(StatusCode::UNAUTHORIZED);
  }

  let rid = Uuid::parse_str(revision_id_raw).map_err(|_| StatusCode::BAD_REQUEST)?;
  // Validate query syntax before DB lookups so malformed `workspaceId` values cannot act as a
  // 400-vs-404 revision existence oracle.
  let requested_workspace_id = match workspace_id_query.map(str::trim).filter(|s| !s.is_empty()) {
    Some(ws_raw) => Some(Uuid::parse_str(ws_raw).map_err(|_| StatusCode::BAD_REQUEST)?),
    None => None,
  };
  if !crate::graphql::template_registry::is_template_registry_enabled(state).await {
    return Err(StatusCode::SERVICE_UNAVAILABLE);
  }
  let service = state.template_registry().ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
  let revision = service
    .store()
    .get_revision(rid)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .ok_or(StatusCode::NOT_FOUND)?;
  let entry = service
    .store()
    .get_catalog_entry(revision.template_id)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .ok_or(StatusCode::NOT_FOUND)?;

  if snapshot.user.is_admin {
    return Ok((revision, entry.slug));
  }

  if entry.status != TemplateStatus::Active
    || !matches!(revision.state, RevisionState::Published | RevisionState::Deprecated)
  {
    return Err(StatusCode::NOT_FOUND);
  }

  if let Some(ws_id) = requested_workspace_id {
    if workspace_authorizes_revision(state, snapshot.user.id, ws_id, &revision).await? {
      return Ok((revision, entry.slug));
    }
    // Uniform 404 for non-admin callers avoids a 403-vs-404 revision existence oracle.
    return Err(StatusCode::NOT_FOUND);
  }

  let workspaces = state
    .workspace()
    .list_workspaces(snapshot.user.id)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
  for ws in workspaces {
    if workspace_authorizes_revision(state, snapshot.user.id, ws.id, &revision).await? {
      return Ok((revision, entry.slug));
    }
  }
  Err(StatusCode::NOT_FOUND)
}

fn revision_variant_etag(revision: &TemplateRevision, variant: &str) -> Option<String> {
  let checksum = revision.checksum.as_deref().filter(|s| !s.is_empty())?;
  Some(format!(
    "\"{}\"",
    sha256_hex(format!("{}:{checksum}:{variant}", revision.id).as_bytes())
  ))
}

fn if_none_match_matches(headers: &HeaderMap, etag: &str) -> bool {
  headers
    .get_all(header::IF_NONE_MATCH)
    .iter()
    .filter_map(|value| value.to_str().ok())
    .any(|value| {
      value.split(',').any(|candidate| {
        let trimmed = candidate.trim();
        trimmed == etag || trimmed.strip_prefix("W/") == Some(etag) || trimmed == "*"
      })
    })
}

fn build_conditional_response(
  etag: &str,
  not_modified: bool,
  body: Vec<u8>,
  content_type: &str,
  filename_hint: &str,
) -> Result<Response, StatusCode> {
  let mut response = Response::new(if not_modified { Body::empty() } else { Body::from(body) });
  *response.status_mut() = if not_modified {
    StatusCode::NOT_MODIFIED
  } else {
    StatusCode::OK
  };
  let resp_headers = response.headers_mut();
  resp_headers.insert(
    header::ETAG,
    etag.parse().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
  );
  resp_headers.insert(
    header::CACHE_CONTROL,
    header::HeaderValue::from_static("private, no-cache"),
  );
  resp_headers.insert(header::VARY, header::HeaderValue::from_static("Cookie"));
  resp_headers.insert(
    header::CONTENT_TYPE,
    content_type.parse().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
  );
  super::blob::secure_download_headers(resp_headers, content_type, filename_hint)?;
  if content_type
    .split(';')
    .next()
    .unwrap_or(content_type)
    .trim()
    .eq_ignore_ascii_case("image/svg+xml")
  {
    resp_headers.insert(
      header::CONTENT_SECURITY_POLICY,
      header::HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; sandbox"),
    );
  }
  Ok(response)
}

fn conditional_binary_response(
  headers: &HeaderMap,
  bytes: Vec<u8>,
  content_type: &str,
  filename_hint: &str,
  precomputed_etag: Option<&str>,
) -> Result<Response, StatusCode> {
  let computed;
  let etag = match precomputed_etag {
    Some(tag) => tag,
    None => {
      computed = format!("\"{}\"", sha256_hex(&bytes));
      &computed
    }
  };
  let unchanged = if_none_match_matches(headers, etag);
  build_conditional_response(etag, unchanged, bytes, content_type, filename_hint)
}

/// `GET /api/templates/revisions/{revision_id}/preview` — authenticated cover preview (`image/webp` or legacy `image/svg+xml`).
#[instrument(skip_all)]
pub async fn template_revision_preview_handler(
  State(state): State<ApiState>,
  Path(revision_id): Path<String>,
  Query(query): Query<TemplatePreviewQuery>,
  headers: HeaderMap,
) -> Response {
  match serve_revision_preview(&state, &revision_id, query.workspace_id.as_deref(), &headers).await {
    Ok(response) => response,
    Err(status) => private_no_store_error(status),
  }
}

fn revision_is_presentation(revision: &TemplateRevision) -> bool {
  revision
    .manifest
    .as_ref()
    .and_then(|m| m.get("kind"))
    .and_then(serde_json::Value::as_str)
    .is_some_and(|kind| kind.eq_ignore_ascii_case("presentation"))
}

fn revision_is_diagram(revision: &TemplateRevision) -> bool {
  revision
    .manifest
    .as_ref()
    .and_then(|m| m.get("kind"))
    .and_then(serde_json::Value::as_str)
    .is_some_and(|kind| kind.eq_ignore_ascii_case("diagram"))
}

fn revision_diagram_entry(
  revision: &TemplateRevision,
  template_id: &str,
) -> Option<(bundle::DiagramTemplateFormat, bundle::DiagramTemplateEntry)> {
  let manifest: bundle::Manifest = serde_json::from_value(revision.manifest.clone()?).ok()?;
  if manifest.kind.as_deref() != Some("diagram") {
    return None;
  }
  let diagram = manifest.diagram?;
  let entry = diagram.templates.into_iter().find(|entry| entry.id == template_id)?;
  Some((diagram.format, entry))
}

fn revision_declares_layout(revision: &TemplateRevision, layout_id: &str) -> bool {
  revision
    .manifest
    .as_ref()
    .and_then(|m| m.get("presentation"))
    .and_then(|p| p.get("layouts"))
    .and_then(serde_json::Value::as_array)
    .is_some_and(|layouts| {
      layouts
        .iter()
        .any(|layout| layout.get("id").and_then(serde_json::Value::as_str) == Some(layout_id))
    })
}

async fn serve_revision_preview(
  state: &ApiState,
  revision_id: &str,
  workspace_id: Option<&str>,
  headers: &HeaderMap,
) -> Result<Response, StatusCode> {
  let (revision, slug) = authorize_template_revision_read(state, headers, revision_id, workspace_id).await?;
  let is_pres = revision_is_presentation(&revision);
  let adaptive = is_pres && super::presentation_theme::revision_is_theme_adaptive(&revision);
  let ws_uuid = workspace_id.and_then(|raw| Uuid::parse_str(raw.trim()).ok());
  let adaptive_palette = if adaptive {
    Some(super::presentation_theme::load_effective_presentation_palette(state, ws_uuid).await)
  } else {
    None
  };
  let variant = match adaptive_palette.as_ref() {
    Some(palette) => format!("cover:theme:{}", &palette.digest()[..16]),
    None => "cover".to_string(),
  };
  let early_etag = revision_variant_etag(&revision, &variant);
  // Only return a fast-path 304 when metadata already proves a preview exists;
  // otherwise resolve the preview bytes first so `If-None-Match: *` never turns a 404 into 304.
  if (revision.preview_blob_id.is_some() || is_pres)
    && let Some(ref etag) = early_etag
    && if_none_match_matches(headers, etag)
  {
    let (content_type, filename) = if is_pres {
      ("image/webp", "cover.webp")
    } else {
      ("image/svg+xml", "preview.svg")
    };
    return build_conditional_response(etag, true, Vec::new(), content_type, filename);
  }
  let bytes = if let Some(ref palette) = adaptive_palette {
    let limits = revision_zip_limits(state);
    match super::presentation_theme::resolve_rethemed_presentation_bundle(
      state, &revision, &slug, ws_uuid, palette, limits,
    )
    .await
    {
      Ok(rethemed) => rethemed.cover_preview_webp.clone(),
      Err(_) => extract_cover_from_revision_bundle(state, &revision).await?,
    }
  } else if let Some(preview_key) = revision.preview_blob_id.as_deref() {
    match state.storage().read_blob(preview_key).await {
      Ok(blob) => blob.data.to_vec(),
      Err(_) => extract_cover_from_revision_bundle(state, &revision).await?,
    }
  } else {
    extract_cover_from_revision_bundle(state, &revision).await?
  };
  let content_type = if bundle::is_valid_webp(&bytes) {
    "image/webp"
  } else {
    "image/svg+xml"
  };
  let filename = if content_type == "image/webp" {
    "cover.webp"
  } else {
    "preview.svg"
  };
  conditional_binary_response(headers, bytes, content_type, filename, early_etag.as_deref())
}

async fn extract_cover_from_revision_bundle(
  state: &ApiState,
  revision: &TemplateRevision,
) -> Result<Vec<u8>, StatusCode> {
  let bundle_key = revision.bundle_blob_id.as_deref().ok_or(StatusCode::NOT_FOUND)?;
  let permits = TEMPLATE_ASSET_PERMITS.get_or_init(|| Arc::new(Semaphore::new(8)));
  let _permit = permits
    .clone()
    .acquire_owned()
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
  let blob = state
    .storage()
    .read_blob(bundle_key)
    .await
    .map_err(|_| StatusCode::NOT_FOUND)?;
  let limits = revision_zip_limits(state);
  let data = blob.data;
  tokio::task::spawn_blocking(move || bundle::extract_bundle_preview_entry(&data, None, limits))
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_| StatusCode::NOT_FOUND)?
    .ok_or(StatusCode::NOT_FOUND)
}

/// `GET /api/templates/revisions/{revision_id}/layouts/{layout_id}/preview` — authenticated presentation layout WebP preview.
#[instrument(skip_all)]
pub async fn template_revision_layout_preview_handler(
  State(state): State<ApiState>,
  Path((revision_id, layout_id)): Path<(String, String)>,
  Query(query): Query<TemplatePreviewQuery>,
  headers: HeaderMap,
) -> Response {
  match serve_revision_layout_preview(
    &state,
    &revision_id,
    &layout_id,
    query.workspace_id.as_deref(),
    &headers,
  )
  .await
  {
    Ok(response) => response,
    Err(status) => private_no_store_error(status),
  }
}

async fn serve_revision_layout_preview(
  state: &ApiState,
  revision_id: &str,
  layout_id: &str,
  workspace_id: Option<&str>,
  headers: &HeaderMap,
) -> Result<Response, StatusCode> {
  let (revision, slug) = authorize_template_revision_read(state, headers, revision_id, workspace_id).await?;
  if !bundle::is_safe_preview_webp_path(&format!("previews/{layout_id}.webp")) {
    return Err(StatusCode::BAD_REQUEST);
  }
  // Confirm the revision is a presentation and actually declares this layout ID before
  // evaluating conditional headers or reading blobs (prevents `/layouts/cover/preview` and
  // `If-None-Match: *` 304 responses for nonexistent layouts).
  if !revision_is_presentation(&revision) || !revision_declares_layout(&revision, layout_id) {
    return Err(StatusCode::NOT_FOUND);
  }
  let adaptive = super::presentation_theme::revision_is_theme_adaptive(&revision);
  let ws_uuid = workspace_id.and_then(|raw| Uuid::parse_str(raw.trim()).ok());
  let adaptive_palette = if adaptive {
    Some(super::presentation_theme::load_effective_presentation_palette(state, ws_uuid).await)
  } else {
    None
  };
  let variant = match adaptive_palette.as_ref() {
    Some(palette) => format!("layout:{layout_id}:theme:{}", &palette.digest()[..16]),
    None => format!("layout:{layout_id}"),
  };
  let early_etag = revision_variant_etag(&revision, &variant);
  if let Some(ref etag) = early_etag
    && if_none_match_matches(headers, etag)
  {
    return build_conditional_response(etag, true, Vec::new(), "image/webp", &format!("{layout_id}.webp"));
  }
  let bytes = if let Some(ref palette) = adaptive_palette {
    let limits = revision_zip_limits(state);
    match super::presentation_theme::resolve_rethemed_presentation_bundle(
      state, &revision, &slug, ws_uuid, palette, limits,
    )
    .await
    {
      Ok(rethemed) => rethemed
        .layout_previews
        .get(layout_id)
        .cloned()
        .ok_or(StatusCode::NOT_FOUND)?,
      Err(_) => return Err(StatusCode::INTERNAL_SERVER_ERROR),
    }
  } else if let Some(layout_key) = revision
    .preview_blob_id
    .as_deref()
    .and_then(|cover_key| bundle::presentation_layout_preview_blob_key(cover_key, layout_id))
    && let Ok(blob) = state.storage().read_blob(&layout_key).await
  {
    blob.data.to_vec()
  } else {
    let bundle_key = revision.bundle_blob_id.as_deref().ok_or(StatusCode::NOT_FOUND)?;
    let permits = TEMPLATE_ASSET_PERMITS.get_or_init(|| Arc::new(Semaphore::new(8)));
    let _permit = permits
      .clone()
      .acquire_owned()
      .await
      .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let blob = state
      .storage()
      .read_blob(bundle_key)
      .await
      .map_err(|_| StatusCode::NOT_FOUND)?;
    let limits = revision_zip_limits(state);
    let data = blob.data;
    let lid = layout_id.to_string();
    tokio::task::spawn_blocking(move || bundle::extract_bundle_preview_entry(&data, Some(&lid), limits))
      .await
      .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
      .map_err(|_| StatusCode::NOT_FOUND)?
      .ok_or(StatusCode::NOT_FOUND)?
  };
  if !bundle::is_valid_webp(&bytes) {
    return Err(StatusCode::NOT_FOUND);
  }
  conditional_binary_response(
    headers,
    bytes,
    "image/webp",
    &format!("{layout_id}.webp"),
    early_etag.as_deref(),
  )
}

/// `GET /api/templates/revisions/{revision_id}/layouts` — authorized presentation layout snapshot payload.
#[instrument(skip_all)]
pub async fn template_revision_layouts_handler(
  State(state): State<ApiState>,
  Path(revision_id): Path<String>,
  Query(query): Query<TemplatePreviewQuery>,
  headers: HeaderMap,
) -> Response {
  match serve_revision_layouts(&state, &revision_id, query.workspace_id.as_deref(), &headers).await {
    Ok(response) => response,
    Err(status) => private_no_store_error(status),
  }
}

async fn serve_revision_layouts(
  state: &ApiState,
  revision_id: &str,
  workspace_id: Option<&str>,
  headers: &HeaderMap,
) -> Result<Response, StatusCode> {
  let (revision, slug) = authorize_template_revision_read(state, headers, revision_id, workspace_id).await?;
  if !revision_is_presentation(&revision) || revision.bundle_blob_id.is_none() {
    return Err(StatusCode::NOT_FOUND);
  }
  let adaptive = super::presentation_theme::revision_is_theme_adaptive(&revision);
  let ws_uuid = workspace_id.and_then(|raw| Uuid::parse_str(raw.trim()).ok());
  let adaptive_palette = if adaptive {
    Some(super::presentation_theme::load_effective_presentation_palette(state, ws_uuid).await)
  } else {
    None
  };
  let variant = match adaptive_palette.as_ref() {
    Some(palette) => format!("layouts:theme:{}", &palette.digest()[..16]),
    None => "layouts".to_string(),
  };
  let early_etag = revision_variant_etag(&revision, &variant);
  if let Some(ref etag) = early_etag
    && if_none_match_matches(headers, etag)
  {
    return build_conditional_response(etag, true, Vec::new(), "application/json", "layouts.json");
  }
  let bundle_zip_limits = revision_zip_limits(state);
  let registry_zip_limits = state.template_registry().map(|r| r.zip_limits()).unwrap_or_default();
  let template_id_str = revision.template_id.to_string();
  let revision_id_str = revision.id.to_string();
  let version = revision.version.clone();

  let data: Vec<u8> = if let Some(ref palette) = adaptive_palette {
    let rethemed = super::presentation_theme::resolve_rethemed_presentation_bundle(
      state,
      &revision,
      &slug,
      ws_uuid,
      palette,
      bundle_zip_limits,
    )
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    rethemed.bundle_bytes.clone()
  } else {
    let bundle_key = revision.bundle_blob_id.as_deref().ok_or(StatusCode::NOT_FOUND)?;
    let permits = TEMPLATE_ASSET_PERMITS.get_or_init(|| Arc::new(Semaphore::new(8)));
    let _permit = permits
      .clone()
      .acquire_owned()
      .await
      .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    state
      .storage()
      .read_blob(bundle_key)
      .await
      .map_err(|_| StatusCode::NOT_FOUND)?
      .data
      .to_vec()
  };

  let body_bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, StatusCode> {
    let (manifest, layouts_zip) = bundle::extract_presentation_layouts_payload_from_bundle(&data, bundle_zip_limits)
      .map_err(|_| StatusCode::NOT_FOUND)?;
    let presentation = manifest.presentation.as_ref().ok_or(StatusCode::NOT_FOUND)?;
    let prepared =
      myoxus_application::template_registry::prepare_presentation_layouts_payload(&layouts_zip, registry_zip_limits)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let assets: Vec<serde_json::Value> = prepared
      .assets
      .into_iter()
      .map(|asset| {
        serde_json::json!({
          "key": asset.key,
          "sha256": asset.sha256,
          "mime": asset.mime,
          "dataBase64": B64.encode(&asset.bytes),
        })
      })
      .collect();
    let payload = serde_json::json!({
      "templateId": template_id_str,
      "slug": slug,
      "revisionId": revision_id_str,
      "version": version,
      "title": manifest.title,
      "presentation": presentation,
      "yjsUpdateBase64": B64.encode(&prepared.update),
      "assets": assets,
    });
    serde_json::to_vec(&payload).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
  })
  .await
  .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;

  conditional_binary_response(
    headers,
    body_bytes,
    "application/json",
    "layouts.json",
    early_etag.as_deref(),
  )
}

/// `GET /api/templates/revisions/{revision_id}/diagrams/{template_id}` — authenticated, ETag-cached
/// Mermaid (`.mmd`) or BPMN 2.0 (`.bpmn`) source download from a stored canonical diagram bundle.
#[instrument(skip_all)]
pub async fn template_revision_diagram_source_handler(
  State(state): State<ApiState>,
  Path((revision_id, template_id)): Path<(String, String)>,
  Query(query): Query<TemplatePreviewQuery>,
  headers: HeaderMap,
) -> Response {
  match serve_revision_diagram_asset(
    &state,
    &revision_id,
    &template_id,
    false,
    query.workspace_id.as_deref(),
    &headers,
  )
  .await
  {
    Ok(response) => response,
    Err(status) => private_no_store_error(status),
  }
}

/// `GET /api/templates/revisions/{revision_id}/diagrams/{template_id}/preview` — authenticated,
/// sandboxed SVG thumbnail preview for an individual diagram template entry (`404` when absent).
#[instrument(skip_all)]
pub async fn template_revision_diagram_preview_handler(
  State(state): State<ApiState>,
  Path((revision_id, template_id)): Path<(String, String)>,
  Query(query): Query<TemplatePreviewQuery>,
  headers: HeaderMap,
) -> Response {
  match serve_revision_diagram_asset(
    &state,
    &revision_id,
    &template_id,
    true,
    query.workspace_id.as_deref(),
    &headers,
  )
  .await
  {
    Ok(response) => response,
    Err(status) => private_no_store_error(status),
  }
}

async fn serve_revision_diagram_asset(
  state: &ApiState,
  revision_id: &str,
  template_id: &str,
  preview: bool,
  workspace_id: Option<&str>,
  headers: &HeaderMap,
) -> Result<Response, StatusCode> {
  let (revision, _slug) = authorize_template_revision_read(state, headers, revision_id, workspace_id).await?;
  if !bundle::is_valid_diagram_template_id(template_id) {
    return Err(StatusCode::BAD_REQUEST);
  }
  if !revision_is_diagram(&revision) || revision.bundle_blob_id.is_none() {
    return Err(StatusCode::NOT_FOUND);
  }
  let Some((format, entry)) = revision_diagram_entry(&revision, template_id) else {
    return Err(StatusCode::NOT_FOUND);
  };
  if preview && entry.preview_path.is_none() {
    return Err(StatusCode::NOT_FOUND);
  }

  let (content_type, filename, variant) = if preview {
    (
      "image/svg+xml",
      format!("{template_id}.svg"),
      format!("diagram:{template_id}:preview"),
    )
  } else {
    (
      format.source_content_type(),
      format!("{template_id}{}", format.file_extension()),
      format!("diagram:{template_id}:source"),
    )
  };
  let early_etag = revision_variant_etag(&revision, &variant);
  if let Some(ref etag) = early_etag
    && if_none_match_matches(headers, etag)
  {
    return build_conditional_response(etag, true, Vec::new(), content_type, &filename);
  }

  let bundle_key = revision.bundle_blob_id.as_deref().ok_or(StatusCode::NOT_FOUND)?;
  let permits = TEMPLATE_ASSET_PERMITS.get_or_init(|| Arc::new(Semaphore::new(8)));
  let _permit = permits
    .clone()
    .acquire_owned()
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
  let blob = state
    .storage()
    .read_blob(bundle_key)
    .await
    .map_err(|_| StatusCode::NOT_FOUND)?;
  let limits = revision_zip_limits(state);
  let data = blob.data;
  let tid = template_id.to_string();
  let asset =
    tokio::task::spawn_blocking(move || bundle::extract_diagram_entry_from_bundle(&data, &tid, preview, limits))
      .await
      .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
      .map_err(|_| StatusCode::NOT_FOUND)?
      .ok_or(StatusCode::NOT_FOUND)?;

  conditional_binary_response(
    headers,
    asset.bytes,
    content_type,
    &asset.filename,
    early_etag.as_deref(),
  )
}
