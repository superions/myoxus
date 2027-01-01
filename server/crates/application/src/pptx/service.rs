// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Authoritative application service for presentation discovery, creation, reading, surgical
//! CRDT patching, bounded visual previews, and PowerPoint (`.pptx`) import/export.
//!
//! Coordinates [`DocService`], [`DocumentMetadataService`], [`BlobService`],
//! [`TemplateRegistryService`], [`PermissionService`], and [`PresentationRuntimePort`] without
//! any direct dependency on `api` or `infrastructure`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use bytes::Bytes;
use myoxus_domain::entities::DocumentMetadataPatch;
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use myoxus_domain::template_registry::{
  RevisionState, SelectionMode, TemplateCatalogEntry, TemplateRevision, TemplateStatus,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use thiserror::Error;
use tracing::{instrument, warn};
use uuid::Uuid;
use yjs::edgeless::{
  DeckRole, EdgelessBound, EdgelessDeckSnapshot, EdgelessFrameSnapshot, EdgelessRichBlock, EdgelessSlideElement,
  PresentationDeckMeta, PresentationDeckTheme, SlideTransition, read_edgeless_deck,
};
use yjs::edgeless_mutation::{
  EdgelessElementPatch, EdgelessMutation, EdgelessMutationError, EdgelessMutationOutput, EdgelessMutationReceipt,
  EdgelessSlideElementInput, MAX_EDGELESS_MUTATION_OPS, apply_edgeless_mutations,
};
use yrs::updates::decoder::Decode;

use crate::auth::{AuthError, AuthResult};
use crate::doc::{DocRevisionCheckedUpdateOutcome, DocService, canonical_yjs_revision};
use crate::document_metadata::DocumentMetadataService;
use crate::docx::{ConversionWarning, FontToEmbed, PreviewVisuals};
use crate::permission::{AccessController, DocResource, PermissionService, WorkspaceResource};
use crate::ports::blob::{BlobKey, BlobStatus};
use crate::ports::blob_service::{AttachmentBlobError, BlobService};
use crate::pptx::export::{
  PptxExportError, PptxExportFonts, capture_export_source, collect_referenced_blob_keys,
  collect_referenced_font_families, encode_export_with_fonts_and_limits, resolve_export_blobs,
};
use crate::pptx::import::{PptxImportError, prepare_pptx_with_fonts_and_visuals, publish_pptx, rgba_to_hex};
use crate::pptx::raster::{
  MAX_MCP_PREVIEW_SLIDES, MAX_MCP_PREVIEW_TOTAL_BYTES, MAX_MCP_PREVIEW_WIDTH, PreviewRenderedSlide, RasterError,
  render_edgeless_slides_preview_webp, try_acquire_mcp_preview_permit,
};
use crate::pptx::retheme::{ThemePaletteInput, manifest_is_theme_adaptive, project_theme_descriptor};
use crate::pptx::template_bundle::extract_master_potx_from_bundle;
use crate::pptx::template_materializer::{
  CustomDeckSpec, LoadedPresentationTemplate, MAX_MATERIALIZED_SLIDES, MaterializedTemplateAsset,
  PresentationTemplateDescriptor, SlideSlotContent, load_presentation_template, materialize_custom_deck,
  materialize_deck_from_template, plan_apply_template,
};
use crate::pptx::theme_projection::resolve_or_retheme_bundle_blocking;
use crate::template_registry::TemplateRegistryService;
use crate::template_registry::bundle::{Manifest, TemplateBundleZipLimits};

/// Default starter template slug used when `presentation_create` omits both `template_id` and
/// custom canvas dimensions.
pub const DEFAULT_STARTER_TEMPLATE_SLUG: &str = "myoxus-clean-16x9";
/// Maximum inline Base64 `.pptx` payload returned by `presentation_export_pptx` (2 MiB).
pub const MAX_INLINE_PPTX_BASE64_BYTES: usize = 2 * 1024 * 1024;
/// Maximum PowerPoint upload/blob size accepted for `presentation_import_pptx` (64 MiB).
pub const MAX_PPTX_IMPORT_BLOB_BYTES: u64 = 64 * 1024 * 1024;
/// Maximum slides returned by one `presentation_slide_get` call.
pub const MAX_SLIDE_GET_SELECTION: usize = 10;
/// Maximum slides per page returned by `presentation_get`.
pub const MAX_DECK_GET_LIMIT: usize = 100;
/// Default slide page size returned by `presentation_get`.
pub const DEFAULT_DECK_GET_LIMIT: usize = 50;
/// Timeout for CPU-bound slide preview rendering and PPTX import/export tasks.
const PRESENTATION_CPU_TASK_TIMEOUT: Duration = Duration::from_secs(60);
/// Canonical PowerPoint MIME type.
pub const PPTX_MIME_TYPE: &str = "application/vnd.openxmlformats-officedocument.presentationml.presentation";

/// Runtime adapter port implemented by the API composition root (`api::presentation_mcp`) so
/// `myoxus-application` stays free of `api` and `infrastructure` dependencies.
#[async_trait]
pub trait PresentationRuntimePort: Send + Sync {
  /// Loads the effective workspace/server light+dark branding palette for theme-adaptive templates.
  async fn load_effective_palette(&self, workspace_id: Uuid) -> ThemePaletteInput;

  /// Loads workspace-approved PPTX typography families and static TTF/OTF font faces.
  async fn load_approved_fonts(
    &self,
    workspace_id: Uuid,
    extra_families: &BTreeSet<String>,
  ) -> (PptxExportFonts, Vec<FontToEmbed>);

  /// Reads raw bytes for a stored template bundle blob key.
  async fn read_template_bundle_blob(&self, blob_key: &str) -> AuthResult<Vec<u8>>;

  /// Returns `true` when the workspace template registry feature is enabled.
  async fn is_template_registry_enabled(&self) -> bool;

  /// Broadcasts an already-persisted Yjs update to connected live WebSocket collaborators.
  async fn publish_live_doc_update(
    &self,
    workspace_id: Uuid,
    document_key: &str,
    delta: &[u8],
    actor_user_id: Uuid,
  ) -> bool;

  /// Optional SVG figure-outlining context used during PPTX import.
  async fn load_preview_visuals(&self, _workspace_id: Uuid) -> Option<PreviewVisuals> {
    None
  }
}

/// Application-layer error type for [`PresentationService`].
#[derive(Debug, Error)]
pub enum PresentationServiceError {
  #[error("permission denied")]
  Forbidden,

  #[error("{0} not found")]
  NotFound(String),

  #[error("invalid input: {0}")]
  InvalidInput(String),

  #[error("revision conflict: expected {expected}, current is {current}")]
  RevisionConflict { expected: String, current: String },

  #[error("presentation runtime busy: {0}")]
  Busy(String),

  #[error("payload exceeds limits: {0}")]
  TooLarge(String),

  #[error("presentation capability unavailable: {0}")]
  Unavailable(String),

  #[error("internal presentation error: {0}")]
  Internal(String),
}

impl From<AuthError> for PresentationServiceError {
  fn from(err: AuthError) -> Self {
    match err {
      AuthError::ActionForbidden => Self::Forbidden,
      AuthError::NotFound(what) => Self::NotFound(what),
      AuthError::InvalidInput(msg) => Self::InvalidInput(msg),
      AuthError::InvalidYjsUpdate => Self::InvalidInput("invalid Yjs document state".into()),
      other => Self::Internal(other.to_string()),
    }
  }
}

impl From<EdgelessMutationError> for PresentationServiceError {
  fn from(err: EdgelessMutationError) -> Self {
    match err {
      EdgelessMutationError::FrameNotFound(id) => Self::NotFound(format!("slide frame '{id}'")),
      EdgelessMutationError::ElementNotFound(id) => Self::NotFound(format!("element '{id}'")),
      other => Self::InvalidInput(other.to_string()),
    }
  }
}

/// Request payload for [`PresentationService::create_presentation`].
#[derive(Debug, Clone)]
pub struct CreatePresentationRequest {
  pub title: String,
  /// Optional template UUID or slug. When omitted (and `custom_canvas` is false), defaults to
  /// enabled `myoxus-clean-16x9` or a workspace-themed clean 16:9 deck.
  pub template_id: Option<String>,
  pub template_revision_id: Option<String>,
  pub custom_canvas: bool,
  pub aspect_ratio: Option<String>,
  pub slide_width: Option<f64>,
  pub slide_height: Option<f64>,
  pub background: Option<String>,
  pub theme: Option<PresentationDeckTheme>,
  pub default_transition: Option<SlideTransition>,
  pub slides: Vec<SlideSlotContent>,
}

/// Receipt returned by [`PresentationService::create_presentation`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedPresentation {
  pub doc_id: Uuid,
  pub external_id: String,
  pub title: String,
  pub revision: String,
  pub slide_count: usize,
  pub frame_ids: Vec<String>,
  pub deck_meta: PresentationDeckMeta,
  pub primary_mode: String,
}

/// Compact slide outline returned in paginated [`PresentationDeckSummary`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentationSlideOutline {
  pub slide_number: usize,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub visible_slide_number: Option<usize>,
  pub frame_id: String,
  pub title: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub slide_layout: Option<String>,
  pub hidden: bool,
  pub has_notes: bool,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub notes_preview: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub transition: Option<SlideTransition>,
  pub background: String,
  pub bound: EdgelessBound,
  pub element_count: usize,
  pub user_element_count: usize,
  pub master_layer_count: usize,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub morph_key: Option<String>,
}

/// Paginated deck overview returned by [`PresentationService::get_deck`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentationDeckSummary {
  pub external_id: String,
  pub title: String,
  pub revision: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub deck_meta: Option<PresentationDeckMeta>,
  pub total_slides: usize,
  pub visible_slides: usize,
  pub offset: usize,
  pub limit: usize,
  pub has_more: bool,
  pub unframed_element_count: usize,
  pub slides: Vec<PresentationSlideOutline>,
}

/// Slide selection filter shared by `presentation_slide_get` and `presentation_preview`.
#[derive(Debug, Clone, Default)]
pub struct SlideSelectionRequest {
  pub frame_ids: Vec<String>,
  /// 1-based slide indices in presentation order.
  pub slide_numbers: Vec<usize>,
}

