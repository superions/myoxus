// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Authenticated Office document conversion (DOCX/DOC/ODT/FODT/RTF import, preview,
//! block extraction, and DOCX/ODT export) using workspace page lifecycle and document ACL owners.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::{
  Json,
  extract::{Multipart, Path, State, multipart::MultipartRejection},
  http::{HeaderMap, StatusCode},
  response::{IntoResponse, Response},
};
use myoxus_application::doc::DocSpaceKind;
use myoxus_application::{
  docx::{self, ImportError},
  permission::{AccessController, WorkspaceResource},
  ports::{
    blob::BlobKey,
    blob_service::{AttachmentBlobError, BlobService},
  },
};
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::state::ApiState;

const MAX_UPLOAD: usize = 100 * 1024 * 1024;
const MAX_PASSWORD_BYTES: usize = 1024;
const MAX_TARGET_DOC_ID_BYTES: usize = 256;
const MULTIPART_READ_TIMEOUT: Duration = Duration::from_secs(60);
static UPLOAD_PERMITS: OnceLock<Arc<Semaphore>> = OnceLock::new();
static IMPORT_PERMITS: OnceLock<Arc<Semaphore>> = OnceLock::new();
static PREVIEW_PERMITS: OnceLock<Arc<Semaphore>> = OnceLock::new();
static EXPORT_PERMITS: OnceLock<Arc<Semaphore>> = OnceLock::new();

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DocxErrorBody {
  code: &'static str,
  message: &'static str,
}

async fn export_fonts(state: &ApiState, workspace: Uuid) -> Result<docx::ExportFonts, ImportError> {
  let pool = state.metrics_pool().ok_or(ImportError::Conversion)?;
  let profile = myoxus_infrastructure::branding::load_effective_theme_profile(&pool, Some(workspace))
    .await
    .map_err(|_| ImportError::Conversion)?;
  let mut families = Vec::new();
  for role in ["body", "heading", "mono"] {
    let style = profile
      .theme
      .typography_styles
      .iter()
      .find(|style| style.pdf_role.as_deref() == Some(role))
      .ok_or(ImportError::Conversion)?;
    if style.font_family.trim().is_empty() {
      return Err(ImportError::Conversion);
    }
    families.push(style.font_family.clone());
  }
  let mut typography = std::collections::BTreeMap::new();
  for (word_style, source_key) in [
    ("Normal", "body.default"),
    ("Heading1", "heading.h1"),
    ("Heading2", "heading.h2"),
    ("Heading3", "heading.h3"),
    ("Heading4", "heading.h4"),
    ("Heading5", "heading.h5"),
    ("Heading6", "heading.h5"),
    ("MyoxusEyebrow", "label.compact"),
    ("Quote", "quote.block"),
    ("MyoxusCode", "code.block"),
    ("Caption", "body.small"),
  ] {
    if let Some(style) = profile
      .theme
      .typography_styles
      .iter()
      .find(|style| style.style_key == source_key)
    {
      let projected = myoxus_infrastructure::pdf_export::theme::resolve_pdf_typography_role("body", Some(style))
        .map_err(|_| ImportError::Conversion)?;
      typography.insert(
        word_style.to_string(),
        docx::ExportTypography {
          family: style.font_family.clone(),
          style: projected,
        },
      );
    }
  }
  // Client display mode does not select a dark document palette.
  let mode = "light";
  let colors = profile.theme.colors.get(mode).ok_or(ImportError::Conversion)?;
  let table_fill = colors.get("background-code-block").cloned();
  let table_ink = table_fill
    .as_deref()
    .map(myoxus_domain::color::adaptive_foreground)
    .map(str::to_owned);
  let table_rule = colors.get("rule").cloned();
  let mut requested: std::collections::BTreeSet<_> = families.iter().cloned().collect();
  requested.extend(
    typography
      .values()
      .map(|style: &docx::ExportTypography| style.family.clone()),
  );
  let (assets, aliases) = export_font_assets(state, &pool, &requested).await?;
  for family in &mut families {
    if let Some(alias) = aliases.get(family) {
      *family = alias.clone();
    }
  }
  for style in typography.values_mut() {
    if let Some(alias) = aliases.get(&style.family) {
      style.family = alias.clone();
    }
  }
  Ok(docx::ExportFonts {
    assets,
    body: families[0].clone(),
    heading: families[1].clone(),
    mono: families[2].clone(),
    typography,
    table_fill,
    table_ink,
    table_rule,
    colors: myoxus_infrastructure::pdf_export::theme::document_color_values(colors, mode),
    visuals: state
      .preview_runtime
      .document_figure_context(state, workspace)
      .await
      .ok(),
  })
}

/// Resolve static full faces from the existing approved catalog. The encoder
/// subsequently drops families used only by unused style definitions.
async fn export_font_assets(
  state: &ApiState,
  pool: &sqlx::PgPool,
  requested: &std::collections::BTreeSet<String>,
) -> Result<(Vec<docx::FontToEmbed>, std::collections::BTreeMap<String, String>), ImportError> {
  let catalog = myoxus_infrastructure::branding::list_font_families(pool, true)
    .await
    .map_err(|_| ImportError::Conversion)?;
  let mut fonts = Vec::new();
  let mut aliases = std::collections::BTreeMap::new();
  let mut loaded = std::collections::BTreeMap::<String, Arc<Vec<u8>>>::new();
  let mut total = 0usize;
  for name in requested {
    let family = catalog
      .iter()
      .find(|f| (&f.display_name == name || &f.css_family == name) && f.license_status == "approved")
      .ok_or(ImportError::Conversion)?;
    for italic in [false, true] {
      for bold in [false, true] {
        let weight: i32 = if bold { 700 } else { 400 };
        let asset = family
          .assets
          .iter()
          .filter(|a| a.usage == "pdf" && matches!(a.format.as_str(), "ttf" | "otf") && (a.style != "normal") == italic)
          .min_by_key(|a| ((a.weight_default - weight).abs(), a.asset_key.as_str()));
        let Some(asset) = asset else {
          if !italic {
            return Err(ImportError::Conversion);
          }
          // A family without an italic face keeps Office's normal synthesis.
          continue;
        };
        let data = if let Some(bytes) = loaded.get(&asset.sha256) {
          bytes.clone()
        } else {
          let bytes = if family.source == "bundled" {
            // Catalog keys are filenames; never interpret one as a filesystem path.
            if asset.asset_key.contains(['/', '\\']) || asset.asset_key.contains("..") {
              return Err(ImportError::Conversion);
            }
            tokio::fs::read(super::fonts::bundled_fonts_dir().join(&asset.asset_key))
              .await
              .map_err(|_| ImportError::Conversion)?
          } else {
            state
              .pdf_blob_store()
              .ok_or(ImportError::Conversion)?
              .get_template_file(&asset.asset_key)
              .await
              .map_err(|_| ImportError::Conversion)?
          };
          total = total.checked_add(bytes.len()).ok_or(ImportError::TooLarge)?;
          if total as u64 > myoxus_workspace_import::WorkspaceImportLimits::default().max_document_bytes {
            return Err(ImportError::TooLarge);
          }
          if hex::encode(Sha256::digest(&bytes)) != asset.sha256 {
            return Err(ImportError::Conversion);
          }
          let bytes = Arc::new(bytes);
          loaded.insert(asset.sha256.clone(), bytes.clone());
          bytes
        };
        let metadata = myoxus_application::pdf_export::font_validator::validate_font_bytes(&data)
          .map_err(|_| ImportError::Conversion)?;
        // Do not advertise an upright-only decorative face as a supplied bold
        // face: omitting that entry lets the reader synthesize its normal bold.
        if bold && metadata.weight < 600 {
          continue;
        }
        // RFN-protected static derivatives carry a different legal family name.
        // Use their actual SFNT family in both Word's styles and its font table.
        if aliases
          .insert(name.clone(), metadata.family_name.clone())
          .is_some_and(|old| old != metadata.family_name)
        {
          return Err(ImportError::Conversion);
        }
        fonts.push(docx::FontToEmbed {
          name: metadata.family_name,
          bold,
          italic,
          data,
        });
      }
    }
  }
  Ok((fonts, aliases))
}

