// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Authenticated PowerPoint (`.pptx`/`.potx`/`.ppsx`/`.ppt`/`.pot`/`.pps`) import,
//! blob conversion, read-only preview, and `.pptx` export handlers using workspace page
//! lifecycle, document ACL, and approved server typography owners.

use std::sync::{Arc, OnceLock};

use axum::{
  Json,
  body::Bytes,
  extract::{Multipart, Path, State, multipart::MultipartRejection},
  http::{HeaderMap, StatusCode},
  response::{IntoResponse, Response},
};
use myoxus_application::doc::DocSpaceKind;
use myoxus_application::ports::{
  blob::BlobKey,
  blob_service::{AttachmentBlobError, BlobService},
};
use myoxus_application::{
  docx::ConversionWarning,
  permission::{AccessController, WorkspaceResource},
  pptx::{self, PptxExportError, PptxImportError},
};
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::state::ApiState;

const MAX_UPLOAD: usize = 100 * 1024 * 1024;
const MAX_EXPORT_REQUEST_BYTES: usize = 4096;
const MULTIPART_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
const PPTX_MIME: &str = "application/vnd.openxmlformats-officedocument.presentationml.presentation";
static UPLOAD_PERMITS: OnceLock<Arc<Semaphore>> = OnceLock::new();
static IMPORT_PERMITS: OnceLock<Arc<Semaphore>> = OnceLock::new();
static PREVIEW_PERMITS: OnceLock<Arc<Semaphore>> = OnceLock::new();
static EXPORT_PERMITS: OnceLock<Arc<Semaphore>> = OnceLock::new();

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PptxFromBlobRequest {
  pub blob_key: String,
  pub filename: String,
  #[serde(default)]
  pub folder_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PptxPreviewRequest {
  pub blob_key: String,
  pub filename: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PptxErrorBody {
  code: &'static str,
  message: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PptxImportResponse {
  id: String,
  title: String,
  slide_count: usize,
  warnings: Vec<ConversionWarning>,
  best_effort: bool,
}

/// Optional JSON body accepted by `POST /api/workspaces/{workspace_id}/docs/{guid}/export/pptx`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExportPptxRequest {
  #[serde(default)]
  pub template_id: Option<String>,
  #[serde(default)]
  pub template_revision_id: Option<String>,
}

fn error(status: StatusCode, code: &'static str, message: &'static str) -> Response {
  (status, Json(PptxErrorBody { code, message })).into_response()
}

pub(crate) fn is_supported_pptx_filename(filename: &str) -> bool {
  let lower = filename.trim().to_ascii_lowercase();
  lower.ends_with(".pptx")
    || lower.ends_with(".potx")
    || lower.ends_with(".ppsx")
    || lower.ends_with(".ppt")
    || lower.ends_with(".pot")
    || lower.ends_with(".pps")
}

pub(crate) fn pptx_content_disposition(title: &str) -> String {
  let trimmed = title.trim();
  let lower = trimmed.to_ascii_lowercase();
  let stem = if lower.ends_with(".pptx") || lower.ends_with(".potx") || lower.ends_with(".ppsx") {
    &trimmed[..trimmed.len().saturating_sub(5)]
  } else if lower.ends_with(".ppt") || lower.ends_with(".pot") || lower.ends_with(".pps") {
    &trimmed[..trimmed.len().saturating_sub(4)]
  } else {
    trimmed
  };
  let stem: String = stem
    .chars()
    .take(180)
    .map(|c| {
      if c.is_control() || matches!(c, '/' | '\\' | '?' | '%' | '*' | ':' | '|' | '"' | '<' | '>') {
        '-'
      } else {
        c
      }
    })
    .collect();
  let stem = stem.trim_matches([' ', '.']);
  let stem = if stem.is_empty() { "presentation" } else { stem };
  let ascii: String = stem.chars().map(|c| if c.is_ascii() { c } else { '-' }).collect();
  format!(
    "attachment; filename=\"{ascii}.pptx\"; filename*=UTF-8''{}",
    urlencoding::encode(&format!("{stem}.pptx"))
  )
}

fn map_import_error(error_value: PptxImportError) -> Response {
  match error_value {
    PptxImportError::Invalid => error(
      StatusCode::UNPROCESSABLE_ENTITY,
      "unreadable_pptx",
      "This is not a readable PowerPoint presentation.",
    ),
    PptxImportError::Encrypted => error(
      StatusCode::UNPROCESSABLE_ENTITY,
      "encrypted_pptx",
      "Password-protected PowerPoint files are not supported.",
    ),
    PptxImportError::TooLarge => error(
      StatusCode::PAYLOAD_TOO_LARGE,
      "pptx_too_large",
      "The PowerPoint presentation exceeds the import limits.",
    ),
    PptxImportError::Empty => error(
      StatusCode::UNPROCESSABLE_ENTITY,
      "empty_pptx",
      "No slides were found in this PowerPoint presentation.",
    ),
    PptxImportError::Conversion => error(
      StatusCode::INTERNAL_SERVER_ERROR,
      "conversion_failed",
      "The PowerPoint presentation could not be converted.",
    ),
    PptxImportError::Storage(myoxus_application::auth::AuthError::ActionForbidden) => error(
      StatusCode::FORBIDDEN,
      "create_denied",
      "You do not have permission to create presentations in this folder.",
    ),
    PptxImportError::Storage(myoxus_application::auth::AuthError::StorageQuotaExceeded { .. }) => error(
      StatusCode::INSUFFICIENT_STORAGE,
      "quota_exceeded",
      "Workspace storage quota exceeded.",
    ),
    PptxImportError::Storage(myoxus_application::auth::AuthError::InvalidInput(ref msg))
      if msg == "MIX_WORKBOOK_DESTINATION_UNAVAILABLE" =>
    {
      error(
        StatusCode::BAD_REQUEST,
        "invalid_folder",
        "The target folder is no longer available.",
      )
    }
    PptxImportError::Storage(err) => error(
      crate::document_access::status_from_auth_error(err),
      "import_failed",
      "The presentation document could not be created.",
    ),
  }
}

fn map_export_error(error_value: PptxExportError) -> Response {
  match error_value {
    PptxExportError::EmptyDeck => error(
      StatusCode::UNPROCESSABLE_ENTITY,
      "empty_pptx",
      "This document has no Edgeless slide frames to export.",
    ),
    PptxExportError::TooLarge => error(
      StatusCode::PAYLOAD_TOO_LARGE,
      "pptx_too_large",
      "The presentation exceeds the export limits.",
    ),
    PptxExportError::InvalidMaster => error(
      StatusCode::UNPROCESSABLE_ENTITY,
      "invalid_template_master",
      "The requested presentation template master could not be loaded.",
    ),
    PptxExportError::Forbidden => error(
      StatusCode::FORBIDDEN,
      "template_access_denied",
      "Access to the requested presentation template is denied.",
    ),
    PptxExportError::Conversion => error(
      StatusCode::INTERNAL_SERVER_ERROR,
      "conversion_failed",
      "The presentation could not be exported.",
    ),
    PptxExportError::Storage(cause) => error(
      crate::document_access::status_from_auth_error(cause),
      "export_failed",
      "The presentation could not be exported.",
    ),
  }
}

fn parse_optional_export_request(body: &Bytes) -> Result<ExportPptxRequest, ()> {
  if body.len() > MAX_EXPORT_REQUEST_BYTES {
    return Err(());
  }
  if body.is_empty() || body.iter().all(|b| b.is_ascii_whitespace()) {
    return Ok(ExportPptxRequest::default());
  }
  Json::<ExportPptxRequest>::from_bytes(body)
    .map(|Json(req)| req)
    .map_err(|_| ())
}

async fn resolve_authorized_master_potx(
  state: &ApiState,
  actor: Uuid,
  workspace: Uuid,
  request_opts: &ExportPptxRequest,
  bound_template_id: Option<&str>,
) -> Result<Option<Vec<u8>>, PptxExportError> {
  use myoxus_application::template_registry::bundle::TemplateBundleZipLimits;
  use myoxus_domain::template_registry::{RevisionState, SelectionMode, TemplateStatus};

  let explicit_template = request_opts
    .template_id
    .as_deref()
    .map(str::trim)
    .filter(|s| !s.is_empty());
  let explicit_revision = request_opts
    .template_revision_id
    .as_deref()
    .map(str::trim)
    .filter(|s| !s.is_empty());
  let explicit = explicit_template.is_some() || explicit_revision.is_some();

  let template_selector = if explicit {
    explicit_template
  } else {
    bound_template_id.map(str::trim).filter(|s| !s.is_empty())
  };
  if template_selector.is_none() && explicit_revision.is_none() {
    return Ok(None);
  }

  if !crate::graphql::template_registry::is_template_registry_enabled(state).await {
    return if explicit {
      Err(PptxExportError::InvalidMaster)
    } else {
      Ok(None)
    };
  }

  let Some(registry) = state.template_registry() else {
    return if explicit {
      Err(PptxExportError::InvalidMaster)
    } else {
      Ok(None)
    };
  };

  if let Err(err) = state
    .permission_service()
    .assert_template_catalog_read(actor, workspace)
    .await
  {
    if explicit {
      return match err {
        myoxus_application::auth::AuthError::ActionForbidden => Err(PptxExportError::Forbidden),
        other => Err(PptxExportError::Storage(other)),
      };
    }
    tracing::debug!(%workspace, "skipping bound presentation template master for caller without catalog read");
    return Ok(None);
  }

  let fail = |reason: &str| -> Result<Option<Vec<u8>>, PptxExportError> {
    if explicit {
      Err(PptxExportError::InvalidMaster)
    } else {
      tracing::warn!(%workspace, reason, "ignoring unavailable bound presentation template during PPTX export");
      Ok(None)
    }
  };

  let policies = registry
    .store()
    .list_policies_for_workspace(workspace)
    .await
    .map_err(PptxExportError::Storage)?;

  let (entry, revision) = if let Some(rev_raw) = explicit_revision {
    let Ok(rev_id) = Uuid::parse_str(rev_raw) else {
      return fail("invalid revision id");
    };
    let Some(revision) = registry
      .store()
      .get_revision(rev_id)
      .await
      .map_err(PptxExportError::Storage)?
    else {
      return fail("revision not found");
    };
    if !matches!(revision.state, RevisionState::Published | RevisionState::Deprecated) {
      return fail("revision is not published or deprecated");
    }
    let Some(entry) = registry
      .store()
      .get_catalog_entry(revision.template_id)
      .await
      .map_err(PptxExportError::Storage)?
    else {
      return fail("catalog entry not found");
    };
    if entry.status != TemplateStatus::Active {
      return fail("template is not active");
    }
    if let Some(sel) = template_selector
      && sel != entry.slug
      && Uuid::parse_str(sel).ok() != Some(entry.id)
    {
      return fail("revision does not belong to requested template");
    }
    let Some(policy) = policies.iter().find(|p| p.is_enabled && p.template_id == entry.id) else {
      return fail("template is not authorized for workspace");
    };
    match policy.selection_mode {
      SelectionMode::Published => {
        if revision.state != RevisionState::Published {
          return fail("deprecated revision is not authorized under published selection policy");
        }
      }
      SelectionMode::PinnedRevision => {
        if policy.selected_revision_id != Some(revision.id) {
          return fail("revision does not match pinned workspace policy");
        }
      }
    }
    (entry, revision)
  } else {
    let sel = template_selector.expect("checked non-empty above");
    let entry = if let Ok(id) = Uuid::parse_str(sel) {
      registry
        .store()
        .get_catalog_entry(id)
        .await
        .map_err(PptxExportError::Storage)?
    } else {
      registry
        .store()
        .get_catalog_entry_by_slug(sel)
        .await
        .map_err(PptxExportError::Storage)?
    };
    let Some(entry) = entry else {
      return fail("template not found");
    };
    if entry.status != TemplateStatus::Active {
      return fail("template is not active");
    }
    let Some(policy) = policies.iter().find(|p| p.is_enabled && p.template_id == entry.id) else {
      return fail("template is not authorized for workspace");
    };
    let revision = match policy.selection_mode {
      SelectionMode::Published => registry
        .store()
        .get_latest_published_revision(entry.id)
        .await
        .map_err(PptxExportError::Storage)?,
      SelectionMode::PinnedRevision => match policy.selected_revision_id {
        Some(rev_id) => registry
          .store()
          .get_revision(rev_id)
          .await
          .map_err(PptxExportError::Storage)?,
        None => None,
      },
    };
    let Some(revision) = revision else {
      return fail("template has no usable revision");
    };
    let revision_allowed = match policy.selection_mode {
      SelectionMode::Published => revision.state == RevisionState::Published,
      SelectionMode::PinnedRevision => matches!(revision.state, RevisionState::Published | RevisionState::Deprecated),
    };
    if !revision_allowed {
      return fail("resolved revision is not usable");
    }
    (entry, revision)
  };

  let is_presentation = revision
    .manifest
    .as_ref()
    .and_then(|m| m.get("kind"))
    .and_then(serde_json::Value::as_str)
    == Some("presentation");
  if !is_presentation {
    return fail("selected template is not a presentation template");
  }

  let Some(bundle_blob_id) = revision.bundle_blob_id.as_deref() else {
    return fail("presentation revision has no bundle blob");
  };
  let blob = match state.storage().read_blob(bundle_blob_id).await {
    Ok(blob) => blob,
    Err(_) => return fail("failed to read presentation bundle blob"),
  };

  let zip_limits = TemplateBundleZipLimits {
    max_entries: state.config.template_registry.zip_limits.max_entries as usize,
    max_single_file_size: state.config.template_registry.zip_limits.max_entry_uncompressed_size_mb * 1024 * 1024,
    max_total_uncompressed_size: state.config.template_registry.zip_limits.max_total_uncompressed_size_mb * 1024 * 1024,
    max_compression_ratio: state.config.template_registry.zip_limits.max_compression_ratio,
    max_path_length: state.config.template_registry.zip_limits.max_path_length as usize,
  };
  if super::presentation_theme::revision_is_theme_adaptive(&revision) {
    let palette = super::presentation_theme::load_effective_presentation_palette(state, Some(workspace)).await;
    if let Ok(rethemed) = super::presentation_theme::resolve_rethemed_presentation_bundle(
      state,
      &revision,
      &entry.slug,
      Some(workspace),
      &palette,
      zip_limits,
    )
    .await
    {
      tracing::debug!(%workspace, template_slug = %entry.slug, "resolved theme-adaptive master.potx for PPTX export");
      return Ok(Some(rethemed.master_potx_bytes.clone()));
    }
  }
  let blob_data = blob.data;
  match tokio::task::spawn_blocking(move || pptx::extract_master_potx_from_bundle(&blob_data, zip_limits)).await {
    Ok(Ok(master)) => {
      tracing::debug!(%workspace, template_slug = %entry.slug, has_master = master.is_some(), "resolved presentation template master for PPTX export");
      Ok(master)
    }
    _ => fail("presentation bundle master.potx extraction failed"),
  }
}

async fn publish_created_presentation(
  state: &ApiState,
  workspace: Uuid,
  actor: Uuid,
  parsed: pptx::PreparedPptx,
  folder_id: Option<String>,
) -> Result<pptx::ImportedPptx, PptxImportError> {
  let resource = WorkspaceResource {
    user_id: actor,
    workspace_id: workspace,
  };
  state
    .permission_service()
    .assert(&resource, WorkspaceAction::CreateDoc)
    .await
    .map_err(PptxImportError::Storage)?;
  if folder_id.is_some() {
    state
      .permission_service()
      .assert(&resource, WorkspaceAction::OrganizeUpdate)
      .await
      .map_err(PptxImportError::Storage)?;
  }

  let metadata_service = state.document_metadata_service();
  let result = pptx::publish_pptx(
    parsed,
    workspace,
    actor,
    state.blob(),
    state.doc(),
    metadata_service.as_ref(),
    folder_id,
  )
  .await?;

  // Publish persisted leaf before workspace root, then organizer placement so
  // subscribed clients observe document bytes before workspace/folder membership
  // (LRN-20260430-PDF-V2-PERMISSION-FIRST).
  for (key, delta) in [
    (result.doc.external_id.clone(), result.sync_updates.document.as_slice()),
    (workspace.to_string(), result.sync_updates.workspace_root.as_slice()),
  ]
  .into_iter()
  .chain(
    result
      .sync_updates
      .organizer
      .as_deref()
      .map(|delta| (format!("db${workspace}$folders"), delta)),
  ) {
    if crate::websocket::publish_persisted_workspace_doc_update(state, workspace, &key, delta, actor)
      .await
      .is_err()
    {
      tracing::warn!(%workspace, "Presentation committed but live publication was delayed");
      break;
    }
  }

  Ok(result)
}

#[tracing::instrument(skip_all)]
pub async fn import_pptx_handler(
  State(state): State<ApiState>,
  Path(workspace): Path<String>,
  headers: HeaderMap,
  multipart: Result<Multipart, MultipartRejection>,
) -> Response {
  let Ok(workspace) = Uuid::parse_str(&workspace) else {
    return error(
      StatusCode::BAD_REQUEST,
      "invalid_workspace",
      "The workspace identifier is invalid.",
    );
  };
  let actor = match crate::require_workspace_read_user(&state, &headers, workspace).await {
    Ok(actor) => actor,
    Err(status) => return error(status, "access_denied", "Access to this workspace is denied."),
  };
  let mut multipart = match multipart {
    Ok(multipart) => multipart,
    Err(rejection) => {
      return error(
        rejection.status(),
        "invalid_upload",
        "Select one .pptx or .potx PowerPoint presentation.",
      );
    }
  };
  if let Err(cause) = state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: actor,
        workspace_id: workspace,
      },
      WorkspaceAction::CreateDoc,
    )
    .await
  {
    let status = crate::document_access::status_from_auth_error(cause);
    return if status == StatusCode::FORBIDDEN {
      error(
        status,
        "create_denied",
        "You cannot create documents in this workspace.",
      )
    } else {
      error(status, "import_failed", "Workspace permissions could not be checked.")
    };
  }

  // Bound slow multipart uploads with a dedicated upload semaphore and timeout so
  // stalled clients cannot starve the CPU conversion semaphore (`IMPORT_PERMITS`).
  let upload_permits = UPLOAD_PERMITS.get_or_init(|| Arc::new(Semaphore::new(8)));
  let Ok(upload_permit) = upload_permits.clone().try_acquire_owned() else {
    return error(
      StatusCode::TOO_MANY_REQUESTS,
      "import_busy",
      "Presentation upload is busy. Try again shortly.",
    );
  };

  let read_result = tokio::time::timeout(MULTIPART_READ_TIMEOUT, async {
    let mut file: Option<(String, Vec<u8>)> = None;
    let mut folder_id: Option<String> = None;
    let mut saw_folder_id = false;
    loop {
      let field = match multipart.next_field().await {
        Ok(field) => field,
        Err(_) => {
          return Err(error(
            StatusCode::BAD_REQUEST,
            "invalid_upload",
            "The uploaded presentation could not be read.",
          ));
        }
      };
      let Some(mut field) = field else {
        break;
      };
      match field.name() {
        Some("file") if file.is_none() => {
          let filename = field.file_name().unwrap_or("").to_string();
          if !is_supported_pptx_filename(&filename) {
            return Err(error(
              StatusCode::UNPROCESSABLE_ENTITY,
              "invalid_format",
              "Select a PowerPoint file (.pptx, .potx, .ppsx, .ppt, .pot, or .pps).",
            ));
          }
          let mut bytes = Vec::new();
          loop {
            match field.chunk().await {
              Ok(Some(chunk)) => {
                if bytes.len().saturating_add(chunk.len()) > MAX_UPLOAD {
                  return Err(error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "pptx_too_large",
                    "The PowerPoint presentation exceeds the import limits.",
                  ));
                }
                bytes.extend_from_slice(&chunk);
              }
              Ok(None) => break,
              Err(_) => {
                return Err(error(
                  StatusCode::BAD_REQUEST,
                  "invalid_upload",
                  "The uploaded presentation could not be read.",
                ));
              }
            }
          }
          file = Some((filename, bytes));
        }
        Some("folderId") | Some("folder_id") => {
          if saw_folder_id {
            return Err(error(
              StatusCode::BAD_REQUEST,
              "invalid_upload",
              "Duplicate target folder identifier.",
            ));
          }
          saw_folder_id = true;
          let mut data = Vec::new();
          loop {
            match field.chunk().await {
              Ok(Some(chunk)) => {
                if data.len().saturating_add(chunk.len()) > 256 {
                  return Err(error(
                    StatusCode::BAD_REQUEST,
                    "invalid_upload",
                    "The target folder identifier is invalid.",
                  ));
                }
                data.extend_from_slice(&chunk);
              }
              Ok(None) => break,
              Err(_) => {
                return Err(error(
                  StatusCode::BAD_REQUEST,
                  "invalid_upload",
                  "The target folder identifier could not be read.",
                ));
              }
            }
          }
          let raw = String::from_utf8(data).map_err(|_| {
            error(
              StatusCode::BAD_REQUEST,
              "invalid_upload",
              "The target folder identifier is invalid.",
            )
          })?;
          let trimmed = raw.trim();
          if !trimmed.is_empty() {
            folder_id = Some(trimmed.to_string());
          }
        }
        _ => {
          return Err(error(
            StatusCode::BAD_REQUEST,
            "invalid_upload",
            "Select exactly one PowerPoint presentation.",
          ));
        }
      }
    }
    let (filename, bytes) = file.ok_or_else(|| {
      error(
        StatusCode::BAD_REQUEST,
        "invalid_upload",
        "Select a PowerPoint presentation to import.",
      )
    })?;
    Ok((filename, bytes, folder_id))
  })
  .await;
  drop(upload_permit);

  let (filename, bytes, folder_id) = match read_result {
    Ok(Ok(parsed)) => parsed,
    Ok(Err(resp)) => return resp,
    Err(_) => {
      return error(
        StatusCode::REQUEST_TIMEOUT,
        "upload_timeout",
        "The uploaded presentation timed out before completing.",
      );
    }
  };

  if folder_id.is_some()
    && let Err(cause) = state
      .permission_service()
      .assert(
        &WorkspaceResource {
          user_id: actor,
          workspace_id: workspace,
        },
        WorkspaceAction::OrganizeUpdate,
      )
      .await
  {
    let status = crate::document_access::status_from_auth_error(cause);
    return if status == StatusCode::FORBIDDEN {
      error(
        status,
        "create_denied",
        "You cannot place documents into folders in this workspace.",
      )
    } else {
      error(status, "import_failed", "Workspace permissions could not be checked.")
    };
  }

  let permits = IMPORT_PERMITS.get_or_init(|| Arc::new(Semaphore::new(2)));
  let Ok(permit) = permits.clone().try_acquire_owned() else {
    return error(
      StatusCode::TOO_MANY_REQUESTS,
      "import_busy",
      "Presentation conversion is busy. Try again shortly.",
    );
  };

  let task = tokio::spawn(async move {
    let _permit = permit;
    let (font_profile, approved_fonts) = super::docx::load_approved_pptx_font_profile(&state, workspace).await;
    let visuals = state
      .preview_runtime
      .document_figure_context(&state, workspace)
      .await
      .ok();
    let parsed = tokio::task::spawn_blocking(move || {
      pptx::prepare_pptx_with_fonts_and_visuals(&bytes, &filename, &font_profile, &approved_fonts, visuals.as_ref())
    })
    .await
    .map_err(|_| PptxImportError::Conversion)??;
    publish_created_presentation(&state, workspace, actor, parsed, folder_id).await
  });

  match tokio::time::timeout(std::time::Duration::from_secs(120), task).await {
    Ok(Ok(Ok(result))) => (
      StatusCode::CREATED,
      Json(PptxImportResponse {
        id: result.doc.external_id,
        title: result.doc.title,
        slide_count: result.slide_count,
        warnings: result.warnings,
        best_effort: true,
      }),
    )
      .into_response(),
    Ok(Ok(Err(error_value))) => map_import_error(error_value),
    Ok(Err(_)) => error(
      StatusCode::INTERNAL_SERVER_ERROR,
      "import_failed",
      "The presentation document could not be created.",
    ),
    Err(_) => error(
      StatusCode::GATEWAY_TIMEOUT,
      "import_outcome_unknown",
      "The import is still finishing. Check your workspace documents before trying again.",
    ),
  }
}