/// Detailed view of a single element on a slide with both slide-local and canvas-world bounds.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentationElementDetail {
  pub id: String,
  pub kind: &'static str,
  pub index: String,
  pub slide_bound: EdgelessBound,
  pub world_bound: EdgelessBound,
  pub locked_by_self: bool,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub deck_role: Option<DeckRole>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub morph_key: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub markdown_preview: Option<String>,
  pub properties: serde_json::Value,
}

/// Full structured view of one selected slide returned by [`PresentationService::get_slides`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentationSlideDetail {
  pub slide_number: usize,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub visible_slide_number: Option<usize>,
  pub frame_id: String,
  pub title: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub slide_layout: Option<String>,
  pub background: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub notes: Option<String>,
  pub hidden: bool,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub transition: Option<SlideTransition>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub morph_key: Option<String>,
  pub bound: EdgelessBound,
  pub elements: Vec<PresentationElementDetail>,
}

/// Response returned by [`PresentationService::get_slides`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentationSlidesDetail {
  pub external_id: String,
  pub title: String,
  pub revision: String,
  pub total_slides: usize,
  pub slides: Vec<PresentationSlideDetail>,
}

/// High-level patch operation accepted by [`PresentationService::patch_presentation`].
#[derive(Debug, Clone)]
pub enum PresentationPatchOp {
  UpdateDeckMeta {
    page_title: Option<String>,
    deck_meta: PresentationDeckMeta,
    merge: bool,
  },
  ApplyTemplate {
    template_id: Option<String>,
    template_revision_id: Option<String>,
    layout_overrides: Option<BTreeMap<String, String>>,
  },
  AddSlide {
    id: Option<String>,
    title: String,
    insert_at: Option<usize>,
    bound: Option<EdgelessBound>,
    background: Option<String>,
    notes: Option<String>,
    hidden: bool,
    slide_layout: Option<String>,
    transition: Option<SlideTransition>,
    morph_key: Option<String>,
    elements: Vec<EdgelessSlideElementInput>,
    reflow_horizontal: bool,
  },
  UpdateSlide {
    frame_id: String,
    title: Option<String>,
    background: Option<String>,
    notes: Option<Option<String>>,
    slide_layout: Option<Option<String>>,
    transition: Option<Option<SlideTransition>>,
    hidden: Option<bool>,
    morph_key: Option<Option<String>>,
    bound: Option<EdgelessBound>,
    move_children_with_bound: bool,
  },
  DuplicateSlide {
    source_frame_id: String,
    insert_at: Option<usize>,
    title: Option<String>,
    reflow_horizontal: bool,
  },
  ReorderSlides {
    frame_ids: Vec<String>,
    reflow_horizontal: bool,
  },
  DeleteSlide {
    frame_id: String,
  },
  AddElement {
    frame_id: Option<String>,
    element: Box<EdgelessSlideElementInput>,
    relative_to_slide: bool,
  },
  UpdateElement {
    element_id: String,
    frame_id: Option<String>,
    patch: Box<EdgelessElementPatch>,
  },
  DeleteElement {
    element_id: String,
  },
  GroupElements {
    frame_id: String,
    element_ids: Vec<String>,
    title: Option<String>,
    id: Option<String>,
  },
  UngroupElements {
    group_id: String,
  },
}

/// Receipt returned by [`PresentationService::patch_presentation`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchedPresentation {
  pub doc_id: Uuid,
  pub external_id: String,
  pub previous_revision: String,
  pub revision: String,
  pub sequence: i64,
  pub slide_count: usize,
  pub receipts: Vec<EdgelessMutationReceipt>,
  pub created_frame_ids: Vec<String>,
  pub updated_frame_ids: Vec<String>,
  pub deleted_frame_ids: Vec<String>,
  pub created_element_ids: Vec<String>,
  pub updated_element_ids: Vec<String>,
  pub deleted_element_ids: Vec<String>,
}

/// Visual preview metadata + encoded WebP slide images returned by [`PresentationService::preview_slides`].
#[derive(Debug, Clone)]
pub struct PresentationPreviewResult {
  pub external_id: String,
  pub title: String,
  pub revision: String,
  pub total_slides: usize,
  pub slides: Vec<PreviewRenderedSlide>,
  pub warnings: Vec<ConversionWarning>,
}

/// Receipt returned by [`PresentationService::import_pptx_from_blob`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedPresentationResult {
  pub doc_id: Uuid,
  pub external_id: String,
  pub title: String,
  pub revision: String,
  pub slide_count: usize,
  pub warnings: Vec<ConversionWarning>,
  pub best_effort: bool,
}

/// Result returned by [`PresentationService::export_pptx`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedPresentationResult {
  pub external_id: String,
  pub filename: String,
  pub mime_type: String,
  pub size_bytes: usize,
  pub sha256: String,
  pub warnings: Vec<ConversionWarning>,
  pub download_path: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub data_base64: Option<String>,
  pub inline_base64_omitted: bool,
}

/// Application service owning all presentation lifecycle, authoring, preview, and PPTX workflows.
#[derive(Clone)]
pub struct PresentationService {
  doc_service: DocService,
  metadata_service: Option<DocumentMetadataService>,
  blob_service: Arc<BlobService>,
  template_registry: Option<TemplateRegistryService>,
  permission_service: Arc<PermissionService>,
  runtime: Arc<dyn PresentationRuntimePort>,
  zip_limits: TemplateBundleZipLimits,
  document_export_max_bytes: usize,
}

impl PresentationService {
  #[allow(clippy::too_many_arguments)]
  pub fn new(
    doc_service: DocService,
    metadata_service: Option<DocumentMetadataService>,
    blob_service: Arc<BlobService>,
    template_registry: Option<TemplateRegistryService>,
    permission_service: Arc<PermissionService>,
    runtime: Arc<dyn PresentationRuntimePort>,
    zip_limits: TemplateBundleZipLimits,
    document_export_max_bytes: usize,
  ) -> Self {
    Self {
      doc_service,
      metadata_service,
      blob_service,
      template_registry,
      permission_service,
      runtime,
      zip_limits,
      document_export_max_bytes: document_export_max_bytes.max(1024 * 1024),
    }
  }

  /// Lists workspace-authorized presentation templates with effective projected themes and
  /// extracted layout placeholder slots.
  #[instrument(skip(self), fields(%actor, %workspace_id, locale = ?locale))]
  pub async fn list_templates(
    &self,
    actor: Uuid,
    workspace_id: Uuid,
    locale: Option<&str>,
  ) -> Result<Vec<PresentationTemplateDescriptor>, PresentationServiceError> {
    self
      .permission_service
      .assert_template_catalog_read(actor, workspace_id)
      .await?;

    if !self.runtime.is_template_registry_enabled().await {
      return Ok(Vec::new());
    }
    let Some(registry) = self.template_registry.as_ref() else {
      return Ok(Vec::new());
    };

    let policies = registry.store().list_policies_for_workspace(workspace_id).await?;
    let requested_locale = locale
      .map(|s| s.trim().replace('_', "-").to_ascii_lowercase())
      .filter(|s| !s.is_empty())
      .unwrap_or_else(|| "en".to_string());
    let base_locale = requested_locale.split('-').next().unwrap_or("en").to_string();

    let effective_palette = self.runtime.load_effective_palette(workspace_id).await;
    let (_, embedded_fonts) = self.runtime.load_approved_fonts(workspace_id, &BTreeSet::new()).await;
    let font_blobs: Vec<Vec<u8>> = embedded_fonts.into_iter().map(|f| (*f.data).clone()).collect();
    let zip_limits = self.zip_limits;

    let mut descriptors = Vec::new();
    for policy in policies.into_iter().filter(|p| p.is_enabled) {
      let Some(entry) = registry.store().get_catalog_entry(policy.template_id).await? else {
        continue;
      };
      if entry.status != TemplateStatus::Active {
        continue;
      }
      let revision = match policy.selection_mode {
        SelectionMode::Published => registry.store().get_latest_published_revision(entry.id).await?,
        SelectionMode::PinnedRevision => match policy.selected_revision_id {
          Some(rev_id) => registry.store().get_revision(rev_id).await?,
          None => None,
        },
      };
      let Some(revision) = revision else {
        continue;
      };
      if !matches!(revision.state, RevisionState::Published | RevisionState::Deprecated) {
        continue;
      }
      let Some(manifest_json) = revision.manifest.as_ref() else {
        continue;
      };
      let Ok(manifest) = serde_json::from_value::<Manifest>(manifest_json.clone()) else {
        continue;
      };
      if manifest.kind.as_deref() != Some("presentation") {
        continue;
      }
      let Some(pres_meta) = manifest.presentation.as_ref() else {
        continue;
      };

      let pick_localized = |map: &BTreeMap<String, String>| -> Option<String> {
        for candidate in [&requested_locale, &base_locale] {
          if let Some((_, val)) = map
            .iter()
            .find(|(k, _)| k.replace('_', "-").eq_ignore_ascii_case(candidate))
          {
            return Some(val.clone());
          }
        }
        None
      };

      let title = pick_localized(&manifest.localized_titles).unwrap_or_else(|| manifest.title.clone());
      let description = pick_localized(&manifest.localized_descriptions).or_else(|| manifest.description.clone());
      let is_adaptive = manifest_is_theme_adaptive(&manifest);

      // Load layouts & safe-zone slots from the persisted template bundle when available.
      let (aspect_ratio, slide_size, theme, layouts, default_transition) = if let Some(blob_key) =
        revision.bundle_blob_id.as_deref()
        && let Ok(bundle_bytes) = self.runtime.read_template_bundle_blob(blob_key).await
      {
        let slug = entry.slug.clone();
        let rev_id = revision.id;
        let palette_clone = effective_palette.clone();
        let fonts_clone = font_blobs.clone();
        match tokio::task::spawn_blocking(move || {
          load_presentation_template(
            Some(rev_id),
            &slug,
            &bundle_bytes,
            &palette_clone,
            &fonts_clone,
            zip_limits,
          )
        })
        .await
        {
          Ok(Ok(loaded)) => (
            loaded.aspect_ratio.clone(),
            loaded.slide_size.clone(),
            loaded.theme.clone(),
            loaded.layout_infos(),
            loaded.default_transition.clone(),
          ),
          Ok(Err(err)) => {
            warn!(template_slug = %entry.slug, error = %err, "failed to inspect presentation template bundle layouts");
            let theme = if is_adaptive {
              project_theme_descriptor(&entry.slug, &effective_palette)
            } else {
              pres_meta.theme.clone()
            };
            (
              yjs::edgeless_mutation::normalize_aspect_ratio_strict(
                Some(&pres_meta.aspect_ratio),
                Some((pres_meta.slide_size.width, pres_meta.slide_size.height)),
              ),
              pres_meta.slide_size.clone(),
              theme,
              Vec::new(),
              pres_meta.default_transition.clone(),
            )
          }
          Err(_) => continue,
        }
      } else {
        let theme = if is_adaptive {
          project_theme_descriptor(&entry.slug, &effective_palette)
        } else {
          pres_meta.theme.clone()
        };
        (
          yjs::edgeless_mutation::normalize_aspect_ratio_strict(
            Some(&pres_meta.aspect_ratio),
            Some((pres_meta.slide_size.width, pres_meta.slide_size.height)),
          ),
          pres_meta.slide_size.clone(),
          theme,
          Vec::new(),
          pres_meta.default_transition.clone(),
        )
      };

      descriptors.push(PresentationTemplateDescriptor {
        template_id: entry.id,
        slug: entry.slug,
        revision_id: revision.id,
        version: manifest.version,
        title,
        description,
        category: manifest.category,
        tags: manifest.tags,
        theme_adaptive: is_adaptive,
        aspect_ratio,
        slide_size,
        theme,
        default_transition,
        layouts,
      });
    }

    descriptors.sort_by(|a, b| a.slug.cmp(&b.slug));
    Ok(descriptors)
  }