/// Shared approved Office font profile loader reusing the workspace's active branding theme
/// and approved server font catalog for both DOCX and PPTX conversion paths.
pub(crate) async fn load_approved_pptx_font_profile(
  state: &ApiState,
  workspace: Uuid,
) -> (myoxus_application::pptx::PptxExportFonts, Vec<Vec<u8>>) {
  let (fonts, embedded) = load_approved_pptx_export_fonts(state, workspace, &std::collections::BTreeSet::new()).await;
  let blobs = embedded.into_iter().map(|font| (*font.data).clone()).collect();
  (fonts, blobs)
}

/// Loads the workspace's active typography roles, the full approved server font palette
/// (`PptxExportFonts.available`), and static TTF/OTF font faces ready for PPTX font embedding
/// (covering both active theme fonts and every approved family referenced in `extra_families`).
pub(crate) async fn load_approved_pptx_export_fonts(
  state: &ApiState,
  workspace: Uuid,
  extra_families: &std::collections::BTreeSet<String>,
) -> (myoxus_application::pptx::PptxExportFonts, Vec<docx::FontToEmbed>) {
  let Some(pool) = state.metrics_pool() else {
    return (myoxus_application::pptx::PptxExportFonts::default(), Vec::new());
  };
  let Ok(profile) = myoxus_infrastructure::branding::load_effective_theme_profile(&pool, Some(workspace)).await else {
    return (myoxus_application::pptx::PptxExportFonts::default(), Vec::new());
  };

  let mut body = "Inter".to_string();
  let mut heading = "Inter".to_string();
  let mut mono = "JetBrains Mono".to_string();
  let mut requested = std::collections::BTreeSet::new();
  for (role, slot) in [("body", &mut body), ("heading", &mut heading), ("mono", &mut mono)] {
    if let Some(style) = profile
      .theme
      .typography_styles
      .iter()
      .find(|s| s.pdf_role.as_deref() == Some(role))
      && !style.font_family.trim().is_empty()
    {
      *slot = style.font_family.clone();
      requested.insert(style.font_family.clone());
    }
  }

  let catalog = myoxus_infrastructure::branding::list_font_families(&pool, true)
    .await
    .unwrap_or_default();
  let mut available = Vec::new();
  for family in &catalog {
    if family.license_status == "approved" && !family.css_family.trim().is_empty() {
      available.push(family.css_family.clone());
    }
  }
  available.sort();
  available.dedup();

  // Only add extra requested deck families that actually exist in the approved catalog with a PDF TTF/OTF face,
  // so an unapproved or external PowerPoint font name never aborts embedding for approved families.
  for extra in extra_families {
    if let Some(matched) = catalog.iter().find(|f| {
      f.license_status == "approved"
        && (f.display_name.eq_ignore_ascii_case(extra) || f.css_family.eq_ignore_ascii_case(extra))
        && f
          .assets
          .iter()
          .any(|a| a.usage == "pdf" && matches!(a.format.as_str(), "ttf" | "otf") && a.style == "normal")
    }) {
      requested.insert(matched.css_family.clone());
    }
  }

  let (embedded, aliases) = match export_font_assets(state, &pool, &requested).await {
    Ok((assets, aliases)) => (assets, aliases),
    Err(_) => (Vec::new(), std::collections::BTreeMap::new()),
  };

  if let Some(alias) = aliases.get(&body) {
    body = alias.clone();
  }
  if let Some(alias) = aliases.get(&heading) {
    heading = alias.clone();
  }
  if let Some(alias) = aliases.get(&mono) {
    mono = alias.clone();
  }

  (
    myoxus_application::pptx::PptxExportFonts {
      heading,
      body,
      mono,
      available,
    },
    embedded,
  )
}

/// Loads approved server font bytes from the global effective branding profile for
/// workspace-independent conversions such as Admin `.potx` template normalization.
pub(crate) async fn load_global_approved_pptx_fonts(state: &ApiState) -> Vec<Vec<u8>> {
  let Some(pool) = state.metrics_pool() else {
    return Vec::new();
  };
  let Ok(profile) = myoxus_infrastructure::branding::load_effective_theme_profile(&pool, None).await else {
    return Vec::new();
  };
  let mut requested = std::collections::BTreeSet::new();
  for style in &profile.theme.typography_styles {
    if !style.font_family.trim().is_empty() {
      requested.insert(style.font_family.clone());
    }
  }
  match export_font_assets(state, &pool, &requested).await {
    Ok((assets, _)) => assets.into_iter().map(|font| (*font.data).clone()).collect(),
    Err(_) => Vec::new(),
  }
}

/// Resolve the active Server Document Branding body & heading font families for
/// a workspace, used when creating blank native `TextDocument`s.
pub(crate) async fn resolve_workspace_text_doc_fonts(
  state: &ApiState,
  workspace: Uuid,
) -> (Option<String>, Option<String>) {
  let Some(pool) = state.metrics_pool() else {
    return (None, None);
  };
  let Ok(profile) = myoxus_infrastructure::branding::load_effective_theme_profile(&pool, Some(workspace)).await else {
    return (None, None);
  };
  let find_role = |role: &str| {
    profile
      .theme
      .typography_styles
      .iter()
      .find(|style| style.pdf_role.as_deref() == Some(role))
      .map(|style| style.font_family.trim().to_string())
      .filter(|family| !family.is_empty())
  };
  (find_role("body"), find_role("heading"))
}

/// Compute a deterministic SHA-256 `font_catalog_epoch` digest from database
/// metadata ONLY (zero font-file disk/S3 reads) so preview cache hits never
/// perform font binary I/O, while any catalog update immediately invalidates
/// cached previews.
pub(crate) async fn compute_text_doc_font_catalog_epoch(state: &ApiState) -> String {
  let Some(pool) = state.metrics_pool() else {
    return "bundled-only".to_string();
  };
  let Ok(catalog) = myoxus_infrastructure::branding::list_font_families(&pool, true).await else {
    return "bundled-only".to_string();
  };
  let mut epoch_entries = Vec::<(String, String, String)>::new();
  for family in &catalog {
    if family.license_status != "approved" {
      continue;
    }
    for asset in &family.assets {
      if asset.usage == "pdf" && matches!(asset.format.as_str(), "ttf" | "otf") {
        epoch_entries.push((family.css_family.clone(), asset.asset_key.clone(), asset.sha256.clone()));
      }
    }
  }
  epoch_entries.sort();
  let mut hasher = Sha256::new();
  hasher.update(b"text-doc-fonts-v1:");
  for (family, key, sha) in epoch_entries {
    hasher.update(family.as_bytes());
    hasher.update(b"|");
    hasher.update(key.as_bytes());
    hasher.update(b"|");
    hasher.update(sha.as_bytes());
    hasher.update(b"\n");
  }
  hex::encode(hasher.finalize())
}