fn map_attachment_blob_error(error: AttachmentBlobError) -> PptxImportError {
  match error {
    AttachmentBlobError::DisallowedKey => PptxImportError::Storage(myoxus_application::auth::AuthError::InvalidInput(
      "invalid blob key".into(),
    )),
    AttachmentBlobError::NotFound => {
      PptxImportError::Storage(myoxus_application::auth::AuthError::NotFound("blob".into()))
    }
    AttachmentBlobError::Empty => PptxImportError::Empty,
    AttachmentBlobError::TooLarge => PptxImportError::TooLarge,
    AttachmentBlobError::Storage(err) => PptxImportError::Storage(err),
  }
}

/// Converts an existing workspace PowerPoint attachment blob (`.pptx`, `.potx`, `.ppsx`,
/// `.ppt`, `.pot`, `.pps`) into a new editable Edgeless presentation without modifying the blob.
#[tracing::instrument(skip_all)]
pub async fn import_pptx_from_blob_handler(
  State(state): State<ApiState>,
  Path(workspace): Path<String>,
  headers: HeaderMap,
  Json(req): Json<PptxFromBlobRequest>,
) -> Response {
  let Ok(workspace) = Uuid::parse_str(&workspace) else {
    return error(
      StatusCode::BAD_REQUEST,
      "invalid_workspace",
      "The workspace identifier is invalid.",
    );
  };
  let actor = match crate::require_workspace_read_user(&state, &headers, workspace).await {
    Ok(actor) => actor,
    Err(status) => return error(status, "access_denied", "Access to this workspace is denied."),
  };
  for action in [WorkspaceAction::BlobsRead, WorkspaceAction::CreateDoc] {
    if let Err(cause) = state
      .permission_service()
      .assert(
        &WorkspaceResource {
          user_id: actor,
          workspace_id: workspace,
        },
        action,
      )
      .await
    {
      let status = crate::document_access::status_from_auth_error(cause);
      return if status == StatusCode::FORBIDDEN {
        error(
          status,
          "create_denied",
          "You do not have permission to convert attachments into presentations in this workspace.",
        )
      } else {
        error(status, "import_failed", "Workspace permissions could not be checked.")
      };
    }
  }
  let Ok(blob_key) = BlobKey::parse(&req.blob_key) else {
    return error(
      StatusCode::BAD_REQUEST,
      "invalid_blob_key",
      "The attachment blob key is invalid.",
    );
  };
  if BlobService::is_disallowed_attachment_blob_key(&blob_key) {
    return error(
      StatusCode::BAD_REQUEST,
      "invalid_blob_key",
      "The attachment blob key is invalid.",
    );
  }
  let filename = req.filename.trim().to_string();
  if !is_supported_pptx_filename(&filename) {
    return error(
      StatusCode::UNPROCESSABLE_ENTITY,
      "invalid_format",
      "Select a PowerPoint file (.pptx, .potx, .ppsx, .ppt, .pot, or .pps).",
    );
  }
  let folder_id = match req.folder_id {
    Some(raw) => {
      if raw.len() > 256 {
        return error(
          StatusCode::BAD_REQUEST,
          "invalid_upload",
          "The target folder identifier is invalid.",
        );
      }
      let trimmed = raw.trim();
      if trimmed.is_empty() {
        None
      } else {
        Some(trimmed.to_string())
      }
    }
    None => None,
  };
  if folder_id.is_some()
    && let Err(cause) = state
      .permission_service()
      .assert(
        &WorkspaceResource {
          user_id: actor,
          workspace_id: workspace,
        },
        WorkspaceAction::OrganizeUpdate,
      )
      .await
  {
    let status = crate::document_access::status_from_auth_error(cause);
    return if status == StatusCode::FORBIDDEN {
      error(
        status,
        "create_denied",
        "You cannot place documents into folders in this workspace.",
      )
    } else {
      error(status, "import_failed", "Workspace permissions could not be checked.")
    };
  }

  let permits = IMPORT_PERMITS.get_or_init(|| Arc::new(Semaphore::new(2)));
  let Ok(permit) = permits.clone().try_acquire_owned() else {
    return error(
      StatusCode::TOO_MANY_REQUESTS,
      "import_busy",
      "Presentation conversion is busy. Try again shortly.",
    );
  };

  let task = tokio::spawn(async move {
    let _permit = permit;
    let blob = state
      .blob()
      .read_attachment_blob_bounded(workspace, &blob_key, MAX_UPLOAD as u64)
      .await
      .map_err(map_attachment_blob_error)?;
    let (font_profile, approved_fonts) = super::docx::load_approved_pptx_font_profile(&state, workspace).await;
    let visuals = state
      .preview_runtime
      .document_figure_context(&state, workspace)
      .await
      .ok();
    let bytes = blob.data;
    let parsed = tokio::task::spawn_blocking(move || {
      pptx::prepare_pptx_with_fonts_and_visuals(&bytes, &filename, &font_profile, &approved_fonts, visuals.as_ref())
    })
    .await
    .map_err(|_| PptxImportError::Conversion)??;
    publish_created_presentation(&state, workspace, actor, parsed, folder_id).await
  });

  match tokio::time::timeout(std::time::Duration::from_secs(120), task).await {
    Ok(Ok(Ok(result))) => (
      StatusCode::CREATED,
      Json(PptxImportResponse {
        id: result.doc.external_id,
        title: result.doc.title,
        slide_count: result.slide_count,
        warnings: result.warnings,
        best_effort: true,
      }),
    )
      .into_response(),
    Ok(Ok(Err(error_value))) => map_import_error(error_value),
    Ok(Err(_)) => error(
      StatusCode::INTERNAL_SERVER_ERROR,
      "import_failed",
      "The presentation document could not be created.",
    ),
    Err(_) => error(
      StatusCode::GATEWAY_TIMEOUT,
      "import_outcome_unknown",
      "The import is still finishing. Check your workspace documents before trying again.",
    ),
  }
}