  /// Creates a new server-authoritative Edgeless presentation from an authorized template (or
  /// default `myoxus-clean-16x9` / workspace-themed clean 16:9 canvas), persists
  /// `primary_mode = "presentation"`, and publishes the leaf delta BEFORE workspace root delta.
  #[instrument(skip(self, request), fields(%actor, %workspace_id, slide_specs = request.slides.len()))]
  pub async fn create_presentation(
    &self,
    actor: Uuid,
    workspace_id: Uuid,
    request: CreatePresentationRequest,
  ) -> Result<CreatedPresentation, PresentationServiceError> {
    self
      .permission_service
      .assert(
        &WorkspaceResource {
          user_id: actor,
          workspace_id,
        },
        WorkspaceAction::CreateDoc,
      )
      .await?;

    let title = request.title.trim().to_string();
    if title.is_empty() || title.chars().count() > 255 {
      return Err(PresentationServiceError::InvalidInput(
        "title must contain 1 to 255 characters".into(),
      ));
    }
    if request.slides.len() > MAX_MATERIALIZED_SLIDES {
      return Err(PresentationServiceError::InvalidInput(format!(
        "slides count exceeds maximum of {MAX_MATERIALIZED_SLIDES}"
      )));
    }

    // Verify all user-supplied image blob references before materializing.
    let mut referenced_images = BTreeSet::new();
    for slide in &request.slides {
      if let Some(media) = &slide.media {
        referenced_images.insert(media.blob_key.clone());
      }
      for elem in &slide.elements {
        if let EdgelessSlideElementInput::Image(img) = elem {
          referenced_images.insert(img.source_id.clone());
        }
      }
    }
    if !referenced_images.is_empty() {
      self
        .verify_workspace_image_blobs(actor, workspace_id, &referenced_images)
        .await?;
    }

    let explicit_template = request
      .template_id
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .is_some()
      || request
        .template_revision_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some();

    let resolved_template = if explicit_template {
      let loaded = self
        .load_authorized_template(
          actor,
          workspace_id,
          request.template_id.as_deref(),
          request.template_revision_id.as_deref(),
        )
        .await?;
      Some(loaded)
    } else if !request.custom_canvas
      && request.aspect_ratio.is_none()
      && request.slide_width.is_none()
      && request.slide_height.is_none()
    {
      // Default to enabled `myoxus-clean-16x9` if available & authorized for the workspace.
      self
        .load_authorized_template(actor, workspace_id, Some(DEFAULT_STARTER_TEMPLATE_SLUG), None)
        .await
        .ok()
    } else {
      None
    };

    let materialized = if let Some(loaded_template) = resolved_template {
      let slides = request.slides;
      let title_clone = title.clone();
      tokio::task::spawn_blocking(move || {
        materialize_deck_from_template(&loaded_template, &title_clone, &slides, false)
      })
      .await
      .map_err(|err| PresentationServiceError::Internal(format!("template materializer task failed: {err}")))??
    } else {
      let palette = self.runtime.load_effective_palette(workspace_id).await;
      let default_theme = request.theme.unwrap_or_else(|| PresentationDeckTheme {
        primary_color: Some(rgba_to_hex(palette.light.accent_primary)),
        accent_color: Some(rgba_to_hex(palette.light.accent_primary)),
        background_color: Some(rgba_to_hex(palette.light.paper)),
        text_color: Some(rgba_to_hex(palette.light.ink)),
        heading_font: Some(palette.heading_font.clone()),
        body_font: Some(palette.body_font.clone()),
      });
      let custom_spec = CustomDeckSpec {
        title: title.clone(),
        aspect_ratio: request.aspect_ratio,
        slide_width: request.slide_width,
        slide_height: request.slide_height,
        background: request.background,
        theme: Some(default_theme),
        default_transition: request.default_transition,
        slides: request.slides,
      };
      tokio::task::spawn_blocking(move || materialize_custom_deck(&custom_spec, false))
        .await
        .map_err(|err| PresentationServiceError::Internal(format!("custom deck materializer task failed: {err}")))??
    };

    if materialized.snapshot.len() > self.doc_service.snapshot_ingress_max_bytes() {
      return Err(PresentationServiceError::TooLarge(
        "materialized presentation snapshot exceeds workspace ingress limit".into(),
      ));
    }

    let revision = canonical_yjs_revision(&materialized.snapshot)
      .map_err(|err| PresentationServiceError::Internal(format!("failed to hash presentation revision: {err}")))?;

    self
      .materialize_template_assets(workspace_id, &materialized.assets)
      .await?;

    let (doc, sync_updates) = self
      .doc_service
      .create_page_from_snapshot_with_sync_updates(
        workspace_id,
        actor,
        Some(materialized.title.clone()),
        materialized.snapshot,
      )
      .await?;

    if let Some(metadata_service) = self.metadata_service.as_ref() {
      let patch = DocumentMetadataPatch {
        primary_mode: Some(Some("presentation".to_string())),
        ..Default::default()
      };
      metadata_service
        .set_metadata(doc.id, actor, patch)
        .await
        .map_err(|err| {
          PresentationServiceError::Internal(format!("failed to persist presentation primary_mode: {err}"))
        })?;
    }

    // LRN-20260430-PDF-V2-PERMISSION-FIRST: ALWAYS publish leaf update BEFORE workspace root delta!
    self
      .runtime
      .publish_live_doc_update(workspace_id, &doc.external_id, &sync_updates.document, actor)
      .await;
    self
      .runtime
      .publish_live_doc_update(
        workspace_id,
        &workspace_id.to_string(),
        &sync_updates.workspace_root,
        actor,
      )
      .await;

    Ok(CreatedPresentation {
      doc_id: doc.id,
      external_id: doc.external_id,
      title: materialized.title,
      revision,
      slide_count: materialized.slide_count,
      frame_ids: materialized.frame_ids,
      deck_meta: materialized.deck_meta,
      primary_mode: "presentation".to_string(),
    })
  }

  /// Reads deck metadata, canonical revision, and paginated slide outlines.
  #[instrument(skip(self), fields(%actor, %workspace_id, %doc_id, offset, limit))]
  pub async fn get_deck(
    &self,
    actor: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    offset: usize,
    limit: Option<usize>,
  ) -> Result<PresentationDeckSummary, PresentationServiceError> {
    self
      .permission_service
      .assert(
        &DocResource {
          user_id: actor,
          workspace_id,
          doc_id,
        },
        DocAction::Read,
      )
      .await?;

    let doc_meta = self
      .doc_service
      .get_doc_metadata(doc_id)
      .await?
      .filter(|d| d.workspace_id == Some(workspace_id))
      .ok_or_else(|| PresentationServiceError::NotFound("presentation".into()))?;

    let state = self
      .doc_service
      .load
      .load_full_doc_with_revision_bounded(workspace_id, doc_id, self.doc_service.snapshot_ingress_max_bytes())
      .await?;
    let revision = canonical_yjs_revision(&state.payload)
      .map_err(|err| PresentationServiceError::Internal(format!("invalid Yjs state: {err}")))?;
    let deck = read_edgeless_deck(&state.payload).map_err(|err| {
      PresentationServiceError::InvalidInput(format!("document is not a readable Edgeless deck: {err}"))
    })?;

    let effective_limit = limit.unwrap_or(DEFAULT_DECK_GET_LIMIT).clamp(1, MAX_DECK_GET_LIMIT);
    let total_slides = deck.frames.len();
    let visible_slides = deck.frames.iter().filter(|f| !f.hidden).count();

    let mut visible_numbers: Vec<Option<usize>> = Vec::with_capacity(total_slides);
    let mut vis = 0_usize;
    for frame in &deck.frames {
      if frame.hidden {
        visible_numbers.push(None);
      } else {
        vis += 1;
        visible_numbers.push(Some(vis));
      }
    }

    let slides = deck
      .frames
      .iter()
      .enumerate()
      .skip(offset)
      .take(effective_limit)
      .map(|(idx, frame)| {
        let master_layer_count = frame.elements.iter().filter(|e| e.deck_role().is_some()).count();
        let user_element_count = frame.elements.len().saturating_sub(master_layer_count);
        let notes_preview = frame.notes.as_deref().map(|n| truncate_chars(n.trim(), 200));
        PresentationSlideOutline {
          slide_number: idx + 1,
          visible_slide_number: visible_numbers[idx],
          frame_id: frame.id.clone(),
          title: frame.title.clone(),
          slide_layout: frame.slide_layout.clone(),
          hidden: frame.hidden,
          has_notes: frame.notes.as_deref().is_some_and(|n| !n.trim().is_empty()),
          notes_preview,
          transition: frame.transition.clone(),
          background: frame.background.clone(),
          bound: frame.bound,
          element_count: frame.elements.len(),
          user_element_count,
          master_layer_count,
          morph_key: frame.morph_key.clone(),
        }
      })
      .collect::<Vec<_>>();

    let has_more = offset.saturating_add(slides.len()) < total_slides;
    let resolved_title = if !deck.page_title.trim().is_empty() {
      deck.page_title
    } else if !doc_meta.title.trim().is_empty() {
      doc_meta.title
    } else {
      "Untitled Presentation".to_string()
    };

    Ok(PresentationDeckSummary {
      external_id: doc_meta.external_id,
      title: resolved_title,
      revision,
      deck_meta: deck.presentation_deck_meta,
      total_slides,
      visible_slides,
      offset,
      limit: effective_limit,
      has_more,
      unframed_element_count: deck.unframed_elements.len(),
      slides,
    })
  }