/// Loads every approved PDF TTF/OTF font binary across all weights and styles
/// from the central server font catalog (called only on preview cache miss or
/// native Text document PDF export).
///
/// Tolerates individual failed assets (logging a warning and returning
/// `all_succeeded = false`) so one missing custom font never drops every other
/// approved family, while signaling preview callers not to poison the cache
/// under the full `font_catalog_epoch`.
pub(crate) async fn load_approved_text_doc_font_blobs(state: &ApiState) -> (Vec<Vec<u8>>, bool) {
  let Some(pool) = state.metrics_pool() else {
    return (Vec::new(), true);
  };
  let Ok(catalog) = myoxus_infrastructure::branding::list_font_families(&pool, true).await else {
    return (Vec::new(), false);
  };
  let mut blobs = Vec::new();
  let mut seen_sha = std::collections::BTreeSet::<String>::new();
  let mut all_succeeded = true;

  for family in &catalog {
    if family.license_status != "approved" {
      continue;
    }
    for asset in &family.assets {
      if asset.usage != "pdf" || !matches!(asset.format.as_str(), "ttf" | "otf") {
        continue;
      }
      if !seen_sha.insert(asset.sha256.clone()) {
        continue;
      }
      let raw = if family.source == "bundled" {
        if asset.asset_key.contains(['/', '\\']) || asset.asset_key.contains("..") {
          tracing::warn!(asset_key = %asset.asset_key, "text_doc font loader: invalid bundled font key");
          all_succeeded = false;
          continue;
        }
        match tokio::fs::read(super::fonts::bundled_fonts_dir().join(&asset.asset_key)).await {
          Ok(bytes) => bytes,
          Err(err) => {
            tracing::warn!(asset_key = %asset.asset_key, error = %err, "text_doc font loader: failed reading bundled font");
            all_succeeded = false;
            continue;
          }
        }
      } else {
        let Some(store) = state.pdf_blob_store() else {
          tracing::warn!(asset_key = %asset.asset_key, "text_doc font loader: pdf_blob_store unavailable for custom font");
          all_succeeded = false;
          continue;
        };
        match store.get_template_file(&asset.asset_key).await {
          Ok(bytes) => bytes,
          Err(err) => {
            tracing::warn!(asset_key = %asset.asset_key, error = %err, "text_doc font loader: failed loading custom font");
            all_succeeded = false;
            continue;
          }
        }
      };
      if hex::encode(Sha256::digest(&raw)) != asset.sha256 {
        tracing::warn!(asset_key = %asset.asset_key, "text_doc font loader: font checksum mismatch");
        all_succeeded = false;
        continue;
      }
      if myoxus_application::pdf_export::font_validator::validate_font_bytes(&raw).is_err() {
        tracing::warn!(asset_key = %asset.asset_key, "text_doc font loader: SFNT validation failed");
        all_succeeded = false;
        continue;
      }
      blobs.push(raw);
    }
  }
  (blobs, all_succeeded)
}

#[tracing::instrument(skip_all)]
pub async fn export_docx_handler(
  State(state): State<ApiState>,
  Path((workspace, guid)): Path<(String, String)>,
  headers: HeaderMap,
) -> Response {
  export_office_document(state, workspace, guid, headers, docx::OfficeExportFormat::Docx).await
}

#[tracing::instrument(skip_all)]
pub async fn export_odt_handler(
  State(state): State<ApiState>,
  Path((workspace, guid)): Path<(String, String)>,
  headers: HeaderMap,
) -> Response {
  export_office_document(state, workspace, guid, headers, docx::OfficeExportFormat::Odt).await
}

#[tracing::instrument(skip_all)]
async fn export_office_document(
  state: ApiState,
  workspace: String,
  guid: String,
  headers: HeaderMap,
  format: docx::OfficeExportFormat,
) -> Response {
  let Ok(workspace) = Uuid::parse_str(&workspace) else {
    return error(
      StatusCode::BAD_REQUEST,
      "invalid_workspace",
      "The workspace identifier is invalid.",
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
  let output = match render_authorized(state, actor, workspace, authorized.doc_id, format).await {
    Ok(output) => output,
    Err(response) => return response,
  };
  let (content_type, ext) = match format {
    docx::OfficeExportFormat::Docx => (
      "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
      "docx",
    ),
    docx::OfficeExportFormat::Odt => ("application/vnd.oasis.opendocument.text", "odt"),
  };
  let warnings = match serde_json::to_string(&output.warnings) {
    Ok(warnings) => warnings,
    Err(_) => {
      return error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "conversion_failed",
        "The document could not be converted.",
      );
    }
  };
  (
    [
      (axum::http::header::CONTENT_TYPE, content_type.to_string()),
      (
        axum::http::header::CONTENT_DISPOSITION,
        office_content_disposition(&output.title, ext),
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
  format: docx::OfficeExportFormat,
) -> Result<docx::ExportedOfficeFile, Response> {
  let permits = EXPORT_PERMITS.get_or_init(|| Arc::new(Semaphore::new(2)));
  let Ok(permit) = permits.clone().try_acquire_owned() else {
    return Err(error(
      StatusCode::TOO_MANY_REQUESTS,
      "export_busy",
      "Document conversion is busy. Try again shortly.",
    ));
  };
  // The operation retains admission even when the HTTP waiter times out. In
  // particular dropping a spawn_blocking handle does not cancel its CPU work.
  let task = tokio::spawn(async move {
    let _permit = permit;
    let document = state
      .doc()
      .get_doc_metadata(doc_id)
      .await?
      .ok_or_else(|| ImportError::Storage(myoxus_application::auth::AuthError::NotFound("document".into())))?;
    if document
      .public_mode
      .as_deref()
      .is_some_and(|mode| mode.eq_ignore_ascii_case("edgeless"))
    {
      return Err(ImportError::Invalid);
    }
    let fonts = export_fonts(&state, workspace).await?;
    let captured = docx::capture_export_source(state.doc(), workspace, &document).await?;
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
      Err(cause) => return Err(ImportError::Storage(cause)),
    };
    let mut references = export_reference_presentation(&state, actor, workspace, &captured).await?;
    resolve_media_fallbacks(
      &state,
      workspace,
      &document.external_id,
      &captured,
      can_read_blobs,
      format,
      &mut references,
    )
    .await?;
    let source = docx::resolve_export_assets(captured, state.blob(), can_read_blobs, references).await?;
    tokio::task::spawn_blocking(move || match format {
      docx::OfficeExportFormat::Docx => docx::encode_export(source, fonts),
      docx::OfficeExportFormat::Odt => docx::encode_odt_export(source, fonts),
    })
    .await
    .map_err(|_| ImportError::Conversion)?
  });
  Err(
    match tokio::time::timeout(std::time::Duration::from_secs(120), task).await {
      Ok(Ok(Ok(output))) => return Ok(output),
      Ok(Ok(Err(ImportError::Storage(cause)))) => error(
        crate::document_access::status_from_auth_error(cause),
        "export_failed",
        "The document could not be exported.",
      ),
      Ok(Ok(Err(ImportError::TooLarge))) => error(
        StatusCode::PAYLOAD_TOO_LARGE,
        "docx_too_large",
        "The document exceeds the conversion limits.",
      ),
      Ok(Ok(Err(ImportError::Empty))) => error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "empty_docx",
        "No usable content was found in this document.",
      ),
      Ok(Ok(Err(ImportError::Invalid))) => error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "unsupported_mode",
        match format {
          docx::OfficeExportFormat::Docx => "Word export supports Page documents only.",
          docx::OfficeExportFormat::Odt => "OpenDocument export supports Page documents only.",
        },
      ),
      Err(_) => error(
        StatusCode::GATEWAY_TIMEOUT,
        "export_timeout",
        "Document conversion timed out. You can retry the export.",
      ),
      _ => error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "conversion_failed",
        "The document could not be converted.",
      ),
    },
  )
}