/// Bounded, zero-mutation read-only preview for a stored PowerPoint attachment blob.
/// Authorizes `WorkspaceAction::BlobsRead` only so read-only viewers can inspect
/// `.pptx`, `.potx`, `.ppsx`, `.ppt`, `.pot`, and `.pps` attachments safely.
#[tracing::instrument(skip_all)]
pub async fn pptx_preview_handler(
  State(state): State<ApiState>,
  Path(workspace): Path<String>,
  headers: HeaderMap,
  Json(req): Json<PptxPreviewRequest>,
) -> Response {
  let Ok(workspace) = Uuid::parse_str(&workspace) else {
    return error(
      StatusCode::BAD_REQUEST,
      "invalid_workspace",
      "The workspace identifier is invalid.",
    );
  };
  let actor = match crate::require_workspace_read_user(&state, &headers, workspace).await {
    Ok(actor) => actor,
    Err(status) => return error(status, "access_denied", "Access to this workspace is denied."),
  };
  if let Err(cause) = state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: actor,
        workspace_id: workspace,
      },
      WorkspaceAction::BlobsRead,
    )
    .await
  {
    let status = crate::document_access::status_from_auth_error(cause);
    return error(
      status,
      "access_denied",
      "You do not have permission to read attachments in this workspace.",
    );
  }
  let Ok(blob_key) = BlobKey::parse(&req.blob_key) else {
    return error(
      StatusCode::BAD_REQUEST,
      "invalid_blob_key",
      "The attachment blob key is invalid.",
    );
  };
  if BlobService::is_disallowed_attachment_blob_key(&blob_key) {
    return error(
      StatusCode::BAD_REQUEST,
      "invalid_blob_key",
      "The attachment blob key is invalid.",
    );
  }
  let filename = req.filename.trim().to_string();
  if !is_supported_pptx_filename(&filename) {
    return error(
      StatusCode::UNPROCESSABLE_ENTITY,
      "invalid_format",
      "Select a PowerPoint file (.pptx, .potx, .ppsx, .ppt, .pot, or .pps).",
    );
  }

  let permits = PREVIEW_PERMITS.get_or_init(|| Arc::new(Semaphore::new(4)));
  let Ok(permit) = permits.clone().try_acquire_owned() else {
    return error(
      StatusCode::TOO_MANY_REQUESTS,
      "preview_busy",
      "Presentation preview is busy. Try again shortly.",
    );
  };

  let task = tokio::spawn(async move {
    let _permit = permit;
    let blob = state
      .blob()
      .read_attachment_blob_bounded(workspace, &blob_key, MAX_UPLOAD as u64)
      .await
      .map_err(map_attachment_blob_error)?;
    let (_, approved_fonts) = super::docx::load_approved_pptx_font_profile(&state, workspace).await;
    let bytes = blob.data;
    tokio::task::spawn_blocking(move || pptx::prepare_pptx_preview(&bytes, &filename, &approved_fonts))
      .await
      .map_err(|_| PptxImportError::Conversion)?
  });

  match tokio::time::timeout(std::time::Duration::from_secs(30), task).await {
    Ok(Ok(Ok(preview))) => (
      StatusCode::OK,
      [(axum::http::header::CACHE_CONTROL, "no-store")],
      Json(preview),
    )
      .into_response(),
    Ok(Ok(Err(error_value))) => map_import_error(error_value),
    Err(_) => error(
      StatusCode::GATEWAY_TIMEOUT,
      "preview_timeout",
      "Presentation preview timed out.",
    ),
    _ => error(
      StatusCode::INTERNAL_SERVER_ERROR,
      "preview_failed",
      "The presentation could not be previewed.",
    ),
  }
}