  /// Reads full element/text/note/bound details for 1–10 selected slides.
  #[instrument(skip(self, selector), fields(%actor, %workspace_id, %doc_id))]
  pub async fn get_slides(
    &self,
    actor: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    selector: SlideSelectionRequest,
  ) -> Result<PresentationSlidesDetail, PresentationServiceError> {
    self
      .permission_service
      .assert(
        &DocResource {
          user_id: actor,
          workspace_id,
          doc_id,
        },
        DocAction::Read,
      )
      .await?;

    let doc_meta = self
      .doc_service
      .get_doc_metadata(doc_id)
      .await?
      .filter(|d| d.workspace_id == Some(workspace_id))
      .ok_or_else(|| PresentationServiceError::NotFound("presentation".into()))?;

    let state = self
      .doc_service
      .load
      .load_full_doc_with_revision_bounded(workspace_id, doc_id, self.doc_service.snapshot_ingress_max_bytes())
      .await?;
    let revision = canonical_yjs_revision(&state.payload)
      .map_err(|err| PresentationServiceError::Internal(format!("invalid Yjs state: {err}")))?;
    let deck = read_edgeless_deck(&state.payload).map_err(|err| {
      PresentationServiceError::InvalidInput(format!("document is not a readable Edgeless deck: {err}"))
    })?;

    let indices = resolve_selected_slide_indices(&deck, &selector, MAX_SLIDE_GET_SELECTION)?;
    let visible_numbers = compute_visible_slide_numbers(&deck.frames);

    let slides = indices
      .into_iter()
      .map(|idx| build_slide_detail(&deck.frames[idx], idx + 1, visible_numbers[idx]))
      .collect();

    let resolved_title = if !deck.page_title.trim().is_empty() {
      deck.page_title
    } else if !doc_meta.title.trim().is_empty() {
      doc_meta.title
    } else {
      "Untitled Presentation".to_string()
    };

    Ok(PresentationSlidesDetail {
      external_id: doc_meta.external_id,
      title: resolved_title,
      revision,
      total_slides: deck.frames.len(),
      slides,
    })
  }

  /// Applies 1–32 atomic in-place Edgeless CRDT mutations (including lossless template switches)
  /// with optimistic revision verification and live WebSocket broadcast.
  #[instrument(skip(self, ops), fields(%actor, %workspace_id, %doc_id, op_count = ops.len(), has_expected_rev = expected_revision.is_some()))]
  pub async fn patch_presentation(
    &self,
    actor: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    expected_revision: Option<String>,
    ops: Vec<PresentationPatchOp>,
  ) -> Result<PatchedPresentation, PresentationServiceError> {
    self
      .permission_service
      .assert(
        &DocResource {
          user_id: actor,
          workspace_id,
          doc_id,
        },
        DocAction::Update,
      )
      .await?;

    if ops.is_empty() {
      return Err(PresentationServiceError::InvalidInput(
        "operations must contain at least 1 operation".into(),
      ));
    }
    if ops.len() > MAX_EDGELESS_MUTATION_OPS {
      return Err(PresentationServiceError::InvalidInput(format!(
        "operations count {} exceeds maximum of {MAX_EDGELESS_MUTATION_OPS}",
        ops.len()
      )));
    }

    // Verify all newly referenced workspace image blobs up front.
    let mut referenced_images = BTreeSet::new();
    for op in &ops {
      match op {
        PresentationPatchOp::AddSlide { elements, .. } => {
          for el in elements {
            if let EdgelessSlideElementInput::Image(img) = el {
              referenced_images.insert(img.source_id.clone());
            }
          }
        }
        PresentationPatchOp::AddElement { element, .. } => {
          if let EdgelessSlideElementInput::Image(img) = element.as_ref() {
            referenced_images.insert(img.source_id.clone());
          }
        }
        PresentationPatchOp::UpdateElement { patch, .. } => {
          if let Some(src) = &patch.source_id {
            referenced_images.insert(src.clone());
          }
        }
        _ => {}
      }
    }
    if !referenced_images.is_empty() {
      self
        .verify_workspace_image_blobs(actor, workspace_id, &referenced_images)
        .await?;
    }

    let doc_meta = self
      .doc_service
      .get_doc_metadata(doc_id)
      .await?
      .filter(|d| d.workspace_id == Some(workspace_id))
      .ok_or_else(|| PresentationServiceError::NotFound("presentation".into()))?;

    let state = self
      .doc_service
      .load
      .load_full_doc_with_revision_bounded(workspace_id, doc_id, self.doc_service.snapshot_ingress_max_bytes())
      .await?;
    let current_revision = canonical_yjs_revision(&state.payload)
      .map_err(|err| PresentationServiceError::Internal(format!("invalid Yjs state: {err}")))?;

    if let Some(expected) = expected_revision.as_deref().map(str::trim).filter(|s| !s.is_empty())
      && expected != current_revision
    {
      return Err(PresentationServiceError::RevisionConflict {
        expected: expected.to_string(),
        current: current_revision,
      });
    }

    // Resolve any `ApplyTemplate` operations up front with live workspace template authorization.
    let mut resolved_templates: BTreeMap<usize, LoadedPresentationTemplate> = BTreeMap::new();
    let mut template_assets_to_materialize: Vec<MaterializedTemplateAsset> = Vec::new();
    for (idx, op) in ops.iter().enumerate() {
      if let PresentationPatchOp::ApplyTemplate {
        template_id,
        template_revision_id,
        ..
      } = op
      {
        let loaded = self
          .load_authorized_template(
            actor,
            workspace_id,
            template_id.as_deref(),
            template_revision_id.as_deref(),
          )
          .await?;
        template_assets_to_materialize.extend(loaded.assets.clone());
        resolved_templates.insert(idx, loaded);
      }
    }

    let base_payload = state.payload;
    let output =
      tokio::task::spawn_blocking(move || execute_patch_ops_on_snapshot(&base_payload, ops, resolved_templates))
        .await
        .map_err(|err| PresentationServiceError::Internal(format!("presentation patch task failed: {err}")))??;

    if !template_assets_to_materialize.is_empty() {
      self
        .materialize_template_assets(workspace_id, &template_assets_to_materialize)
        .await?;
    }

    let (merged_after, delta) = output;
    let outcome = self
      .doc_service
      .push_revision_checked_update(workspace_id, doc_id, &current_revision, delta.update.clone())
      .await?;

    let sequence = match outcome {
      DocRevisionCheckedUpdateOutcome::Appended { sequence } => sequence,
      DocRevisionCheckedUpdateOutcome::Stale {
        current_revision: actual,
      } => {
        return Err(PresentationServiceError::RevisionConflict {
          expected: current_revision,
          current: actual,
        });
      }
    };

    let new_revision = canonical_yjs_revision(&merged_after)
      .map_err(|err| PresentationServiceError::Internal(format!("failed to hash updated revision: {err}")))?;

    self
      .runtime
      .publish_live_doc_update(workspace_id, &doc_meta.external_id, &delta.update, actor)
      .await;

    Ok(PatchedPresentation {
      doc_id,
      external_id: doc_meta.external_id,
      previous_revision: current_revision,
      revision: new_revision,
      sequence,
      slide_count: delta.slide_count,
      receipts: delta.receipts,
      created_frame_ids: delta.created_frame_ids,
      updated_frame_ids: delta.updated_frame_ids,
      deleted_frame_ids: delta.deleted_frame_ids,
      created_element_ids: delta.created_element_ids,
      updated_element_ids: delta.updated_element_ids,
      deleted_element_ids: delta.deleted_element_ids,
    })
  }

  /// Renders 1–4 selected slides into bounded WebP images via `deckcraft-render` (`vello_cpu`)
  /// alongside structured layout diagnostics.
  #[instrument(skip(self, selector), fields(%actor, %workspace_id, %doc_id, max_width = ?max_width))]
  pub async fn preview_slides(
    &self,
    actor: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    selector: SlideSelectionRequest,
    max_width: Option<u32>,
  ) -> Result<PresentationPreviewResult, PresentationServiceError> {
    self
      .permission_service
      .assert(
        &DocResource {
          user_id: actor,
          workspace_id,
          doc_id,
        },
        DocAction::Read,
      )
      .await?;

    if let Some(w) = max_width
      && (w == 0 || w > MAX_MCP_PREVIEW_WIDTH)
    {
      return Err(PresentationServiceError::InvalidInput(format!(
        "max_width must be between 1 and {MAX_MCP_PREVIEW_WIDTH}"
      )));
    }

    let _permit = try_acquire_mcp_preview_permit()
      .ok_or_else(|| PresentationServiceError::Busy("presentation preview renderer is busy; retry shortly".into()))?;

    let doc_meta = self
      .doc_service
      .get_doc_metadata(doc_id)
      .await?
      .filter(|d| d.workspace_id == Some(workspace_id))
      .ok_or_else(|| PresentationServiceError::NotFound("presentation".into()))?;

    let state = self
      .doc_service
      .load
      .load_full_doc_with_revision_bounded(workspace_id, doc_id, self.doc_service.snapshot_ingress_max_bytes())
      .await?;
    let revision = canonical_yjs_revision(&state.payload)
      .map_err(|err| PresentationServiceError::Internal(format!("invalid Yjs state: {err}")))?;
    let deck = read_edgeless_deck(&state.payload).map_err(|err| {
      PresentationServiceError::InvalidInput(format!("document is not a readable Edgeless deck: {err}"))
    })?;

    let selected_indices = resolve_selected_slide_indices(&deck, &selector, MAX_MCP_PREVIEW_SLIDES)?;
    let total_slides = deck.frames.len();
    let title = if !deck.page_title.trim().is_empty() {
      deck.page_title.clone()
    } else if !doc_meta.title.trim().is_empty() {
      doc_meta.title.clone()
    } else {
      "Untitled Presentation".to_string()
    };

    let can_read_blobs = self
      .permission_service
      .can(
        &WorkspaceResource {
          user_id: actor,
          workspace_id,
        },
        WorkspaceAction::BlobsRead,
      )
      .await;
    let blob_keys = collect_referenced_blob_keys(&deck);
    let blobs = resolve_export_blobs(workspace_id, &blob_keys, &self.blob_service, can_read_blobs)
      .await
      .map_err(map_export_error)?;

    let referenced_fonts = collect_referenced_font_families(&deck);
    let (fonts, embedded_fonts) = self.runtime.load_approved_fonts(workspace_id, &referenced_fonts).await;
    let approved_font_bytes: Vec<Vec<u8>> = embedded_fonts.into_iter().map(|f| (*f.data).clone()).collect();

    let bound_template_id = deck
      .presentation_deck_meta
      .as_ref()
      .and_then(|m| m.template_id.as_deref());
    let master_potx = self
      .resolve_authorized_master_potx(actor, workspace_id, None, None, bound_template_id)
      .await
      .unwrap_or(None);

    let max_bytes = self.document_export_max_bytes.min(MAX_MCP_PREVIEW_TOTAL_BYTES);
    let zip_limits = self.zip_limits;
    let title_for_render = title.clone();
    let (slides, warnings) = tokio::time::timeout(
      PRESENTATION_CPU_TASK_TIMEOUT,
      tokio::task::spawn_blocking(move || {
        render_edgeless_slides_preview_webp(
          deck,
          title_for_render,
          &selected_indices,
          max_width,
          max_bytes,
          &blobs,
          &fonts,
          &approved_font_bytes,
          master_potx.as_deref(),
          Some(zip_limits),
        )
      }),
    )
    .await
    .map_err(|_| PresentationServiceError::Busy("presentation preview timed out".into()))?
    .map_err(|err| PresentationServiceError::Internal(format!("preview render task failed: {err}")))?
    .map_err(map_raster_error)?;

    Ok(PresentationPreviewResult {
      external_id: doc_meta.external_id,
      title,
      revision,
      total_slides,
      slides,
      warnings,
    })
  }