#[tracing::instrument(skip_all)]
async fn export_reference_presentation(
  state: &ApiState,
  actor: Uuid,
  workspace: Uuid,
  captured: &docx::CapturedDocx,
) -> Result<docx::ExportReferencePresentation, ImportError> {
  let mut presentation = docx::ExportReferencePresentation::default();
  let mut documents = std::collections::BTreeMap::new();
  let mut mentions = std::collections::BTreeSet::new();
  for span in captured
    .ir
    .native_text
    .values()
    .flat_map(|block| &block.fields)
    .flat_map(|field| &field.spans)
  {
    // Annotation text is literal; its stale atom attributes never grant access.
    if span.annotation_id.is_some() {
      continue;
    }
    if let Some(reference) = &span.reference {
      let scope = match span.reference_workspace.as_ref() {
        None => Some(workspace),
        Some(value) => value.as_str().and_then(|value| Uuid::parse_str(value).ok()),
      };
      documents
        .entry(docx::inline_reference_key(reference, span.reference_workspace.as_ref()))
        .or_insert((scope, reference.page_id.clone(), reference.params.clone()));
    }
    if let Some(mention) = &span.mention {
      mentions.insert(mention.member.clone());
    }
  }
  let blocks = captured
    .native_snapshot
    .as_ref()
    .map(|snapshot| docx::block_reference_inventory(snapshot, workspace))
    .unwrap_or_default();
  if documents.len() + blocks.len() + mentions.len() > 2048 {
    return Err(ImportError::TooLarge);
  }
  for (identity, (scope, key, params)) in documents {
    let Some(workspace) = scope else {
      continue;
    };
    if let Some(target) =
      resolve_export_target(state, actor, docx::ReferenceTarget::Document { workspace, key, params }).await?
    {
      presentation.documents.insert(identity, target);
    }
  }
  for (id, source) in blocks {
    let target = match source.target {
      Some(target) => resolve_export_target(state, actor, target).await?,
      None => None,
    };
    if let Some(mut target) = target {
      // Authored aliases may be used only after the actual target is admitted.
      if let Some(alias) = source.alias {
        target.label = alias;
      }
      presentation.blocks.insert(id, target);
    } else {
      presentation.unavailable_blocks.insert(id);
    }
  }
  if !mentions.is_empty() {
    match state
      .permission_service()
      .assert(
        &WorkspaceResource {
          user_id: actor,
          workspace_id: workspace,
        },
        WorkspaceAction::UsersRead,
      )
      .await
    {
      Ok(()) => {
        for id in mentions {
          let Ok(user) = Uuid::parse_str(&id) else {
            continue;
          };
          let Some(member) = state.workspace().effective_member(workspace, user).await? else {
            continue;
          };
          if member.status == myoxus_domain::entities::MembershipStatus::Accepted && !member.user.disabled {
            presentation.mentions.insert(id, member.user.name);
          }
        }
      }
      Err(myoxus_application::auth::AuthError::ActionForbidden) => {}
      Err(cause) => return Err(ImportError::Storage(cause)),
    }
  }
  Ok(presentation)
}

#[tracing::instrument(skip_all)]
async fn resolve_media_fallbacks(
  state: &ApiState,
  workspace: Uuid,
  source_key: &str,
  captured: &docx::CapturedDocx,
  can_read_blobs: bool,
  format: docx::OfficeExportFormat,
  presentation: &mut docx::ExportReferencePresentation,
) -> Result<(), ImportError> {
  use myoxus_application::{
    markdown::{AuthorizedMarkdownDocument, MarkdownReferenceLookup},
    ports::blob::{BlobKey, BlobStatus},
  };
  let (binary_explanation, widget_explanation) = match format {
    docx::OfficeExportFormat::Docx => (
      "Binary/player is not embedded in Word.",
      "Widget/player is not embedded in Word.",
    ),
    docx::OfficeExportFormat::Odt => (
      "Binary/player is not embedded in OpenDocument.",
      "Widget/player is not embedded in OpenDocument.",
    ),
  };
  let Some(snapshot) = &captured.native_snapshot else {
    return Ok(());
  };
  let inventory = docx::block_fallback_inventory(snapshot, &captured.ir);
  if inventory.len() > 2048 {
    return Err(ImportError::TooLarge);
  }
  let source = MarkdownReferenceLookup::new(
    &format!(
      "{}/workspace/{workspace}",
      state.config.server.origin.trim_end_matches('/')
    ),
    [AuthorizedMarkdownDocument {
      external_id: source_key.to_string(),
      title: captured.ir.document.title.clone(),
    }],
  )
  .map_err(|_| ImportError::Conversion)?;
  for (id, fallback) in inventory {
    let value = match fallback {
      docx::NativeFallback::File { key, name } => {
        let metadata = if can_read_blobs {
          match key.filter(|key| BlobKey::parse(key).is_ok()) {
            Some(key) => state
              .blob()
              .get_blob_metadata(workspace, &key)
              .await?
              .filter(|metadata| metadata.status == BlobStatus::Completed && metadata.deleted_at.is_none()),
            None => None,
          }
        } else {
          None
        };
        if let Some(metadata) = metadata {
          let kind = if metadata.mime.starts_with("audio/") {
            "Audio"
          } else if metadata.mime.starts_with("video/") {
            "Video"
          } else {
            "Attachment"
          };
          let label = name
            .filter(|name| !name.trim().is_empty())
            .map_or_else(|| kind.to_string(), |name| format!("{kind}: {name}"));
          let target = source.resolve_export_reference(&yjs::MarkdownDocumentReference {
            page_id: source_key.to_string(),
            title: None,
            description: None,
            params: Some(serde_json::json!({"blockIds":[id]})),
          });
          docx::ReadableFallback {
            label,
            url: target.map(|target| target.url),
            explanation: Some(binary_explanation),
            code: "media_reference_normalized",
          }
        } else {
          // Source Page access does not grant access to an individual blob.
          // Never reveal a cached name or its raw key after that check fails.
          docx::ReadableFallback {
            label: "[Attachment unavailable]".into(),
            url: None,
            explanation: Some(binary_explanation),
            code: "media_reference_omitted",
          }
        }
      }
      docx::NativeFallback::External { url, label } => {
        let url = url.as_deref().and_then(docx::safe_external_reference);
        let readable = url.is_some();
        docx::ReadableFallback {
          label: if readable {
            label.unwrap_or_else(|| "External content".into())
          } else {
            "[External content unavailable]".into()
          },
          url,
          explanation: Some(widget_explanation),
          code: if readable {
            "external_widget_normalized"
          } else {
            "external_widget_omitted"
          },
        }
      }
      docx::NativeFallback::Text { label } => {
        let readable = label.is_some();
        docx::ReadableFallback {
          label: label
            .map(|label| format!("[Unsupported block] {label}"))
            .unwrap_or_default(),
          url: None,
          explanation: None,
          code: if readable {
            "unsupported_block_normalized"
          } else {
            "unsupported_block_omitted"
          },
        }
      }
    };
    presentation.fallbacks.insert(id, value);
  }
  Ok(())
}