#[tracing::instrument(skip_all)]
pub async fn export_pptx_handler(
  State(state): State<ApiState>,
  Path((workspace, guid)): Path<(String, String)>,
  headers: HeaderMap,
  body: Bytes,
) -> Response {
  let Ok(workspace) = Uuid::parse_str(&workspace) else {
    return error(
      StatusCode::BAD_REQUEST,
      "invalid_workspace",
      "The workspace identifier is invalid.",
    );
  };
  let Ok(request_opts) = parse_optional_export_request(&body) else {
    return error(
      StatusCode::BAD_REQUEST,
      "invalid_request",
      "The export request payload is invalid.",
    );
  };
  let actor =
    match crate::document_access::require_workspace_read_user_or_mcp_bearer(&state, &headers, workspace, "read:docs")
      .await
    {
      Ok(actor) => actor,
      Err(status) => return error(status, "access_denied", "Access to this workspace is denied."),
    };
  let key = match crate::handlers::rpc::parse_document_key_or_pseudo_not_found(&guid) {
    Ok(key) => key,
    Err(status) => return error(status, "invalid_document", "The document identifier is invalid."),
  };
  let authorized = match crate::document_access::authorize_workspace_document(
    &state,
    actor,
    workspace,
    DocSpaceKind::Workspace,
    &key,
    DocAction::Read,
  )
  .await
  {
    Ok(authorized) => authorized,
    Err(cause) => {
      return error(
        crate::document_access::status_from_auth_error(cause),
        "access_denied",
        "Access to this document is denied.",
      );
    }
  };

  let output = match render_authorized(state, actor, workspace, authorized.doc_id, request_opts).await {
    Ok(output) => output,
    Err(response) => return response,
  };
  let warnings = match serde_json::to_string(&output.warnings) {
    Ok(warnings) => warnings,
    Err(_) => {
      return error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "conversion_failed",
        "The presentation could not be exported.",
      );
    }
  };
  (
    [
      (axum::http::header::CONTENT_TYPE, PPTX_MIME.to_string()),
      (
        axum::http::header::CONTENT_DISPOSITION,
        pptx_content_disposition(&output.title),
      ),
      (axum::http::header::CACHE_CONTROL, "no-store".to_string()),
      (
        axum::http::HeaderName::from_static("x-myoxus-conversion-warnings"),
        warnings,
      ),
    ],
    output.bytes,
  )
    .into_response()
}