  /// Imports a workspace attachment PowerPoint blob (`.pptx`/`.potx`/`.ppsx`/`.ppt`/`.pot`/`.pps`)
  /// into a new native Edgeless presentation with `primary_mode = "presentation"` and leaf-before-root
  /// live WebSocket broadcasting.
  #[instrument(skip(self), fields(%actor, %workspace_id, blob_key))]
  pub async fn import_pptx_from_blob(
    &self,
    actor: Uuid,
    workspace_id: Uuid,
    blob_key: &str,
    filename: Option<&str>,
    title_override: Option<&str>,
  ) -> Result<ImportedPresentationResult, PresentationServiceError> {
    let ws_res = WorkspaceResource {
      user_id: actor,
      workspace_id,
    };
    self
      .permission_service
      .assert(&ws_res, WorkspaceAction::CreateDoc)
      .await?;
    self
      .permission_service
      .assert(&ws_res, WorkspaceAction::BlobsRead)
      .await?;

    let parsed_key = BlobKey::parse(blob_key)
      .map_err(|msg| PresentationServiceError::InvalidInput(format!("invalid blob_key: {msg}")))?;
    let blob = self
      .blob_service
      .read_attachment_blob_bounded(workspace_id, &parsed_key, MAX_PPTX_IMPORT_BLOB_BYTES)
      .await
      .map_err(map_attachment_blob_error)?;

    let effective_filename = filename
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .unwrap_or_else(|| parsed_key.as_str().rsplit('/').next().unwrap_or("presentation.pptx"))
      .to_string();
    let title_override_clean = title_override
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(str::to_string);

    let (font_profile, embedded_fonts) = self.runtime.load_approved_fonts(workspace_id, &BTreeSet::new()).await;
    let approved_font_bytes: Vec<Vec<u8>> = embedded_fonts.into_iter().map(|f| (*f.data).clone()).collect();
    let visuals = self.runtime.load_preview_visuals(workspace_id).await;
    let raw_bytes = blob.data.to_vec();

    let mut prepared = tokio::time::timeout(
      PRESENTATION_CPU_TASK_TIMEOUT,
      tokio::task::spawn_blocking(move || {
        prepare_pptx_with_fonts_and_visuals(
          &raw_bytes,
          &effective_filename,
          &font_profile,
          &approved_font_bytes,
          visuals.as_ref(),
        )
      }),
    )
    .await
    .map_err(|_| PresentationServiceError::Busy("PPTX import timed out".into()))?
    .map_err(|err| PresentationServiceError::Internal(format!("PPTX import task failed: {err}")))?
    .map_err(map_import_error)?;

    if let Some(custom_title) = title_override_clean {
      prepared.set_title(custom_title);
    }

    let revision = canonical_yjs_revision(prepared.snapshot())
      .map_err(|err| PresentationServiceError::Internal(format!("failed to hash imported presentation: {err}")))?;

    let imported = publish_pptx(
      prepared,
      workspace_id,
      actor,
      &self.blob_service,
      &self.doc_service,
      self.metadata_service.as_ref(),
      None,
    )
    .await
    .map_err(map_import_error)?;

    // LRN-20260430-PDF-V2-PERMISSION-FIRST: publish leaf delta BEFORE workspace root delta!
    self
      .runtime
      .publish_live_doc_update(
        workspace_id,
        &imported.doc.external_id,
        &imported.sync_updates.document,
        actor,
      )
      .await;
    self
      .runtime
      .publish_live_doc_update(
        workspace_id,
        &workspace_id.to_string(),
        &imported.sync_updates.workspace_root,
        actor,
      )
      .await;

    let best_effort = !imported.warnings.is_empty();
    let imported_title = if imported.doc.title.trim().is_empty() {
      "Imported Presentation".to_string()
    } else {
      imported.doc.title
    };
    Ok(ImportedPresentationResult {
      doc_id: imported.doc.id,
      external_id: imported.doc.external_id,
      title: imported_title,
      revision,
      slide_count: imported.slide_count,
      warnings: imported.warnings,
      best_effort,
    })
  }

  /// Exports a presentation document to `.pptx` using its bound or explicitly requested authorized
  /// template master and approved server fonts, returning authenticated download metadata and
  /// optional bounded inline Base64 (`<= 2 MiB`).
  #[instrument(skip(self), fields(%actor, %workspace_id, %doc_id, inline_base64))]
  pub async fn export_pptx(
    &self,
    actor: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    template_id: Option<&str>,
    template_revision_id: Option<&str>,
    inline_base64: bool,
  ) -> Result<ExportedPresentationResult, PresentationServiceError> {
    self
      .permission_service
      .assert(
        &DocResource {
          user_id: actor,
          workspace_id,
          doc_id,
        },
        DocAction::Read,
      )
      .await?;

    let doc_meta = self
      .doc_service
      .get_doc_metadata(doc_id)
      .await?
      .filter(|d| d.workspace_id == Some(workspace_id))
      .ok_or_else(|| PresentationServiceError::NotFound("presentation".into()))?;

    let captured = capture_export_source(&self.doc_service, workspace_id, &doc_meta)
      .await
      .map_err(map_export_error)?;
    let referenced_fonts = collect_referenced_font_families(&captured.deck);
    let (fonts, embedded_fonts) = self.runtime.load_approved_fonts(workspace_id, &referenced_fonts).await;

    let can_read_blobs = self
      .permission_service
      .can(
        &WorkspaceResource {
          user_id: actor,
          workspace_id,
        },
        WorkspaceAction::BlobsRead,
      )
      .await;
    let blob_keys = collect_referenced_blob_keys(&captured.deck);
    let blobs = resolve_export_blobs(workspace_id, &blob_keys, &self.blob_service, can_read_blobs)
      .await
      .map_err(map_export_error)?;

    let bound_template_id = captured
      .deck
      .presentation_deck_meta
      .as_ref()
      .and_then(|m| m.template_id.as_deref());
    let master_potx = self
      .resolve_authorized_master_potx(
        actor,
        workspace_id,
        template_id,
        template_revision_id,
        bound_template_id,
      )
      .await?;

    let zip_limits = self.zip_limits;
    let exported = tokio::time::timeout(
      PRESENTATION_CPU_TASK_TIMEOUT,
      tokio::task::spawn_blocking(move || {
        encode_export_with_fonts_and_limits(
          &captured,
          &blobs,
          &fonts,
          &embedded_fonts,
          master_potx.as_deref(),
          Some(zip_limits),
        )
      }),
    )
    .await
    .map_err(|_| PresentationServiceError::Busy("PPTX export timed out".into()))?
    .map_err(|err| PresentationServiceError::Internal(format!("PPTX export task failed: {err}")))?
    .map_err(map_export_error)?;

    if exported.bytes.len() > self.document_export_max_bytes {
      return Err(PresentationServiceError::TooLarge(format!(
        "exported PPTX ({} bytes) exceeds document export limit ({} bytes)",
        exported.bytes.len(),
        self.document_export_max_bytes
      )));
    }

    let size_bytes = exported.bytes.len();
    let sha256 = hex::encode(Sha256::digest(&exported.bytes));
    let filename = sanitize_pptx_filename(&exported.title);
    let download_path = format!(
      "/api/workspaces/{workspace_id}/docs/{}/export/pptx",
      doc_meta.external_id
    );

    let (data_base64, inline_base64_omitted) = if inline_base64 {
      if size_bytes <= MAX_INLINE_PPTX_BASE64_BYTES {
        (Some(BASE64.encode(&exported.bytes)), false)
      } else {
        (None, true)
      }
    } else {
      (None, false)
    };

    Ok(ExportedPresentationResult {
      external_id: doc_meta.external_id,
      filename,
      mime_type: PPTX_MIME_TYPE.to_string(),
      size_bytes,
      sha256,
      warnings: exported.warnings,
      download_path,
      data_base64,
      inline_base64_omitted,
    })
  }

  async fn verify_workspace_image_blobs(
    &self,
    actor: Uuid,
    workspace_id: Uuid,
    keys: &BTreeSet<String>,
  ) -> Result<(), PresentationServiceError> {
    self
      .permission_service
      .assert(
        &WorkspaceResource {
          user_id: actor,
          workspace_id,
        },
        WorkspaceAction::BlobsRead,
      )
      .await?;

    for key in keys {
      let trimmed = key.trim();
      if trimmed.is_empty() {
        return Err(PresentationServiceError::InvalidInput(
          "image blob key must not be empty".into(),
        ));
      }
      let meta = self
        .blob_service
        .get_blob_metadata(workspace_id, trimmed)
        .await?
        .ok_or_else(|| PresentationServiceError::NotFound(format!("image blob '{trimmed}'")))?;
      if meta.status != BlobStatus::Completed {
        return Err(PresentationServiceError::InvalidInput(format!(
          "image blob '{trimmed}' is not completed"
        )));
      }
      if !meta.mime.to_ascii_lowercase().starts_with("image/") {
        return Err(PresentationServiceError::InvalidInput(format!(
          "blob '{trimmed}' is not an image (mime={})",
          meta.mime
        )));
      }
    }
    Ok(())
  }