/// Use the same canonical document-key/ACL and Database read owners as normal
/// navigation. Individual denied/missing targets are safe fallbacks, never a
/// reason to reveal their cached native title or recursively read their body.
#[tracing::instrument(skip_all)]
async fn resolve_export_target(
  state: &ApiState,
  actor: Uuid,
  target: docx::ReferenceTarget,
) -> Result<Option<docx::ReadableReference>, ImportError> {
  use myoxus_application::{
    auth::AuthError,
    database::{ERR_FORBIDDEN, ERR_NOT_FOUND},
    markdown::{AuthorizedMarkdownDocument, MarkdownReferenceLookup},
  };
  match target {
    docx::ReferenceTarget::Document { workspace, key, params } => {
      let key = match crate::handlers::rpc::parse_document_key_or_pseudo_not_found(&key) {
        Ok(key) => key,
        Err(_) => return Ok(None),
      };
      let authorized = match crate::document_access::authorize_workspace_document(
        state,
        actor,
        workspace,
        DocSpaceKind::Workspace,
        &key,
        DocAction::Read,
      )
      .await
      {
        Ok(target) => target,
        Err(AuthError::ActionForbidden | AuthError::NotFound(_)) => return Ok(None),
        Err(cause) => return Err(ImportError::Storage(cause)),
      };
      let Some(document) = state
        .doc()
        .get_doc_metadata(authorized.doc_id)
        .await?
        .filter(|doc| doc.workspace_id == Some(workspace) && !doc.blocked)
      else {
        return Ok(None);
      };
      let lookup = MarkdownReferenceLookup::new(
        &format!(
          "{}/workspace/{workspace}",
          state.config.server.origin.trim_end_matches('/')
        ),
        [AuthorizedMarkdownDocument {
          external_id: document.external_id.clone(),
          title: document.title,
        }],
      )
      .map_err(|_| ImportError::Conversion)?;
      let reference = yjs::MarkdownDocumentReference {
        page_id: document.external_id,
        title: None,
        description: None,
        params,
      };
      Ok(
        lookup
          .resolve_export_reference(&reference)
          .map(|target| docx::ReadableReference {
            label: target.title,
            url: target.url,
          }),
      )
    }
    docx::ReferenceTarget::Database { workspace, id, row } => {
      let Some(services) = state.database_services() else {
        return Ok(None);
      };
      let record = match services.definition.get_database(actor, id).await {
        Ok(record) if record.database.workspace_id == workspace && record.database.deleted_at.is_none() => record,
        Ok(_) => return Ok(None),
        Err(cause) if matches!(cause.code, ERR_FORBIDDEN | ERR_NOT_FOUND) => return Ok(None),
        Err(_) => return Err(ImportError::Conversion),
      };
      if let Some(row) = row {
        match services.views.get_row_for_read(actor, id, row, false).await {
          Ok(Some(_)) => {}
          Ok(None) => return Ok(None),
          Err(cause) if matches!(cause.code, ERR_FORBIDDEN | ERR_NOT_FOUND) => return Ok(None),
          Err(_) => return Err(ImportError::Conversion),
        }
      }
      let mut url = reqwest::Url::parse(&format!(
        "{}/workspace/{workspace}/databases/{id}",
        state.config.server.origin.trim_end_matches('/')
      ))
      .map_err(|_| ImportError::Conversion)?;
      if let Some(row) = row {
        url.query_pairs_mut().append_pair("rowId", &row.to_string());
      }
      Ok(Some(docx::ReadableReference {
        label: record.database.title,
        url: url.into(),
      }))
    }
  }
}