/// Single downloads and selection archives use the same conversion, resource
/// authorization, semaphore and time limit after document access is established.
pub(super) async fn render_authorized(
  state: ApiState,
  actor: Uuid,
  workspace: Uuid,
  doc_id: Uuid,
  request_opts: ExportPptxRequest,
) -> Result<pptx::ExportedPptx, Response> {
  let permits = EXPORT_PERMITS.get_or_init(|| Arc::new(Semaphore::new(2)));
  let Ok(permit) = permits.clone().try_acquire_owned() else {
    return Err(error(
      StatusCode::TOO_MANY_REQUESTS,
      "export_busy",
      "Presentation export is busy. Try again shortly.",
    ));
  };

  let task = tokio::spawn(async move {
    let _permit = permit;
    let document = state
      .doc()
      .get_doc_metadata(doc_id)
      .await?
      .ok_or_else(|| PptxExportError::Storage(myoxus_application::auth::AuthError::NotFound("document".into())))?;

    let captured = pptx::capture_export_source(state.doc(), workspace, &document).await?;
    let referenced_fonts = pptx::collect_referenced_font_families(&captured.deck);
    let (fonts, embedded_fonts) =
      super::docx::load_approved_pptx_export_fonts(&state, workspace, &referenced_fonts).await;

    let can_read_blobs = match state
      .permission_service()
      .assert(
        &WorkspaceResource {
          user_id: actor,
          workspace_id: workspace,
        },
        WorkspaceAction::BlobsRead,
      )
      .await
    {
      Ok(()) => true,
      Err(myoxus_application::auth::AuthError::ActionForbidden) => false,
      Err(cause) => return Err(PptxExportError::Storage(cause)),
    };

    let blob_keys = pptx::collect_referenced_blob_keys(&captured.deck);
    let blobs = pptx::resolve_export_blobs(workspace, &blob_keys, state.blob(), can_read_blobs).await?;

    let bound_template_id = captured
      .deck
      .presentation_deck_meta
      .as_ref()
      .and_then(|meta| meta.template_id.as_deref());
    let master_potx =
      resolve_authorized_master_potx(&state, actor, workspace, &request_opts, bound_template_id).await?;
    let zip_limits = myoxus_application::template_registry::bundle::TemplateBundleZipLimits {
      max_entries: state.config.template_registry.zip_limits.max_entries as usize,
      max_single_file_size: state.config.template_registry.zip_limits.max_entry_uncompressed_size_mb * 1024 * 1024,
      max_total_uncompressed_size: state.config.template_registry.zip_limits.max_total_uncompressed_size_mb
        * 1024
        * 1024,
      max_compression_ratio: state.config.template_registry.zip_limits.max_compression_ratio,
      max_path_length: state.config.template_registry.zip_limits.max_path_length as usize,
    };

    tokio::task::spawn_blocking(move || {
      pptx::encode_export_with_fonts_and_limits(
        &captured,
        &blobs,
        &fonts,
        &embedded_fonts,
        master_potx.as_deref(),
        Some(zip_limits),
      )
    })
    .await
    .map_err(|_| PptxExportError::Conversion)?
  });

  Err(
    match tokio::time::timeout(std::time::Duration::from_secs(120), task).await {
      Ok(Ok(Ok(output))) => return Ok(output),
      Ok(Ok(Err(err))) => map_export_error(err),
      Err(_) => error(
        StatusCode::GATEWAY_TIMEOUT,
        "export_timeout",
        "Presentation export timed out. You can retry the export.",
      ),
      _ => error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "conversion_failed",
        "The presentation could not be exported.",
      ),
    },
  )
}