  async fn materialize_template_assets(
    &self,
    workspace_id: Uuid,
    assets: &[MaterializedTemplateAsset],
  ) -> Result<(), PresentationServiceError> {
    for asset in assets {
      if let Some(existing) = self.blob_service.get_blob_metadata(workspace_id, &asset.key).await? {
        if existing.status == BlobStatus::Completed
          && existing.size == asset.bytes.len() as u64
          && existing.checksum.as_deref() == Some(asset.sha256.as_str())
        {
          continue;
        }
        return Err(PresentationServiceError::InvalidInput(format!(
          "template asset '{}' conflicts with an existing workspace blob",
          asset.key
        )));
      }
      self
        .blob_service
        .upload_single_part_blob(
          workspace_id,
          &asset.key,
          Bytes::from(asset.bytes.clone()),
          &asset.mime,
          Some(asset.mime.clone()),
          Some(&asset.sha256),
        )
        .await?;
    }
    Ok(())
  }

  async fn resolve_authorized_template_entry(
    &self,
    actor: Uuid,
    workspace_id: Uuid,
    template_id: Option<&str>,
    template_revision_id: Option<&str>,
  ) -> Result<(TemplateCatalogEntry, TemplateRevision), PresentationServiceError> {
    self
      .permission_service
      .assert_template_catalog_read(actor, workspace_id)
      .await?;

    if !self.runtime.is_template_registry_enabled().await {
      return Err(PresentationServiceError::Unavailable(
        "template registry is not enabled".into(),
      ));
    }
    let registry = self
      .template_registry
      .as_ref()
      .ok_or_else(|| PresentationServiceError::Unavailable("template registry service is not configured".into()))?;

    let selector = template_id.map(str::trim).filter(|s| !s.is_empty());
    let rev_raw = template_revision_id.map(str::trim).filter(|s| !s.is_empty());
    if selector.is_none() && rev_raw.is_none() {
      return Err(PresentationServiceError::InvalidInput(
        "template_id or template_revision_id is required".into(),
      ));
    }

    let policies = registry.store().list_policies_for_workspace(workspace_id).await?;
    let (entry, revision) = if let Some(rev_str) = rev_raw {
      let rev_id = Uuid::parse_str(rev_str)
        .map_err(|_| PresentationServiceError::InvalidInput("template_revision_id must be a valid UUID".into()))?;
      let revision = registry
        .store()
        .get_revision(rev_id)
        .await?
        .ok_or_else(|| PresentationServiceError::NotFound("presentation template revision".into()))?;
      if !matches!(revision.state, RevisionState::Published | RevisionState::Deprecated) {
        return Err(PresentationServiceError::NotFound(
          "presentation template revision".into(),
        ));
      }
      let entry = registry
        .store()
        .get_catalog_entry(revision.template_id)
        .await?
        .ok_or_else(|| PresentationServiceError::NotFound("presentation template".into()))?;
      if entry.status != TemplateStatus::Active {
        return Err(PresentationServiceError::NotFound("presentation template".into()));
      }
      if let Some(sel) = selector
        && sel != entry.slug
        && Uuid::parse_str(sel).ok() != Some(entry.id)
      {
        return Err(PresentationServiceError::InvalidInput(
          "template_revision_id does not belong to template_id".into(),
        ));
      }
      let policy = policies
        .iter()
        .find(|p| p.is_enabled && p.template_id == entry.id)
        .ok_or(PresentationServiceError::Forbidden)?;
      match policy.selection_mode {
        SelectionMode::Published if revision.state != RevisionState::Published => {
          return Err(PresentationServiceError::Forbidden);
        }
        SelectionMode::PinnedRevision if policy.selected_revision_id != Some(revision.id) => {
          return Err(PresentationServiceError::Forbidden);
        }
        _ => {}
      }
      (entry, revision)
    } else {
      let sel = selector.expect("checked non-empty above");
      let entry = if let Ok(id) = Uuid::parse_str(sel) {
        registry.store().get_catalog_entry(id).await?
      } else {
        registry.store().get_catalog_entry_by_slug(sel).await?
      }
      .ok_or_else(|| PresentationServiceError::NotFound(format!("presentation template '{sel}'")))?;
      if entry.status != TemplateStatus::Active {
        return Err(PresentationServiceError::NotFound(format!(
          "presentation template '{sel}'"
        )));
      }
      let policy = policies
        .iter()
        .find(|p| p.is_enabled && p.template_id == entry.id)
        .ok_or(PresentationServiceError::Forbidden)?;
      let revision = match policy.selection_mode {
        SelectionMode::Published => registry.store().get_latest_published_revision(entry.id).await?,
        SelectionMode::PinnedRevision => match policy.selected_revision_id {
          Some(rev_id) => registry.store().get_revision(rev_id).await?,
          None => None,
        },
      }
      .ok_or_else(|| PresentationServiceError::NotFound("presentation template revision".into()))?;
      let allowed = match policy.selection_mode {
        SelectionMode::Published => revision.state == RevisionState::Published,
        SelectionMode::PinnedRevision => matches!(revision.state, RevisionState::Published | RevisionState::Deprecated),
      };
      if !allowed {
        return Err(PresentationServiceError::Forbidden);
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
      return Err(PresentationServiceError::InvalidInput(
        "selected template is not a presentation template".into(),
      ));
    }

    Ok((entry, revision))
  }

  async fn load_authorized_template(
    &self,
    actor: Uuid,
    workspace_id: Uuid,
    template_id: Option<&str>,
    template_revision_id: Option<&str>,
  ) -> Result<LoadedPresentationTemplate, PresentationServiceError> {
    let (entry, revision) = self
      .resolve_authorized_template_entry(actor, workspace_id, template_id, template_revision_id)
      .await?;
    let blob_key = revision
      .bundle_blob_id
      .as_deref()
      .ok_or_else(|| PresentationServiceError::Unavailable("template revision has no bundle blob".into()))?;
    let bundle_bytes = self.runtime.read_template_bundle_blob(blob_key).await?;
    let palette = self.runtime.load_effective_palette(workspace_id).await;
    let (_, embedded_fonts) = self.runtime.load_approved_fonts(workspace_id, &BTreeSet::new()).await;
    let font_blobs: Vec<Vec<u8>> = embedded_fonts.into_iter().map(|f| (*f.data).clone()).collect();
    let zip_limits = self.zip_limits;
    let slug = entry.slug;
    let rev_id = revision.id;

    tokio::task::spawn_blocking(move || {
      load_presentation_template(Some(rev_id), &slug, &bundle_bytes, &palette, &font_blobs, zip_limits)
    })
    .await
    .map_err(|err| PresentationServiceError::Internal(format!("template load task failed: {err}")))?
    .map_err(Into::into)
  }

  async fn resolve_authorized_master_potx(
    &self,
    actor: Uuid,
    workspace_id: Uuid,
    explicit_template_id: Option<&str>,
    explicit_revision_id: Option<&str>,
    bound_template_id: Option<&str>,
  ) -> Result<Option<Vec<u8>>, PresentationServiceError> {
    let explicit = explicit_template_id.map(str::trim).filter(|s| !s.is_empty()).is_some()
      || explicit_revision_id.map(str::trim).filter(|s| !s.is_empty()).is_some();
    let selector = explicit_template_id
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .or_else(|| bound_template_id.map(str::trim).filter(|s| !s.is_empty()));
    let rev_selector = explicit_revision_id.map(str::trim).filter(|s| !s.is_empty());

    if selector.is_none() && rev_selector.is_none() {
      return Ok(None);
    }

    let (entry, revision) = match self
      .resolve_authorized_template_entry(actor, workspace_id, selector, rev_selector)
      .await
    {
      Ok(pair) => pair,
      Err(err) if explicit => return Err(err),
      Err(_) => return Ok(None),
    };

    let Some(blob_key) = revision.bundle_blob_id.as_deref() else {
      return if explicit {
        Err(PresentationServiceError::Unavailable(
          "template revision has no bundle blob".into(),
        ))
      } else {
        Ok(None)
      };
    };

    let bundle_bytes = match self.runtime.read_template_bundle_blob(blob_key).await {
      Ok(b) => b,
      Err(err) if explicit => return Err(err.into()),
      Err(_) => return Ok(None),
    };

    let is_adaptive = crate::pptx::theme_projection::revision_is_theme_adaptive(&revision);
    let zip_limits = self.zip_limits;
    if is_adaptive {
      let palette = self.runtime.load_effective_palette(workspace_id).await;
      let (_, embedded_fonts) = self.runtime.load_approved_fonts(workspace_id, &BTreeSet::new()).await;
      let font_blobs: Vec<Vec<u8>> = embedded_fonts.into_iter().map(|f| (*f.data).clone()).collect();
      let slug = entry.slug;
      let rev_id = revision.id;
      let rethemed = tokio::task::spawn_blocking(move || {
        resolve_or_retheme_bundle_blocking(rev_id, &slug, &bundle_bytes, &palette, &font_blobs, zip_limits)
      })
      .await
      .map_err(|err| PresentationServiceError::Internal(format!("retheme task failed: {err}")))?;
      match rethemed {
        Ok(bundle) => return Ok(Some(bundle.master_potx_bytes.clone())),
        Err(err) if explicit => return Err(err.into()),
        Err(_) => return Ok(None),
      }
    }

    match extract_master_potx_from_bundle(&bundle_bytes, zip_limits) {
      Ok(potx) => Ok(potx),
      Err(err) if explicit => Err(err.into()),
      Err(_) => Ok(None),
    }
  }
}

/// Executes a batch of [`PresentationPatchOp`] atomically against `base_payload`, merging staged
/// `ApplyTemplate` plans into a single incremental Yjs diff relative to `base_payload`.
fn execute_patch_ops_on_snapshot(
  base_payload: &[u8],
  ops: Vec<PresentationPatchOp>,
  mut resolved_templates: BTreeMap<usize, LoadedPresentationTemplate>,
) -> Result<(Vec<u8>, EdgelessMutationOutput), PresentationServiceError> {
  let has_template_switch = !resolved_templates.is_empty();
  if !has_template_switch {
    let mutations: Vec<EdgelessMutation> = ops.into_iter().map(op_into_direct_mutation).collect();
    let out = apply_edgeless_mutations(base_payload, &mutations)?;
    let merged = yjs::merge_updates(vec![base_payload.to_vec(), out.update.clone()])
      .map_err(|err| PresentationServiceError::Internal(format!("failed to merge Yjs diff: {err}")))?;
    return Ok((merged, out));
  }

  // Stage operations sequentially whenever `ApplyTemplate` is present so `plan_apply_template`
  // observes any prior slide additions/deletions, then emit ONE unified diff relative to `base_payload`.
  let base_doc = yrs::Doc::new();
  if !base_payload.is_empty() {
    let u = yrs::Update::decode_v1(base_payload)
      .map_err(|err| PresentationServiceError::InvalidInput(format!("invalid Yjs state: {err}")))?;
    yrs::Transact::transact_mut(&base_doc)
      .apply_update(u)
      .map_err(|err| PresentationServiceError::InvalidInput(format!("failed to apply Yjs state: {err}")))?;
  }
  let base_sv = yrs::ReadTxn::state_vector(&yrs::Transact::transact(&base_doc));

  let mut working_snapshot = base_payload.to_vec();
  let mut all_receipts = Vec::new();
  let mut created_frame_ids = Vec::new();
  let mut updated_frame_ids = Vec::new();
  let mut deleted_frame_ids = Vec::new();
  let mut created_element_ids = Vec::new();
  let mut updated_element_ids = Vec::new();
  let mut deleted_element_ids = Vec::new();
  let mut slide_count = 0_usize;

  for (idx, op) in ops.into_iter().enumerate() {
    let mutation = match op {
      PresentationPatchOp::ApplyTemplate { layout_overrides, .. } => {
        let loaded = resolved_templates.remove(&idx).ok_or_else(|| {
          PresentationServiceError::Internal("missing pre-resolved template for ApplyTemplate op".into())
        })?;
        let current_deck = read_edgeless_deck(&working_snapshot)
          .map_err(|err| PresentationServiceError::InvalidInput(format!("invalid deck snapshot: {err}")))?;
        let spec = plan_apply_template(&current_deck, &loaded, layout_overrides.as_ref());
        EdgelessMutation::ApplyTemplateLayers(spec)
      }
      other => op_into_direct_mutation(other),
    };

    let step_out = apply_edgeless_mutations(&working_snapshot, &[mutation])?;
    working_snapshot = yjs::merge_updates(vec![working_snapshot, step_out.update])
      .map_err(|err| PresentationServiceError::Internal(format!("failed to merge staged diff: {err}")))?;
    slide_count = step_out.slide_count;
    for mut r in step_out.receipts {
      r.op_index = idx;
      all_receipts.push(r);
    }
    created_frame_ids.extend(step_out.created_frame_ids);
    updated_frame_ids.extend(step_out.updated_frame_ids);
    deleted_frame_ids.extend(step_out.deleted_frame_ids);
    created_element_ids.extend(step_out.created_element_ids);
    updated_element_ids.extend(step_out.updated_element_ids);
    deleted_element_ids.extend(step_out.deleted_element_ids);
  }

  let final_doc = yrs::Doc::new();
  let merged_u = yrs::Update::decode_v1(&working_snapshot)
    .map_err(|err| PresentationServiceError::Internal(format!("invalid merged snapshot: {err}")))?;
  yrs::Transact::transact_mut(&final_doc)
    .apply_update(merged_u)
    .map_err(|err| PresentationServiceError::Internal(format!("failed to decode merged snapshot: {err}")))?;
  let unified_diff = yrs::ReadTxn::encode_diff_v1(&yrs::Transact::transact(&final_doc), &base_sv);

  Ok((
    working_snapshot,
    EdgelessMutationOutput {
      update: unified_diff,
      receipts: all_receipts,
      created_frame_ids,
      updated_frame_ids,
      deleted_frame_ids,
      created_element_ids,
      updated_element_ids,
      deleted_element_ids,
      slide_count,
    },
  ))
}

fn op_into_direct_mutation(op: PresentationPatchOp) -> EdgelessMutation {
  match op {
    PresentationPatchOp::UpdateDeckMeta {
      page_title,
      deck_meta,
      merge,
    } => EdgelessMutation::UpdateDeckMeta {
      page_title,
      deck_meta,
      merge,
    },
    PresentationPatchOp::ApplyTemplate { .. } => {
      unreachable!("ApplyTemplate is resolved in execute_patch_ops_on_snapshot")
    }
    PresentationPatchOp::AddSlide {
      id,
      title,
      insert_at,
      bound,
      background,
      notes,
      hidden,
      slide_layout,
      transition,
      morph_key,
      elements,
      reflow_horizontal,
    } => EdgelessMutation::AddSlide {
      id,
      title,
      insert_at,
      bound,
      background: background.unwrap_or_else(|| "#ffffff".to_string()),
      notes,
      hidden,
      slide_layout,
      transition,
      morph_key,
      elements,
      reflow_horizontal,
    },
    PresentationPatchOp::UpdateSlide {
      frame_id,
      title,
      background,
      notes,
      slide_layout,
      transition,
      hidden,
      morph_key,
      bound,
      move_children_with_bound,
    } => EdgelessMutation::UpdateSlide {
      frame_id,
      title,
      background,
      notes,
      slide_layout,
      transition,
      hidden,
      morph_key,
      bound,
      move_children_with_bound,
    },
    PresentationPatchOp::DuplicateSlide {
      source_frame_id,
      insert_at,
      title,
      reflow_horizontal,
    } => EdgelessMutation::DuplicateSlide {
      source_frame_id,
      insert_at,
      title,
      reflow_horizontal,
    },
    PresentationPatchOp::ReorderSlides {
      frame_ids,
      reflow_horizontal,
    } => EdgelessMutation::ReorderSlides {
      frame_ids,
      reflow_horizontal,
    },
    PresentationPatchOp::DeleteSlide { frame_id } => EdgelessMutation::DeleteSlide { frame_id },
    PresentationPatchOp::AddElement {
      frame_id,
      element,
      relative_to_slide,
    } => EdgelessMutation::AddElement {
      frame_id,
      element,
      relative_to_slide,
    },
    PresentationPatchOp::UpdateElement {
      element_id,
      frame_id,
      patch,
    } => EdgelessMutation::UpdateElement {
      element_id,
      frame_id,
      patch,
    },
    PresentationPatchOp::DeleteElement { element_id } => EdgelessMutation::DeleteElement { element_id },
    PresentationPatchOp::GroupElements {
      frame_id,
      element_ids,
      title,
      id,
    } => EdgelessMutation::GroupElements {
      frame_id,
      element_ids,
      title,
      id,
    },
    PresentationPatchOp::UngroupElements { group_id } => EdgelessMutation::UngroupElements { group_id },
  }
}

fn resolve_selected_slide_indices(
  deck: &EdgelessDeckSnapshot,
  selector: &SlideSelectionRequest,
  max_count: usize,
) -> Result<Vec<usize>, PresentationServiceError> {
  if deck.frames.is_empty() {
    return Err(PresentationServiceError::InvalidInput(
      "presentation contains no slides".into(),
    ));
  }
  let mut selected: Vec<usize> = Vec::new();
  if selector.frame_ids.is_empty() && selector.slide_numbers.is_empty() {
    let take = deck.frames.len().min(max_count);
    return Ok((0..take).collect());
  }

  for fid in &selector.frame_ids {
    let pos = deck
      .frames
      .iter()
      .position(|f| f.id == *fid)
      .ok_or_else(|| PresentationServiceError::NotFound(format!("slide frame '{fid}'")))?;
    if !selected.contains(&pos) {
      selected.push(pos);
    }
  }
  for &num in &selector.slide_numbers {
    if num == 0 || num > deck.frames.len() {
      return Err(PresentationServiceError::InvalidInput(format!(
        "slide_number {num} out of range (1..={})",
        deck.frames.len()
      )));
    }
    let pos = num - 1;
    if !selected.contains(&pos) {
      selected.push(pos);
    }
  }
  if selected.is_empty() || selected.len() > max_count {
    return Err(PresentationServiceError::InvalidInput(format!(
      "slide selection must contain 1 to {max_count} slides (got {})",
      selected.len()
    )));
  }
  Ok(selected)
}

fn compute_visible_slide_numbers(frames: &[EdgelessFrameSnapshot]) -> Vec<Option<usize>> {
  let mut out = Vec::with_capacity(frames.len());
  let mut visible = 0_usize;
  for frame in frames {
    if frame.hidden {
      out.push(None);
    } else {
      visible += 1;
      out.push(Some(visible));
    }
  }
  out
}

fn build_slide_detail(
  frame: &EdgelessFrameSnapshot,
  slide_number: usize,
  visible_slide_number: Option<usize>,
) -> PresentationSlideDetail {
  let origin = (frame.bound.x, frame.bound.y);
  let elements = frame
    .elements
    .iter()
    .map(|elem| build_element_detail(elem, origin))
    .collect();
  PresentationSlideDetail {
    slide_number,
    visible_slide_number,
    frame_id: frame.id.clone(),
    title: frame.title.clone(),
    slide_layout: frame.slide_layout.clone(),
    background: frame.background.clone(),
    notes: frame.notes.clone(),
    hidden: frame.hidden,
    transition: frame.transition.clone(),
    morph_key: frame.morph_key.clone(),
    bound: frame.bound,
    elements,
  }
}

fn render_rich_blocks_markdown_preview(blocks: &[EdgelessRichBlock]) -> String {
  let mut lines = Vec::new();
  for block in blocks {
    match block {
      EdgelessRichBlock::Paragraph { kind, segments, .. } => {
        let text: String = segments.iter().map(|s| s.text.as_str()).collect();
        let trimmed = text.trim();
        if trimmed.is_empty() {
          continue;
        }
        let formatted = match kind.as_str() {
          "h1" => format!("# {trimmed}"),
          "h2" => format!("## {trimmed}"),
          "h3" => format!("### {trimmed}"),
          "h4" => format!("#### {trimmed}"),
          "quote" => format!("> {trimmed}"),
          _ => trimmed.to_string(),
        };
        lines.push(formatted);
      }
      EdgelessRichBlock::List {
        kind,
        segments,
        checked,
        children,
        ..
      } => {
        let text: String = segments.iter().map(|s| s.text.as_str()).collect();
        let trimmed = text.trim();
        let prefix = match kind.as_str() {
          "numbered" => "1. ",
          "todo" => {
            if *checked {
              "- [x] "
            } else {
              "- [ ] "
            }
          }
          _ => "- ",
        };
        if !trimmed.is_empty() {
          lines.push(format!("{prefix}{trimmed}"));
        }
        let nested = render_rich_blocks_markdown_preview(children);
        if !nested.is_empty() {
          for sub in nested.lines() {
            lines.push(format!("  {sub}"));
          }
        }
      }
      EdgelessRichBlock::Table(table) => {
        for (r_idx, row) in table.rows.iter().enumerate() {
          let cells: Vec<String> = row
            .iter()
            .map(|c| {
              c.segments
                .iter()
                .map(|s| s.text.as_str())
                .collect::<String>()
                .replace('|', "\\|")
            })
            .collect();
          lines.push(format!("| {} |", cells.join(" | ")));
          if r_idx == 0 {
            let sep = vec!["---"; cells.len().max(1)].join(" | ");
            lines.push(format!("| {sep} |"));
          }
        }
      }
    }
  }
  lines.join("\n")
}

fn build_element_detail(elem: &EdgelessSlideElement, frame_origin: (f64, f64)) -> PresentationElementDetail {
  let world = elem.bound();
  let slide_bound = EdgelessBound::new(
    (world.x - frame_origin.0).round(),
    (world.y - frame_origin.1).round(),
    world.w,
    world.h,
  );
  let (kind, locked_by_self, markdown_preview, properties) = match elem {
    EdgelessSlideElement::EdgelessText(e) => {
      let md = render_rich_blocks_markdown_preview(&e.blocks);
      (
        "edgeless_text",
        e.locked_by_self,
        (!md.is_empty()).then_some(md),
        serde_json::json!({
          "color": e.color,
          "fontFamily": e.font_family,
          "fontStyle": e.font_style,
          "fontWeight": e.font_weight,
          "textAlign": e.text_align,
          "hasMaxWidth": e.has_max_width,
          "scale": e.scale,
          "rotate": e.rotate,
          "blocks": e.blocks,
        }),
      )
    }
    EdgelessSlideElement::Image(e) => (
      "image",
      e.locked_by_self,
      (!e.caption.trim().is_empty()).then(|| e.caption.clone()),
      serde_json::json!({
        "sourceId": e.source_id,
        "caption": e.caption,
        "width": e.width,
        "height": e.height,
        "size": e.size,
        "rotate": e.rotate,
      }),
    ),
    EdgelessSlideElement::Note(e) => {
      let md = render_rich_blocks_markdown_preview(&e.blocks);
      (
        "note",
        e.locked_by_self,
        (!md.is_empty()).then_some(md),
        serde_json::json!({
          "background": e.background,
          "blocks": e.blocks,
        }),
      )
    }
    EdgelessSlideElement::Shape(e) => (
      "shape",
      e.locked_by_self,
      e.text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string),
      serde_json::json!({
        "shapeType": e.shape_type,
        "shapeStyle": e.shape_style,
        "filled": e.filled,
        "fillColor": e.fill_color,
        "strokeColor": e.stroke_color,
        "strokeWidth": e.stroke_width,
        "strokeStyle": e.stroke_style,
        "radius": e.radius,
        "rotate": e.rotate,
        "opacity": e.opacity,
        "text": e.text,
        "color": e.color,
        "fontFamily": e.font_family,
        "fontSize": e.font_size,
        "fontWeight": e.font_weight,
        "fontStyle": e.font_style,
        "textAlign": e.text_align,
        "textVerticalAlign": e.text_vertical_align,
      }),
    ),
    EdgelessSlideElement::SurfaceText(e) => (
      "surface_text",
      e.locked_by_self,
      (!e.text.trim().is_empty()).then(|| e.text.clone()),
      serde_json::json!({
        "text": e.text,
        "color": e.color,
        "fontFamily": e.font_family,
        "fontSize": e.font_size,
        "fontWeight": e.font_weight,
        "fontStyle": e.font_style,
        "textAlign": e.text_align,
        "rotate": e.rotate,
        "hasMaxWidth": e.has_max_width,
      }),
    ),
    EdgelessSlideElement::Connector(e) => (
      "connector",
      e.locked_by_self,
      None,
      serde_json::json!({
        "mode": e.mode,
        "stroke": e.stroke,
        "strokeWidth": e.stroke_width,
        "strokeStyle": e.stroke_style,
        "rough": e.rough,
        "frontEndpointStyle": e.front_endpoint_style,
        "rearEndpointStyle": e.rear_endpoint_style,
        "source": e.source,
        "target": e.target,
      }),
    ),
    EdgelessSlideElement::Group(e) => (
      "group",
      e.locked_by_self,
      (!e.title.trim().is_empty()).then(|| e.title.clone()),
      serde_json::json!({
        "title": e.title,
        "childIds": e.child_ids,
      }),
    ),
    EdgelessSlideElement::Code(e) => {
      let lang = e.language.as_deref().unwrap_or("");
      let md = format!("```{lang}\n{}\n```", e.code);
      (
        "code",
        e.locked_by_self,
        Some(md),
        serde_json::json!({
          "code": e.code,
          "language": e.language,
          "wrap": e.wrap,
          "caption": e.caption,
          "preview": e.preview,
          "lineNumber": e.line_number,
          "rotate": e.rotate,
        }),
      )
    }
    EdgelessSlideElement::Latex(e) => (
      "latex",
      e.locked_by_self,
      (!e.latex.trim().is_empty()).then(|| format!("$$\n{}\n$$", e.latex.trim())),
      serde_json::json!({
        "latex": e.latex,
        "scale": e.scale,
        "rotate": e.rotate,
      }),
    ),
    EdgelessSlideElement::Mermaid(e) => (
      "mermaid",
      e.locked_by_self,
      (!e.source.trim().is_empty()).then(|| format!("```mermaid\n{}\n```", e.source.trim())),
      serde_json::json!({
        "source": e.source,
        "title": e.title,
        "caption": e.caption,
        "diagramType": e.diagram_type,
        "displayMode": e.display_mode,
        "templateId": e.template_id,
      }),
    ),
    EdgelessSlideElement::Bpmn(e) => (
      "bpmn",
      e.locked_by_self,
      // Never leak raw BPMN XML into text/Markdown previews.
      (!e.title.trim().is_empty()).then(|| e.title.clone()),
      serde_json::json!({
        "title": e.title,
        "caption": e.caption,
        "selectedHead": e.selected_head,
        "hasXml": !e.xml.trim().is_empty(),
      }),
    ),
  };