pub(super) fn office_content_disposition(title: &str, ext: &str) -> String {
  let stem = title.trim();
  let suffix = format!(".{ext}");
  let stem = if stem.to_ascii_lowercase().ends_with(&suffix) {
    &stem[..stem.len() - suffix.len()]
  } else {
    stem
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
  let stem = if stem.is_empty() { "export" } else { stem };
  let ascii: String = stem.chars().map(|c| if c.is_ascii() { c } else { '-' }).collect();
  format!(
    "attachment; filename=\"{ascii}.{ext}\"; filename*=UTF-8''{}",
    urlencoding::encode(&format!("{stem}.{ext}"))
  )
}

fn error(status: StatusCode, code: &'static str, message: &'static str) -> Response {
  (status, Json(DocxErrorBody { code, message })).into_response()
}

fn import_error(error_value: ImportError) -> Response {
  match error_value {
    ImportError::Invalid => error(
      StatusCode::UNPROCESSABLE_ENTITY,
      "unreadable_docx",
      "This is not a readable Office document.",
    ),
    ImportError::TooLarge => error(
      StatusCode::PAYLOAD_TOO_LARGE,
      "docx_too_large",
      "The Office document exceeds the import limits.",
    ),
    ImportError::Empty => error(
      StatusCode::UNPROCESSABLE_ENTITY,
      "empty_docx",
      "No usable content was found in this Office document.",
    ),
    ImportError::PasswordRequired => error(
      StatusCode::UNPROCESSABLE_ENTITY,
      "password_required",
      "This document is protected with a password.",
    ),
    ImportError::InvalidPassword => error(
      StatusCode::UNPROCESSABLE_ENTITY,
      "invalid_password",
      "The password is incorrect.",
    ),
    ImportError::Conversion => error(
      StatusCode::INTERNAL_SERVER_ERROR,
      "conversion_failed",
      "The Office document could not be converted.",
    ),
    ImportError::Storage(err) => error(
      crate::document_access::status_from_auth_error(err),
      "import_failed",
      "The document could not be created.",
    ),
  }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DocxImportResponse {
  id: String,
  title: String,
  warnings: Vec<docx::ConversionWarning>,
  best_effort: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OfficeBlocksResponse {
  title: String,
  content_root_ids: Vec<String>,
  footnote_definition_ids: Vec<String>,
  blocks: Vec<yjs::PortableSnapshotBlock>,
  warnings: Vec<docx::ConversionWarning>,
  best_effort: bool,
}

/// Deserialized password wrapper that always wipes its buffer on drop,
/// including on validation or authorization failures.
struct SecretPassword(zeroize::Zeroizing<String>);

impl<'de> serde::Deserialize<'de> for SecretPassword {
  fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
  where
    D: serde::Deserializer<'de>,
  {
    String::deserialize(deserializer).map(|value| Self(zeroize::Zeroizing::new(value)))
  }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeFromBlobRequest {
  blob_key: String,
  filename: String,
  #[serde(default)]
  password: Option<SecretPassword>,
}

enum MultipartReadError {
  TooLarge,
  Read,
}

async fn read_capped_multipart_bytes(
  mut field: axum::extract::multipart::Field<'_>,
  max_bytes: usize,
) -> Result<Vec<u8>, MultipartReadError> {
  let mut out = Vec::new();
  while let Some(chunk) = field.chunk().await.map_err(|_| MultipartReadError::Read)? {
    if out.len().saturating_add(chunk.len()) > max_bytes {
      return Err(MultipartReadError::TooLarge);
    }
    out.extend_from_slice(&chunk);
  }
  Ok(out)
}

async fn read_capped_multipart_text(
  field: axum::extract::multipart::Field<'_>,
  max_bytes: usize,
) -> Result<String, MultipartReadError> {
  let bytes = read_capped_multipart_bytes(field, max_bytes).await?;
  String::from_utf8(bytes).map_err(|_| MultipartReadError::Read)
}

async fn read_capped_multipart_password(
  mut field: axum::extract::multipart::Field<'_>,
  max_bytes: usize,
) -> Result<zeroize::Zeroizing<String>, MultipartReadError> {
  let mut buf = zeroize::Zeroizing::new(Vec::new());
  while let Some(chunk) = field.chunk().await.map_err(|_| MultipartReadError::Read)? {
    if buf.len().saturating_add(chunk.len()) > max_bytes {
      return Err(MultipartReadError::TooLarge);
    }
    buf.extend_from_slice(&chunk);
  }
  let raw = std::mem::take(&mut *buf);
  match String::from_utf8(raw) {
    Ok(text) => Ok(zeroize::Zeroizing::new(text)),
    Err(err) => {
      let mut invalid = err.into_bytes();
      zeroize::Zeroize::zeroize(&mut invalid);
      Err(MultipartReadError::Read)
    }
  }
}

pub(crate) fn is_disallowed_office_blob_key(key: &BlobKey) -> bool {
  BlobService::is_disallowed_attachment_blob_key(key)
}

fn map_attachment_blob_error(error: AttachmentBlobError) -> ImportError {
  match error {
    AttachmentBlobError::DisallowedKey => ImportError::Storage(myoxus_application::auth::AuthError::InvalidInput(
      "invalid blob key".into(),
    )),
    AttachmentBlobError::NotFound => ImportError::Storage(myoxus_application::auth::AuthError::NotFound("blob".into())),
    AttachmentBlobError::Empty => ImportError::Empty,
    AttachmentBlobError::TooLarge => ImportError::TooLarge,
    AttachmentBlobError::Storage(err) => ImportError::Storage(err),
  }
}

async fn publish_created_office_page(
  state: &ApiState,
  workspace: Uuid,
  actor: Uuid,
  parsed: docx::PreparedDocx,
) -> Result<docx::ImportedDocx, ImportError> {
  state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: actor,
        workspace_id: workspace,
      },
      WorkspaceAction::CreateDoc,
    )
    .await
    .map_err(ImportError::Storage)?;
  let result = docx::publish_docx(parsed, workspace, actor, state.blob(), state.doc()).await?;
  // Publish persisted leaf before workspace root so subscribed clients observe
  // document bytes before workspace membership (LRN-20260430-PDF-V2-PERMISSION-FIRST).
  for (key, delta) in [
    (result.doc.external_id.clone(), &result.sync_updates.document),
    (workspace.to_string(), &result.sync_updates.workspace_root),
  ] {
    if crate::websocket::publish_persisted_workspace_doc_update(state, workspace, &key, delta, actor)
      .await
      .is_err()
    {
      // The page is committed even if live fan-out is unavailable. Reconnect
      // reads the same persisted deltas; never report a rolled-back creation.
      tracing::warn!(%workspace, "Office page committed but live publication was delayed");
    }
  }
  Ok(result)
}

/// Backward-compatible alias delegating directly to [`import_office_handler`].
#[tracing::instrument(skip_all)]
pub async fn import_docx_handler(
  state: State<ApiState>,
  workspace: Path<String>,
  headers: HeaderMap,
  multipart: Result<Multipart, MultipartRejection>,
) -> Response {
  import_office_handler(state, workspace, headers, multipart).await
}

/// Import one Office document (`.docx`, `.doc`, `.odt`, `.fodt`, or `.rtf`) with
/// an optional ephemeral decryption `password` field into a new editable Page.
#[tracing::instrument(skip_all)]
pub async fn import_office_handler(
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
        "Select one Office document (.docx, .doc, .odt, .fodt, or .rtf).",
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

  // Bound slow multipart uploads with a dedicated upload permit and timeout so
  // stalled clients cannot starve the CPU conversion semaphore (`IMPORT_PERMITS`).
  let upload_permits = UPLOAD_PERMITS.get_or_init(|| Arc::new(Semaphore::new(4)));
  let Ok(upload_permit) = upload_permits.clone().try_acquire_owned() else {
    return error(
      StatusCode::TOO_MANY_REQUESTS,
      "import_busy",
      "Document conversion is busy. Try again shortly.",
    );
  };
  let read_result = tokio::time::timeout(MULTIPART_READ_TIMEOUT, async {
    let mut file: Option<(String, Vec<u8>)> = None;
    let mut password: Option<zeroize::Zeroizing<String>> = None;
    loop {
      let field = match multipart.next_field().await {
        Ok(field) => field,
        Err(_) => {
          return Err(error(
            StatusCode::BAD_REQUEST,
            "invalid_upload",
            "The uploaded document could not be read.",
          ));
        }
      };
      let Some(field) = field else {
        break;
      };
      match field.name() {
        Some("file") if file.is_none() => {
          let filename = field.file_name().unwrap_or("").to_string();
          if !docx::OfficeImportFormat::is_supported_filename(&filename) {
            return Err(error(
              StatusCode::UNPROCESSABLE_ENTITY,
              "invalid_format",
              "Select a .docx, .doc, .odt, .fodt, or .rtf document.",
            ));
          }
          let bytes = match read_capped_multipart_bytes(field, MAX_UPLOAD).await {
            Ok(bytes) => bytes,
            Err(MultipartReadError::TooLarge) => {
              return Err(error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "docx_too_large",
                "The Office document exceeds the import limits.",
              ));
            }
            Err(MultipartReadError::Read) => {
              return Err(error(
                StatusCode::BAD_REQUEST,
                "invalid_upload",
                "The uploaded document could not be read.",
              ));
            }
          };
          file = Some((filename, bytes));
        }
        Some("password") if password.is_none() => {
          let text = match read_capped_multipart_password(field, MAX_PASSWORD_BYTES).await {
            Ok(text) => text,
            Err(MultipartReadError::TooLarge) => {
              return Err(error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_password",
                "The password is incorrect.",
              ));
            }
            Err(MultipartReadError::Read) => {
              return Err(error(
                StatusCode::BAD_REQUEST,
                "invalid_upload",
                "The document password could not be read.",
              ));
            }
          };
          password = Some(text);
        }
        _ => {
          return Err(error(
            StatusCode::BAD_REQUEST,
            "invalid_upload",
            "Select exactly one Office document.",
          ));
        }
      }
    }
    let Some((filename, bytes)) = file else {
      return Err(error(
        StatusCode::BAD_REQUEST,
        "invalid_upload",
        "Select an Office document to import.",
      ));
    };
    Ok((filename, bytes, password))
  })
  .await;
  drop(upload_permit);
  let (filename, bytes, password) = match read_result {
    Ok(Ok(parsed)) => parsed,
    Ok(Err(response)) => return response,
    Err(_) => {
      return error(
        StatusCode::REQUEST_TIMEOUT,
        "upload_timeout",
        "The document upload timed out. Try again.",
      );
    }
  };

  let permits = IMPORT_PERMITS.get_or_init(|| Arc::new(Semaphore::new(2)));
  let Ok(permit) = permits.clone().try_acquire_owned() else {
    return error(
      StatusCode::TOO_MANY_REQUESTS,
      "import_busy",
      "Document conversion is busy. Try again shortly.",
    );
  };

  // The detached operation owns admission until blocking conversion and page
  // publication actually finish. Timing out or closing the HTTP waiter cannot
  // make a second conversion run in its place while the first is still active.
  let task = tokio::spawn(async move {
    let _permit = permit;
    let visuals = state
      .preview_runtime
      .document_figure_context(&state, workspace)
      .await
      .ok();
    let parsed = tokio::task::spawn_blocking(move || {
      let pw = password.as_deref().map(String::as_str);
      docx::prepare_office_with_visuals(&bytes, &filename, pw, visuals.as_ref())
    })
    .await
    .map_err(|_| ImportError::Conversion)??;
    publish_created_office_page(&state, workspace, actor, parsed).await
  });
  match tokio::time::timeout(std::time::Duration::from_secs(120), task).await {
    Ok(Ok(Ok(result))) => (
      StatusCode::CREATED,
      Json(DocxImportResponse {
        id: result.doc.external_id,
        title: result.doc.title,
        warnings: result.warnings,
        best_effort: true,
      }),
    )
      .into_response(),
    Ok(Ok(Err(error_value))) => import_error(error_value),
    Ok(Err(_)) => error(
      StatusCode::INTERNAL_SERVER_ERROR,
      "import_failed",
      "The Office document could not be created.",
    ),
    Err(_) => error(
      StatusCode::GATEWAY_TIMEOUT,
      "import_outcome_unknown",
      "The import is still finishing. Check your workspace documents before trying again.",
    ),
  }
}