#[cfg(test)]
mod tests {
  use axum::body::Bytes;
  use axum::http::StatusCode;
  use http_body_util::BodyExt;
  use myoxus_application::auth::AuthError;

  use super::*;

  #[test]
  fn supported_pptx_filename_accepts_modern_and_legacy_powerpoint_formats() {
    for valid in [
      "deck.pptx",
      "CORPORATE.POTX",
      "kiosk.ppsx",
      "legacy.ppt",
      "MASTER.POT",
      "old-talk.pps",
    ] {
      assert!(is_supported_pptx_filename(valid), "expected {valid} to be supported");
    }
    assert!(!is_supported_pptx_filename("notes.docx"));
    assert!(!is_supported_pptx_filename("archive.zip"));
    assert!(!is_supported_pptx_filename(""));
  }

  #[test]
  fn pptx_content_disposition_sanitizes_unicode_and_control_chars() {
    let header = pptx_content_disposition("Q4 Präsentation / 2026\n.pptx");
    assert!(header.starts_with("attachment; filename=\"Q4 Pr-sentation - 2026-.pptx\";"));
    assert!(header.contains("filename*=UTF-8''Q4%20Pr%C3%A4sentation%20-%202026-.pptx"));

    let fallback = pptx_content_disposition("   ...  ");
    assert_eq!(
      fallback,
      "attachment; filename=\"presentation.pptx\"; filename*=UTF-8''presentation.pptx"
    );
  }