  PresentationElementDetail {
    id: elem.id().to_string(),
    kind,
    index: elem.index().to_string(),
    slide_bound,
    world_bound: world,
    locked_by_self,
    deck_role: elem.deck_role(),
    morph_key: elem.morph_key().map(str::to_string),
    markdown_preview,
    properties,
  }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
  let count = text.chars().count();
  if count <= max_chars {
    return text.to_string();
  }
  let prefix: String = text.chars().take(max_chars.saturating_sub(1)).collect();
  format!("{prefix}…")
}

fn sanitize_pptx_filename(title: &str) -> String {
  let clean: String = title
    .chars()
    .map(|c| {
      if c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.') {
        c
      } else {
        '_'
      }
    })
    .collect::<String>()
    .trim()
    .trim_matches('.')
    .chars()
    .take(120)
    .collect();
  let base = if clean.is_empty() {
    "presentation".to_string()
  } else {
    clean
  };
  if base.to_ascii_lowercase().ends_with(".pptx") {
    base
  } else {
    format!("{base}.pptx")
  }
}

fn map_attachment_blob_error(err: AttachmentBlobError) -> PresentationServiceError {
  match err {
    AttachmentBlobError::DisallowedKey => {
      PresentationServiceError::InvalidInput("blob_key belongs to a restricted internal namespace".into())
    }
    AttachmentBlobError::NotFound => PresentationServiceError::NotFound("attachment blob".into()),
    AttachmentBlobError::Empty => PresentationServiceError::InvalidInput("attachment blob is empty".into()),
    AttachmentBlobError::TooLarge => {
      PresentationServiceError::TooLarge("attachment blob exceeds PowerPoint import size limit".into())
    }
    AttachmentBlobError::Storage(e) => e.into(),
  }
}