/// Extract pre-partitioned portable blocks from one uploaded Office file for
/// insertion into an existing open Page without creating a new Page.
#[tracing::instrument(skip_all)]
pub async fn import_office_blocks_handler(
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
        "Select one Office document (.docx, .doc, .odt, .fodt, or .rtf).",
      );
    }
  };

  // Require `targetDocId` before `file` so `DocAction::Update` is authorized
  // before buffering up to 100 MiB of uploaded bytes in memory.
  let upload_permits = UPLOAD_PERMITS.get_or_init(|| Arc::new(Semaphore::new(4)));
  let Ok(upload_permit) = upload_permits.clone().try_acquire_owned() else {
    return error(
      StatusCode::TOO_MANY_REQUESTS,
      "import_busy",
      "Document conversion is busy. Try again shortly.",
    );
  };
  let read_result = tokio::time::timeout(MULTIPART_READ_TIMEOUT, async {
    let mut file: Option<(String, Vec<u8>)> = None;
    let mut target_authorized = false;
    let mut password: Option<zeroize::Zeroizing<String>> = None;
    loop {
      let field = match multipart.next_field().await {
        Ok(field) => field,
        Err(_) => {
          return Err(error(
            StatusCode::BAD_REQUEST,
            "invalid_upload",
            "The uploaded document could not be read.",
          ));
        }
      };
      let Some(field) = field else {
        break;
      };
      match field.name() {
        Some("targetDocId") if !target_authorized => {
          let text = match read_capped_multipart_text(field, MAX_TARGET_DOC_ID_BYTES).await {
            Ok(text) => text.trim().to_string(),
            Err(MultipartReadError::TooLarge) => {
              return Err(error(
                StatusCode::BAD_REQUEST,
                "invalid_document",
                "The target document identifier is invalid.",
              ));
            }
            Err(MultipartReadError::Read) => {
              return Err(error(
                StatusCode::BAD_REQUEST,
                "invalid_upload",
                "The target document identifier could not be read.",
              ));
            }
          };
          if text.is_empty() || text.len() > MAX_TARGET_DOC_ID_BYTES {
            return Err(error(
              StatusCode::BAD_REQUEST,
              "invalid_document",
              "The target document identifier is invalid.",
            ));
          }
          let key = match crate::handlers::rpc::parse_document_key_or_pseudo_not_found(&text) {
            Ok(key) => key,
            Err(status) => {
              return Err(error(status, "invalid_document", "The document identifier is invalid."));
            }
          };
          if let Err(cause) = crate::document_access::authorize_workspace_document(
            &state,
            actor,
            workspace,
            DocSpaceKind::Workspace,
            &key,
            DocAction::Update,
          )
          .await
          {
            return Err(error(
              crate::document_access::status_from_auth_error(cause),
              "update_denied",
              "You cannot edit this document.",
            ));
          }
          target_authorized = true;
        }
        Some("file") if file.is_none() => {
          if !target_authorized {
            return Err(error(
              StatusCode::BAD_REQUEST,
              "invalid_upload",
              "Provide targetDocId before file.",
            ));
          }
          let filename = field.file_name().unwrap_or("").to_string();
          if !docx::OfficeImportFormat::is_supported_filename(&filename) {
            return Err(error(
              StatusCode::UNPROCESSABLE_ENTITY,
              "invalid_format",
              "Select a .docx, .doc, .odt, .fodt, or .rtf document.",
            ));
          }
          let bytes = match read_capped_multipart_bytes(field, MAX_UPLOAD).await {
            Ok(bytes) => bytes,
            Err(MultipartReadError::TooLarge) => {
              return Err(error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "docx_too_large",
                "The Office document exceeds the import limits.",
              ));
            }
            Err(MultipartReadError::Read) => {
              return Err(error(
                StatusCode::BAD_REQUEST,
                "invalid_upload",
                "The uploaded document could not be read.",
              ));
            }
          };
          file = Some((filename, bytes));
        }
        Some("password") if password.is_none() => {
          let text = match read_capped_multipart_password(field, MAX_PASSWORD_BYTES).await {
            Ok(text) => text,
            Err(MultipartReadError::TooLarge) => {
              return Err(error(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_password",
                "The password is incorrect.",
              ));
            }
            Err(MultipartReadError::Read) => {
              return Err(error(
                StatusCode::BAD_REQUEST,
                "invalid_upload",
                "The document password could not be read.",
              ));
            }
          };
          password = Some(text);
        }
        _ => {
          return Err(error(
            StatusCode::BAD_REQUEST,
            "invalid_upload",
            "Provide exactly one document file and one targetDocId.",
          ));
        }
      }
    }
    if !target_authorized {
      return Err(error(
        StatusCode::BAD_REQUEST,
        "invalid_upload",
        "Provide an Office document and targetDocId.",
      ));
    }
    let Some((filename, bytes)) = file else {
      return Err(error(
        StatusCode::BAD_REQUEST,
        "invalid_upload",
        "Provide an Office document and targetDocId.",
      ));
    };
    Ok((filename, bytes, password))
  })
  .await;
  drop(upload_permit);
  let (filename, bytes, password) = match read_result {
    Ok(Ok(parsed)) => parsed,
    Ok(Err(response)) => return response,
    Err(_) => {
      return error(
        StatusCode::REQUEST_TIMEOUT,
        "upload_timeout",
        "The document upload timed out. Try again.",
      );
    }
  };

  let permits = IMPORT_PERMITS.get_or_init(|| Arc::new(Semaphore::new(2)));
  let Ok(permit) = permits.clone().try_acquire_owned() else {
    return error(
      StatusCode::TOO_MANY_REQUESTS,
      "import_busy",
      "Document conversion is busy. Try again shortly.",
    );
  };

  let task = tokio::spawn(async move {
    let _permit = permit;
    let visuals = state
      .preview_runtime
      .document_figure_context(&state, workspace)
      .await
      .ok();
    let prepared = tokio::task::spawn_blocking(move || {
      let pw = password.as_deref().map(String::as_str);
      docx::prepare_office_blocks_with_password(&bytes, &filename, pw, visuals.as_ref())
    })
    .await
    .map_err(|_| ImportError::Conversion)??;
    if prepared.has_assets() {
      state
        .permission_service()
        .assert(
          &WorkspaceResource {
            user_id: actor,
            workspace_id: workspace,
          },
          WorkspaceAction::BlobsWrite,
        )
        .await
        .map_err(ImportError::Storage)?;
    }
    docx::materialize_office_blocks(prepared, workspace, state.blob()).await
  });

  match tokio::time::timeout(std::time::Duration::from_secs(120), task).await {
    Ok(Ok(Ok(result))) => (
      StatusCode::OK,
      [(axum::http::header::CACHE_CONTROL, "no-store")],
      Json(OfficeBlocksResponse {
        title: result.title,
        content_root_ids: result.content_root_ids,
        footnote_definition_ids: result.footnote_definition_ids,
        blocks: result.blocks,
        warnings: result.warnings,
        best_effort: true,
      }),
    )
      .into_response(),
    Ok(Ok(Err(error_value))) => import_error(error_value),
    Ok(Err(_)) => error(
      StatusCode::INTERNAL_SERVER_ERROR,
      "conversion_failed",
      "The Office document could not be converted.",
    ),
    Err(_) => error(
      StatusCode::GATEWAY_TIMEOUT,
      "import_timeout",
      "Document conversion timed out. You can try again.",
    ),
  }
}