  #[test]
  fn parse_optional_export_request_accepts_empty_and_valid_json() {
    let empty = parse_optional_export_request(&Bytes::new()).expect("empty body valid");
    assert!(empty.template_id.is_none());
    assert!(empty.template_revision_id.is_none());

    let populated = parse_optional_export_request(&Bytes::from_static(
      br#"{"templateId":"tmpl-1","templateRevisionId":"rev-2"}"#,
    ))
    .expect("json body valid");
    assert_eq!(populated.template_id.as_deref(), Some("tmpl-1"));
    assert_eq!(populated.template_revision_id.as_deref(), Some("rev-2"));

    assert!(parse_optional_export_request(&Bytes::from_static(b"{not-json")).is_err());
    assert!(
      parse_optional_export_request(&Bytes::from_static(br#"{"unknownField":true}"#)).is_err(),
      "unknown export request fields must be rejected"
    );
    let oversized = Bytes::from(vec![b' '; MAX_EXPORT_REQUEST_BYTES + 1]);
    assert!(
      parse_optional_export_request(&oversized).is_err(),
      "oversized export request payload must be rejected"
    );
  }

  #[tokio::test]
  async fn error_mappings_return_expected_statuses_and_codes() {
    let resp = map_export_error(PptxExportError::EmptyDeck);
    assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["code"], "empty_pptx");

    let enc = map_import_error(PptxImportError::Encrypted);
    assert_eq!(enc.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let body = enc.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["code"], "encrypted_pptx");

    let large = map_import_error(PptxImportError::TooLarge);
    assert_eq!(large.status(), StatusCode::PAYLOAD_TOO_LARGE);

    let invalid_folder = map_import_error(PptxImportError::Storage(AuthError::InvalidInput(
      "MIX_WORKBOOK_DESTINATION_UNAVAILABLE".into(),
    )));
    assert_eq!(invalid_folder.status(), StatusCode::BAD_REQUEST);
    let body = invalid_folder.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["code"], "invalid_folder");

    let forbidden = map_import_error(PptxImportError::Storage(AuthError::ActionForbidden));
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
    let body = forbidden.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["code"], "create_denied");

    let quota = map_import_error(PptxImportError::Storage(AuthError::StorageQuotaExceeded {
      workspace_id: Uuid::nil(),
      current_bytes: 10,
      write_bytes: 1,
      quota_bytes: 10,
    }));
    assert_eq!(quota.status(), StatusCode::INSUFFICIENT_STORAGE);
    let body = quota.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["code"], "quota_exceeded");

    let from_blob: PptxFromBlobRequest =
      serde_json::from_str(r#"{"blobKey":"abc","filename":"deck.pptx","folderId":"folder-1"}"#)
        .expect("camelCase folderId should deserialize");
    assert_eq!(from_blob.folder_id.as_deref(), Some("folder-1"));
    assert!(
      serde_json::from_str::<PptxFromBlobRequest>(r#"{"blobKey":"abc","filename":"deck.pptx","folder_id":"folder-1"}"#)
        .is_err(),
      "unknown snake_case folder_id must be rejected by deny_unknown_fields"
    );
  }
}