fn map_import_error(err: PptxImportError) -> PresentationServiceError {
  match err {
    PptxImportError::Empty => PresentationServiceError::InvalidInput("PowerPoint file contains no slides".into()),
    PptxImportError::Encrypted => {
      PresentationServiceError::InvalidInput("password-protected PowerPoint files are not supported".into())
    }
    PptxImportError::Invalid => {
      PresentationServiceError::InvalidInput("file is not a valid PowerPoint presentation".into())
    }
    PptxImportError::TooLarge => {
      PresentationServiceError::TooLarge("PowerPoint presentation exceeds import limits".into())
    }
    PptxImportError::Conversion => {
      PresentationServiceError::InvalidInput("PowerPoint presentation could not be converted".into())
    }
    PptxImportError::Storage(e) => e.into(),
  }
}

fn map_export_error(err: PptxExportError) -> PresentationServiceError {
  match err {
    PptxExportError::EmptyDeck => {
      PresentationServiceError::InvalidInput("document contains no presentation slides to export".into())
    }
    PptxExportError::TooLarge => PresentationServiceError::TooLarge("presentation exceeds export limits".into()),
    PptxExportError::InvalidMaster => {
      PresentationServiceError::InvalidInput("requested presentation template master is invalid or unavailable".into())
    }
    PptxExportError::Forbidden => PresentationServiceError::Forbidden,
    PptxExportError::Conversion => PresentationServiceError::Internal("failed to encode presentation as PPTX".into()),
    PptxExportError::Storage(e) => e.into(),
  }
}

fn map_raster_error(err: RasterError) -> PresentationServiceError {
  match err {
    RasterError::InvalidDimensions { .. }
    | RasterError::DimensionsExceedCap { .. }
    | RasterError::PixelBudgetExceeded { .. }
    | RasterError::SlideOutOfBounds { .. }
    | RasterError::InvalidSlideSelection { .. } => PresentationServiceError::InvalidInput(err.to_string()),
    RasterError::PayloadTooLarge { .. } => PresentationServiceError::TooLarge(err.to_string()),
    other => PresentationServiceError::Internal(other.to_string()),
  }
}