/// Convert an already-stored workspace attachment blob directly into a new
/// editable Myoxus Page without modifying or deleting the original blob.
#[tracing::instrument(skip_all)]
pub async fn import_office_from_blob_handler(
  State(state): State<ApiState>,
  Path(workspace): Path<String>,
  headers: HeaderMap,
  Json(req): Json<OfficeFromBlobRequest>,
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
          "You do not have permission to convert attachments into pages in this workspace.",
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
  if is_disallowed_office_blob_key(&blob_key) {
    return error(
      StatusCode::BAD_REQUEST,
      "invalid_blob_key",
      "The attachment blob key is invalid.",
    );
  }
  let filename = req.filename.trim().to_string();
  if !docx::OfficeImportFormat::is_supported_filename(&filename) {
    return error(
      StatusCode::UNPROCESSABLE_ENTITY,
      "invalid_format",
      "Select a .docx, .doc, .odt, .fodt, or .rtf document.",
    );
  }
  let password = match req.password {
    Some(pw) if pw.0.len() <= MAX_PASSWORD_BYTES => Some(pw.0),
    Some(_) => {
      return error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid_password",
        "The password is incorrect.",
      );
    }
    None => None,
  };

  let permits = IMPORT_PERMITS.get_or_init(|| Arc::new(Semaphore::new(2)));
  let Ok(permit) = permits.clone().try_acquire_owned() else {
    return error(
      StatusCode::TOO_MANY_REQUESTS,
      "import_busy",
      "Document conversion is busy. Try again shortly.",
    );
  };

  let task = tokio::spawn(async move {
    let _permit = permit;
    let blob = state
      .blob()
      .read_attachment_blob_bounded(workspace, &blob_key, MAX_UPLOAD as u64)
      .await
      .map_err(map_attachment_blob_error)?;
    let visuals = state
      .preview_runtime
      .document_figure_context(&state, workspace)
      .await
      .ok();
    let bytes = blob.data;
    let parsed = tokio::task::spawn_blocking(move || {
      let pw = password.as_deref().map(String::as_str);
      docx::prepare_office_with_visuals(&bytes, &filename, pw, visuals.as_ref())
    })
    .await
    .map_err(|_| ImportError::Conversion)??;
    publish_created_office_page(&state, workspace, actor, parsed).await
  });

  match tokio::time::timeout(std::time::Duration::from_secs(120), task).await {
    Ok(Ok(Ok(result))) => (
      StatusCode::CREATED,
      Json(DocxImportResponse {
        id: result.doc.external_id,
        title: result.doc.title,
        warnings: result.warnings,
        best_effort: true,
      }),
    )
      .into_response(),
    Ok(Ok(Err(error_value))) => import_error(error_value),
    Ok(Err(_)) => error(
      StatusCode::INTERNAL_SERVER_ERROR,
      "import_failed",
      "The Office document could not be created.",
    ),
    Err(_) => error(
      StatusCode::GATEWAY_TIMEOUT,
      "import_outcome_unknown",
      "The import is still finishing. Check your workspace documents before trying again.",
    ),
  }
}

/// Bounded, zero-mutation read-only preview for a stored Office attachment blob.
/// Authorizes `WorkspaceAction::BlobsRead` only so read-only viewers can inspect
/// `.docx`, `.doc`, `.odt`, `.fodt`, and `.rtf` attachments without mutating state.
#[tracing::instrument(skip_all)]
pub async fn office_preview_handler(
  State(state): State<ApiState>,
  Path(workspace): Path<String>,
  headers: HeaderMap,
  Json(req): Json<OfficeFromBlobRequest>,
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
  if is_disallowed_office_blob_key(&blob_key) {
    return error(
      StatusCode::BAD_REQUEST,
      "invalid_blob_key",
      "The attachment blob key is invalid.",
    );
  }
  let filename = req.filename.trim().to_string();
  if !docx::OfficeImportFormat::is_supported_filename(&filename) {
    return error(
      StatusCode::UNPROCESSABLE_ENTITY,
      "invalid_format",
      "Select a .docx, .doc, .odt, .fodt, or .rtf document.",
    );
  }
  let password = match req.password {
    Some(pw) if pw.0.len() <= MAX_PASSWORD_BYTES => Some(pw.0),
    Some(_) => {
      return error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid_password",
        "The password is incorrect.",
      );
    }
    None => None,
  };

  let permits = PREVIEW_PERMITS.get_or_init(|| Arc::new(Semaphore::new(4)));
  let Ok(permit) = permits.clone().try_acquire_owned() else {
    return error(
      StatusCode::TOO_MANY_REQUESTS,
      "preview_busy",
      "Document preview is busy. Try again shortly.",
    );
  };

  let task = tokio::spawn(async move {
    let _permit = permit;
    let blob = state
      .blob()
      .read_attachment_blob_bounded(workspace, &blob_key, MAX_UPLOAD as u64)
      .await
      .map_err(map_attachment_blob_error)?;
    let visuals = state
      .preview_runtime
      .document_figure_context(&state, workspace)
      .await
      .ok();
    let bytes = blob.data;
    tokio::task::spawn_blocking(move || {
      let pw = password.as_deref().map(String::as_str);
      docx::prepare_office_preview(&bytes, &filename, pw, visuals.as_ref())
    })
    .await
    .map_err(|_| ImportError::Conversion)?
  });

  match tokio::time::timeout(std::time::Duration::from_secs(30), task).await {
    Ok(Ok(Ok(preview))) => (
      StatusCode::OK,
      [(axum::http::header::CACHE_CONTROL, "no-store")],
      Json(preview),
    )
      .into_response(),
    Ok(Ok(Err(err))) => match err {
      ImportError::Invalid => error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "unreadable_office",
        "This is not a readable Office document.",
      ),
      ImportError::Empty => error(
        StatusCode::UNPROCESSABLE_ENTITY,
        "empty_office",
        "No previewable content was found in this Office document.",
      ),
      other => import_error(other),
    },
    Ok(Err(_)) => error(
      StatusCode::INTERNAL_SERVER_ERROR,
      "preview_failed",
      "The Office document preview could not be generated.",
    ),
    Err(_) => error(
      StatusCode::GATEWAY_TIMEOUT,
      "preview_timeout",
      "Document preview timed out. Try downloading the file instead.",
    ),
  }
}
