// SPDX-License-Identifier: AGPL-3.0-or-later
//! Concrete [`McpPhase5Services`] adapter backed by [`ApiState`].
//!
//! Bridges the authoritative Rust server owners (document ACLs, version diff &
//! lifecycle, trash & permanent delete, standalone attachment pages, Mermaid
//! rendering, curated diagram template bundles, Office Word/ODT/RTF hub,
//! `myoxus-doc-pipeline` blob text extraction, PDF export history/cancel, and
//! Obsidian/selection workspace export bundles) into `myoxus-mcp` without
//! introducing SQLx or infrastructure dependencies into `myoxus-mcp`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read as _, Seek as _, SeekFrom};
use std::sync::Arc;

use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use myoxus_application::audit::{AuditActor, AuditCategory, AuditEvent, AuditTarget};
use myoxus_application::auth::AuthError;
use myoxus_application::doc::{DocSpaceKind, PermanentDeleteMode, PermanentDeleteRequest, PermanentDeleteStatus};
use myoxus_application::document_version::{
  DocumentHistorySaveRequest, DocumentVersionBlockDiffKind, DocumentVersionCreateError, DocumentVersionCreateService,
  DocumentVersionDiffError, DocumentVersionHistoryPort,
  diff::{DocumentComparisonNoticeKind, DocumentTextRunKind},
  diff_snapshots,
};
use myoxus_application::docx::{self, ConversionWarning, ImportError, OfficeExportFormat, OfficeImportFormat};
use myoxus_application::markdown::{AuthorizedMarkdownDocument, MarkdownReferenceLookup};
use myoxus_application::mcp::phase5::{
  AttachmentPageCreateInput, AttachmentPageCreateOutput, BlobExtractTextInput, BlobExtractTextOutput,
  DiagramTemplateBundleOutput, DiagramTemplateDetailOutput, DiagramTemplateEntryOutput, DiagramTemplateGetInput,
  DiagramTemplateListFilter, DiagramTemplateListOutput, DocAccessUpdateInput, DocAccessUpdateOutput,
  DocGrantedUserEntry, DocHistoryCaptureOutput, DocPermanentDeleteOutput, DocPermissionFlags, DocPermissionsOutput,
  DocVersionBlockDiffItem, DocVersionDiffNotice, DocVersionDiffOutput, DocVersionDiffRun, DocVersionTextDiffItem,
  DocVersionUpdateInput, ExtractedTextChunkOutput, MAX_INLINE_PHASE5_BASE64_BYTES, MAX_MERMAID_SVG_BYTES,
  McpPhase5Error, McpPhase5Result, McpPhase5Services, MermaidValidateOutput, OfficeConversionWarning, OfficeExportKind,
  OfficeExportOutput, OfficeImportInput, OfficeImportOutput, PdfExportCancelOutput, PdfExportDeliveryOutput,
  PdfExportHistoryItem, SelectionPageFormat, TrashListOutput, TrashedDatabaseItem, TrashedDocItem,
  WorkspaceBundleFormat, WorkspaceExportBundleInput, WorkspaceExportBundleOutput, doc_default_role_label,
  doc_kind_label, doc_role_label,
};
use myoxus_application::metrics::MetricsCategory;
use myoxus_application::pdf_export::service::{PdfExportCreateRequest, PdfExportService};
use myoxus_application::permission::{AccessController, DocResource, WorkspaceResource};
use myoxus_application::ports::{
  blob::{BlobKey, BlobStatus},
  blob_service::{AttachmentBlobError, BlobService},
};
use myoxus_application::template_registry::bundle::{
  self, DiagramTemplateFormat, DiagramTemplateLocaleOverride, Manifest, TemplateBundleZipLimits, normalize_diagram_type,
};
use myoxus_application::workspace_export::{
  WorkspaceExportError,
  selection::{Selection, SelectionArchive, Source},
};
use myoxus_domain::database::{DatabaseInventoryFilter, DatabaseLifecycleFilter};
use myoxus_domain::entities::{DocKind, DocRole, DocumentVersion, MembershipStatus, WorkspaceRole};
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use myoxus_domain::repositories::{PageRequest, RepositoryError};
use myoxus_pdf_export::mermaid::{MermaidExportRenderer, MermanSvgRenderer};
use sha2::{Digest, Sha256};
use tracing::{instrument, warn};
use uuid::Uuid;

use crate::state::ApiState;

const MAX_OFFICE_BLOB_IMPORT_BYTES: u64 = 100 * 1024 * 1024;
const MAX_TEXT_EXTRACT_BLOB_BYTES: u64 = 25 * 1024 * 1024;

/// `ApiState`-backed implementation of [`McpPhase5Services`].
#[derive(Clone)]
pub(crate) struct ApiPhase5Services {
  state: ApiState,
}

impl ApiPhase5Services {
  pub(crate) fn new(state: ApiState) -> Self {
    Self { state }
  }
}

/// Construct the authoritative [`McpPhase5Services`] adapter for `McpToolState`.
pub(crate) fn build_phase5_services(state: &ApiState) -> Arc<dyn McpPhase5Services> {
  Arc::new(ApiPhase5Services::new(state.clone()))
}

fn map_auth_err(err: AuthError) -> McpPhase5Error {
  match err {
    AuthError::ActionForbidden | AuthError::AuthenticationRequired | AuthError::SignUpForbidden => {
      McpPhase5Error::Forbidden("Permission denied".to_string())
    }
    AuthError::NotFound(what) => McpPhase5Error::NotFound(format!("{what} not found")),
    AuthError::InvalidInput(msg) => McpPhase5Error::InvalidInput(msg),
    AuthError::WorkspaceOverviewRevisionConflict { .. } | AuthError::WorkspaceNameConflict { .. } => {
      McpPhase5Error::Conflict(err.to_string())
    }
    AuthError::DocSyncPayloadTooLarge { .. } | AuthError::UpdateTooLarge { .. } => {
      McpPhase5Error::TooLarge("Document payload exceeds limit".to_string())
    }
    other => McpPhase5Error::Internal(other.to_string()),
  }
}

fn map_repo_err(err: RepositoryError) -> McpPhase5Error {
  match err {
    RepositoryError::NotFound(what) => McpPhase5Error::NotFound(format!("{what} not found")),
    RepositoryError::Conflict(msg) => McpPhase5Error::Conflict(msg.to_string()),
    RepositoryError::Validation(msg) => McpPhase5Error::InvalidInput(msg),
    RepositoryError::Storage(msg) => McpPhase5Error::Internal(msg),
  }
}

fn map_import_err(err: ImportError) -> McpPhase5Error {
  match err {
    ImportError::Invalid => McpPhase5Error::InvalidInput("Document is not a readable Office document".to_string()),
    ImportError::TooLarge => McpPhase5Error::TooLarge("Office document exceeds conversion limits".to_string()),
    ImportError::Empty => {
      McpPhase5Error::InvalidInput("No usable content was found in this Office document".to_string())
    }
    ImportError::PasswordRequired => {
      McpPhase5Error::InvalidInput("MIX_OFFICE_PASSWORD_REQUIRED: document is password-protected".to_string())
    }
    ImportError::InvalidPassword => {
      McpPhase5Error::InvalidInput("MIX_OFFICE_INVALID_PASSWORD: incorrect document password".to_string())
    }
    ImportError::Conversion => McpPhase5Error::Internal("Office document conversion failed".to_string()),
    ImportError::Storage(auth) => map_auth_err(auth),
  }
}

fn map_export_err(err: WorkspaceExportError) -> McpPhase5Error {
  tracing::warn!(error = ?err, "MCP workspace export failed");
  match err {
    WorkspaceExportError::Authorization(auth) => map_auth_err(auth),
    WorkspaceExportError::WorkspaceNotFound => McpPhase5Error::NotFound("Workspace not found".to_string()),
    WorkspaceExportError::FolderNotFound(msg) => McpPhase5Error::NotFound(msg),
    WorkspaceExportError::InventoryLimit | WorkspaceExportError::OutputLimit => {
      McpPhase5Error::TooLarge("Workspace export exceeds supported size or inventory limits".to_string())
    }
    WorkspaceExportError::MissingContent(msg) => McpPhase5Error::NotFound(msg),
    WorkspaceExportError::Path(err) => McpPhase5Error::InvalidInput(err.to_string()),
    other => McpPhase5Error::Internal(other.to_string()),
  }
}

fn zip_limits(state: &ApiState) -> TemplateBundleZipLimits {
  TemplateBundleZipLimits {
    max_entries: state.config.template_registry.zip_limits.max_entries as usize,
    max_single_file_size: state.config.template_registry.zip_limits.max_entry_uncompressed_size_mb * 1024 * 1024,
    max_total_uncompressed_size: state.config.template_registry.zip_limits.max_total_uncompressed_size_mb * 1024 * 1024,
    max_compression_ratio: state.config.template_registry.zip_limits.max_compression_ratio,
    max_path_length: state.config.template_registry.zip_limits.max_path_length as usize,
  }
}

fn sanitize_filename_stem(title: &str, ext: &str) -> String {
  let stem = title.trim();
  let suffix = format!(".{ext}");
  let stem = if stem.to_ascii_lowercase().ends_with(&suffix) {
    &stem[..stem.len() - suffix.len()]
  } else {
    stem
  };
  let cleaned: String = stem
    .chars()
    .take(160)
    .map(|c| {
      if c.is_control() || matches!(c, '/' | '\\' | '?' | '%' | '*' | ':' | '|' | '"' | '<' | '>') {
        '-'
      } else {
        c
      }
    })
    .collect();
  let trimmed = cleaned.trim_matches([' ', '.']);
  let base = if trimmed.is_empty() { "export" } else { trimmed };
  format!("{base}.{ext}")
}

fn format_warnings(warnings: Vec<ConversionWarning>) -> Vec<OfficeConversionWarning> {
  warnings
    .into_iter()
    .map(|w| OfficeConversionWarning {
      code: w.code.to_string(),
      count: w.count,
    })
    .collect()
}

fn doc_permission_flags_for_role(role: DocRole) -> DocPermissionFlags {
  DocPermissionFlags {
    doc_read: role.can(DocAction::Read),
    doc_update: role.can(DocAction::Update),
    doc_delete: role.can(DocAction::Delete),
    doc_trash: role.can(DocAction::Trash),
    doc_restore: role.can(DocAction::Restore),
    doc_publish: role.can(DocAction::Publish),
    doc_copy: role.can(DocAction::Copy),
    doc_duplicate: role.can(DocAction::Duplicate),
    doc_properties_read: role.can(DocAction::PropertiesRead),
    doc_properties_update: role.can(DocAction::PropertiesUpdate),
    doc_users_read: role.can(DocAction::UsersRead),
    doc_users_manage: role.can(DocAction::UsersManage),
    doc_transfer_owner: role.can(DocAction::TransferOwner),
    doc_comments_read: role.can(DocAction::CommentsRead),
    doc_comments_create: role.can(DocAction::CommentsCreate),
    doc_comments_delete: role.can(DocAction::CommentsDelete),
    doc_comments_resolve: role.can(DocAction::CommentsResolve),
  }
}

fn detect_mermaid_diagram_type(source: &str) -> Option<String> {
  for line in source.lines() {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with("%%") {
      continue;
    }
    let token = trimmed.split_whitespace().next()?;
    let cleaned = token.trim_end_matches(':');
    if !cleaned.is_empty() {
      return Some(normalize_diagram_type(cleaned).to_string());
    }
  }
  None
}

fn parse_svg_dimensions(svg: &str) -> (Option<f64>, Option<f64>) {
  let Some(tag_start) = svg.find("<svg") else {
    return (None, None);
  };
  let Some(tag_end_rel) = svg[tag_start..].find('>') else {
    return (None, None);
  };
  let open_tag = &svg[tag_start..tag_start + tag_end_rel];

  fn extract_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!("{name}=\"");
    let start = tag.find(&needle)? + needle.len();
    let end = tag[start..].find('"')?;
    Some(&tag[start..start + end])
  }

  if let Some(view_box) = extract_attr(open_tag, "viewBox") {
    let parts: Vec<f64> = view_box
      .split(|c: char| c.is_ascii_whitespace() || c == ',')
      .filter(|s| !s.is_empty())
      .filter_map(|s| s.parse::<f64>().ok())
      .filter(|n| n.is_finite())
      .collect();
    if parts.len() == 4 && parts[2] > 0.0 && parts[3] > 0.0 {
      return (Some(parts[2]), Some(parts[3]));
    }
  }

  let parse_len = |raw: &str| -> Option<f64> {
    let trimmed = raw.trim().trim_end_matches("px");
    trimmed.parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0)
  };
  let width = extract_attr(open_tag, "width").and_then(parse_len);
  let height = extract_attr(open_tag, "height").and_then(parse_len);
  (width, height)
}

fn chunk_utf8_source_code(text: &str, max_chunk_chars: usize) -> Vec<myoxus_doc_pipeline::TextChunk> {
  let mut chunks = Vec::new();
  let mut current = String::new();
  let mut start_offset = 0usize;
  let mut cursor = 0usize;
  for line in text.split_inclusive('\n') {
    if !current.is_empty() && current.chars().count() + line.chars().count() > max_chunk_chars {
      let end_offset = cursor;
      chunks.push(myoxus_doc_pipeline::TextChunk {
        content: std::mem::take(&mut current),
        index: chunks.len(),
        start_offset: Some(start_offset),
        end_offset: Some(end_offset),
        token_count: None,
        chunk_type: myoxus_doc_pipeline::ChunkType::Code,
      });
      start_offset = cursor;
    }
    current.push_str(line);
    cursor += line.len();
  }
  if !current.is_empty() {
    chunks.push(myoxus_doc_pipeline::TextChunk {
      content: current,
      index: chunks.len(),
      start_offset: Some(start_offset),
      end_offset: Some(cursor),
      token_count: None,
      chunk_type: myoxus_doc_pipeline::ChunkType::Code,
    });
  }
  chunks
}

fn chunk_type_label(kind: &myoxus_doc_pipeline::ChunkType) -> &'static str {
  match kind {
    myoxus_doc_pipeline::ChunkType::Text => "text",
    myoxus_doc_pipeline::ChunkType::Heading => "heading",
    myoxus_doc_pipeline::ChunkType::Code => "code",
    myoxus_doc_pipeline::ChunkType::Table => "table",
    myoxus_doc_pipeline::ChunkType::Metadata => "metadata",
  }
}

fn office_import_format_label(format: OfficeImportFormat) -> &'static str {
  match format {
    OfficeImportFormat::Docx => "docx",
    OfficeImportFormat::Doc => "doc",
    OfficeImportFormat::Odt => "odt",
    OfficeImportFormat::Fodt => "fodt",
    OfficeImportFormat::Rtf => "rtf",
  }
}

fn truncate_chars_bound(text: &str, max_chars: usize) -> (String, bool) {
  match text.char_indices().nth(max_chars) {
    Some((byte_idx, _)) => (text[..byte_idx].to_string(), true),
    None => (text.to_string(), false),
  }
}

impl ApiPhase5Services {
  async fn load_office_export_fonts(&self, workspace_id: Uuid) -> Result<docx::ExportFonts, ImportError> {
    let pool = self.state.metrics_pool().ok_or(ImportError::Conversion)?;
    let profile = myoxus_infrastructure::branding::load_effective_theme_profile(&pool, Some(workspace_id))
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
    let mut typography = BTreeMap::new();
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
    let mode = "light";
    let colors = profile.theme.colors.get(mode).ok_or(ImportError::Conversion)?;
    let table_fill = colors.get("background-code-block").cloned();
    let table_ink = table_fill
      .as_deref()
      .map(myoxus_domain::color::adaptive_foreground)
      .map(str::to_owned);
    let table_rule = colors.get("rule").cloned();
    let mut requested: BTreeSet<String> = families.iter().cloned().collect();
    requested.extend(typography.values().map(|s| s.family.clone()));
    let (assets, aliases) = self.load_office_font_assets(&pool, &requested).await?;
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
      visuals: self
        .state
        .preview_runtime
        .document_figure_context(&self.state, workspace_id)
        .await
        .ok(),
    })
  }

  async fn load_office_font_assets(
    &self,
    pool: &sqlx::PgPool,
    requested: &BTreeSet<String>,
  ) -> Result<(Vec<docx::FontToEmbed>, BTreeMap<String, String>), ImportError> {
    let catalog = myoxus_infrastructure::branding::list_font_families(pool, true)
      .await
      .map_err(|_| ImportError::Conversion)?;
    let mut fonts = Vec::new();
    let mut aliases = BTreeMap::new();
    let mut loaded = BTreeMap::<String, Arc<Vec<u8>>>::new();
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
            .filter(|a| {
              a.usage == "pdf" && matches!(a.format.as_str(), "ttf" | "otf") && (a.style != "normal") == italic
            })
            .min_by_key(|a| ((a.weight_default - weight).abs(), a.asset_key.as_str()));
          let Some(asset) = asset else {
            if !italic {
              return Err(ImportError::Conversion);
            }
            continue;
          };
          let data = if let Some(bytes) = loaded.get(&asset.sha256) {
            bytes.clone()
          } else {
            let bytes = if family.source == "bundled" {
              if asset.asset_key.contains(['/', '\\']) || asset.asset_key.contains("..") {
                return Err(ImportError::Conversion);
              }
              tokio::fs::read(crate::handlers::fonts::bundled_fonts_dir().join(&asset.asset_key))
                .await
                .map_err(|_| ImportError::Conversion)?
            } else {
              self
                .state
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
          if bold && metadata.weight < 600 {
            continue;
          }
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

  async fn resolve_office_export_target(
    &self,
    actor: Uuid,
    target: docx::ReferenceTarget,
  ) -> Result<Option<docx::ReadableReference>, ImportError> {
    match target {
      docx::ReferenceTarget::Document { workspace, key, params } => {
        let Ok(key) = crate::handlers::rpc::parse_document_key_or_pseudo_not_found(&key) else {
          return Ok(None);
        };
        let authorized = match crate::document_access::authorize_workspace_document(
          &self.state,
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
        let Some(document) = self
          .state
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
            self.state.config.server.origin.trim_end_matches('/')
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
        let Some(services) = self.state.database_services() else {
          return Ok(None);
        };
        let record = match services.definition.get_database(actor, id).await {
          Ok(record) if record.database.workspace_id == workspace && record.database.deleted_at.is_none() => record,
          Ok(_) => return Ok(None),
          Err(cause)
            if matches!(
              cause.code,
              myoxus_application::database::ERR_FORBIDDEN | myoxus_application::database::ERR_NOT_FOUND
            ) =>
          {
            return Ok(None);
          }
          Err(_) => return Err(ImportError::Conversion),
        };
        if let Some(row) = row {
          match services.views.get_row_for_read(actor, id, row, false).await {
            Ok(Some(_)) => {}
            Ok(None) => return Ok(None),
            Err(cause)
              if matches!(
                cause.code,
                myoxus_application::database::ERR_FORBIDDEN | myoxus_application::database::ERR_NOT_FOUND
              ) =>
            {
              return Ok(None);
            }
            Err(_) => return Err(ImportError::Conversion),
          }
        }
        let mut url = reqwest::Url::parse(&format!(
          "{}/workspace/{workspace}/databases/{id}",
          self.state.config.server.origin.trim_end_matches('/')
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

  async fn render_office_document(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    format: OfficeExportFormat,
  ) -> McpPhase5Result<docx::ExportedDocx> {
    let document = self
      .state
      .doc()
      .get_doc_metadata(doc_id)
      .await
      .map_err(map_auth_err)?
      .filter(|d| d.workspace_id == Some(workspace_id) && !d.blocked)
      .ok_or_else(|| McpPhase5Error::NotFound("Document not found".to_string()))?;
    if document
      .public_mode
      .as_deref()
      .is_some_and(|mode| mode.eq_ignore_ascii_case("edgeless"))
    {
      return Err(McpPhase5Error::InvalidInput(
        "Office export supports Page documents only".to_string(),
      ));
    }

    let fonts = self
      .load_office_export_fonts(workspace_id)
      .await
      .map_err(map_import_err)?;
    let captured = docx::capture_export_source(self.state.doc(), workspace_id, &document)
      .await
      .map_err(map_import_err)?;
    let can_read_blobs = match self
      .state
      .permission_service()
      .assert(
        &WorkspaceResource {
          user_id: actor_id,
          workspace_id,
        },
        WorkspaceAction::BlobsRead,
      )
      .await
    {
      Ok(()) => true,
      Err(AuthError::ActionForbidden) => false,
      Err(cause) => return Err(map_auth_err(cause)),
    };

    let mut references = docx::ExportReferencePresentation::default();
    let mut documents = BTreeMap::new();
    let mut mentions = BTreeSet::new();
    for span in captured
      .ir
      .native_text
      .values()
      .flat_map(|block| &block.fields)
      .flat_map(|field| &field.spans)
    {
      if span.annotation_id.is_some() {
        continue;
      }
      if let Some(reference) = &span.reference {
        let scope = match span.reference_workspace.as_ref() {
          None => Some(workspace_id),
          Some(value) => value.as_str().and_then(|v| Uuid::parse_str(v).ok()),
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
      .map(|snapshot| docx::block_reference_inventory(snapshot, workspace_id))
      .unwrap_or_default();
    if documents.len() + blocks.len() + mentions.len() > 2048 {
      return Err(McpPhase5Error::TooLarge(
        "Document contains too many references for Office export".to_string(),
      ));
    }
    for (identity, (scope, key, params)) in documents {
      let Some(scope_ws) = scope else {
        continue;
      };
      if let Some(target) = self
        .resolve_office_export_target(
          actor_id,
          docx::ReferenceTarget::Document {
            workspace: scope_ws,
            key,
            params,
          },
        )
        .await
        .map_err(map_import_err)?
      {
        references.documents.insert(identity, target);
      }
    }
    for (id, source) in blocks {
      let target = match source.target {
        Some(target) => self
          .resolve_office_export_target(actor_id, target)
          .await
          .map_err(map_import_err)?,
        None => None,
      };
      if let Some(mut target) = target {
        if let Some(alias) = source.alias {
          target.label = alias;
        }
        references.blocks.insert(id, target);
      } else {
        references.unavailable_blocks.insert(id);
      }
    }
    if !mentions.is_empty()
      && self
        .state
        .permission_service()
        .assert(
          &WorkspaceResource {
            user_id: actor_id,
            workspace_id,
          },
          WorkspaceAction::UsersRead,
        )
        .await
        .is_ok()
    {
      for id in mentions {
        let Ok(user) = Uuid::parse_str(&id) else {
          continue;
        };
        if let Ok(Some(member)) = self.state.workspace().effective_member(workspace_id, user).await
          && member.status == MembershipStatus::Accepted
          && !member.user.disabled
        {
          references.mentions.insert(id, member.user.name);
        }
      }
    }

    if let Some(snapshot) = &captured.native_snapshot {
      let (binary_explanation, widget_explanation) = match format {
        OfficeExportFormat::Docx => (
          "Binary/player is not embedded in Word.",
          "Widget/player is not embedded in Word.",
        ),
        OfficeExportFormat::Odt => (
          "Binary/player is not embedded in OpenDocument.",
          "Widget/player is not embedded in OpenDocument.",
        ),
      };
      let inventory = docx::block_fallback_inventory(snapshot, &captured.ir);
      if inventory.len() > 2048 {
        return Err(McpPhase5Error::TooLarge(
          "Document media fallback inventory exceeds export limit".to_string(),
        ));
      }
      let source_lookup = MarkdownReferenceLookup::new(
        &format!(
          "{}/workspace/{workspace_id}",
          self.state.config.server.origin.trim_end_matches('/')
        ),
        [AuthorizedMarkdownDocument {
          external_id: document.external_id.clone(),
          title: captured.ir.document.title.clone(),
        }],
      )
      .map_err(|_| McpPhase5Error::Internal("Office reference lookup failed".to_string()))?;

      for (id, fallback) in inventory {
        let value = match fallback {
          docx::NativeFallback::File { key, name } => {
            let metadata = if can_read_blobs {
              match key.filter(|key| BlobKey::parse(key).is_ok()) {
                Some(key) => self
                  .state
                  .blob()
                  .get_blob_metadata(workspace_id, &key)
                  .await
                  .map_err(map_auth_err)?
                  .filter(|m| m.status == BlobStatus::Completed && m.deleted_at.is_none()),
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
                .filter(|n| !n.trim().is_empty())
                .map_or_else(|| kind.to_string(), |n| format!("{kind}: {n}"));
              let target = source_lookup.resolve_export_reference(&yjs::MarkdownDocumentReference {
                page_id: document.external_id.clone(),
                title: None,
                description: None,
                params: Some(serde_json::json!({"blockIds": [id]})),
              });
              docx::ReadableFallback {
                label,
                url: target.map(|t| t.url),
                explanation: Some(binary_explanation),
                code: "media_reference_normalized",
              }
            } else {
              docx::ReadableFallback {
                label: "[Attachment unavailable]".to_string(),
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
                label.unwrap_or_else(|| "External content".to_string())
              } else {
                "[External content unavailable]".to_string()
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
              label: label.map(|l| format!("[Unsupported block] {l}")).unwrap_or_default(),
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
        references.fallbacks.insert(id, value);
      }
    }

    let source = docx::resolve_export_assets(captured, self.state.blob(), can_read_blobs, references)
      .await
      .map_err(map_import_err)?;
    tokio::task::spawn_blocking(move || match format {
      OfficeExportFormat::Docx => docx::encode_export(source, fonts),
      OfficeExportFormat::Odt => docx::encode_odt_export(source, fonts),
    })
    .await
    .map_err(|_| McpPhase5Error::Internal("Office export task failed".to_string()))?
    .map_err(map_import_err)
  }

  async fn render_presentation_for_selection(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
  ) -> McpPhase5Result<myoxus_application::pptx::ExportedPptx> {
    let document = self
      .state
      .doc()
      .get_doc_metadata(doc_id)
      .await
      .map_err(map_auth_err)?
      .filter(|d| d.workspace_id == Some(workspace_id) && !d.blocked)
      .ok_or_else(|| McpPhase5Error::NotFound("Presentation document not found".to_string()))?;
    let captured = myoxus_application::pptx::capture_export_source(self.state.doc(), workspace_id, &document)
      .await
      .map_err(|e| McpPhase5Error::Internal(format!("Presentation export capture failed: {e}")))?;
    let can_read_blobs = self
      .state
      .permission_service()
      .assert(
        &WorkspaceResource {
          user_id: actor_id,
          workspace_id,
        },
        WorkspaceAction::BlobsRead,
      )
      .await
      .is_ok();
    let blob_keys = myoxus_application::pptx::collect_referenced_blob_keys(&captured.deck);
    let blobs =
      myoxus_application::pptx::resolve_export_blobs(workspace_id, &blob_keys, self.state.blob(), can_read_blobs)
        .await
        .map_err(|e| McpPhase5Error::Internal(format!("Presentation blob resolution failed: {e}")))?;
    let extra_families = myoxus_application::pptx::collect_referenced_font_families(&captured.deck);
    let (fonts, embedded) =
      crate::handlers::docx::load_approved_pptx_export_fonts(&self.state, workspace_id, &extra_families).await;
    let limits = zip_limits(&self.state);
    tokio::task::spawn_blocking(move || {
      myoxus_application::pptx::encode_export_with_fonts_and_limits(
        &captured,
        &blobs,
        &fonts,
        &embedded,
        None,
        Some(limits),
      )
    })
    .await
    .map_err(|_| McpPhase5Error::Internal("Presentation export task failed".to_string()))?
    .map_err(|e| McpPhase5Error::Internal(format!("Presentation PPTX export failed: {e}")))
  }

  async fn render_page_pdf_for_selection(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    title: &str,
  ) -> McpPhase5Result<(Vec<u8>, Vec<ConversionWarning>)> {
    let service: PdfExportService = crate::pdf_export_adapter::create_get_service(Arc::new(self.state.clone()));
    let template_id = service
      .pdf_assignment_repo
      .as_ref()
      .ok_or_else(|| McpPhase5Error::Unavailable("PDF template assignment repository is unavailable".to_string()))?
      .list_for_workspace(workspace_id)
      .await
      .map_err(map_repo_err)?
      .into_iter()
      .find(|a| a.is_default)
      .ok_or_else(|| {
        McpPhase5Error::InvalidInput(
          "Workspace has no default PDF template assigned for PDF selection export".to_string(),
        )
      })?
      .template_id
      .to_string();
    let accepts_title = service
      .backend
      .template(&template_id)
      .await
      .map_err(|_| McpPhase5Error::Unavailable("Assigned default PDF template is unavailable".to_string()))?
      .manifest
      .inputs_schema
      .pointer("/properties/title")
      .is_some();

    let request = PdfExportCreateRequest {
      workspace_id,
      doc_id,
      template_id,
      locale: None,
      paper_size: None,
      orientation: None,
      image_quality: None,
      compliance_profile: None,
      cover_page: None,
      toc_behavior: None,
      footer_style: None,
      page_numbering: None,
      color_variant: None,
      confidentiality_label: None,
      typed_inputs: accepts_title.then(|| serde_json::json!({ "title": title })),
      document_version_id: None,
    };

    let job = tokio::time::timeout(std::time::Duration::from_secs(120), async {
      let mut job = service
        .create(AuditActor::user(actor_id, None), actor_id, request)
        .await?;
      while matches!(job.status.as_str(), "queued" | "running") {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        job = service.get(actor_id, job.id).await?;
      }
      Ok::<_, myoxus_application::pdf_export::error::PdfExportError>(job)
    })
    .await
    .map_err(|_| McpPhase5Error::Unavailable("PDF selection export timed out".to_string()))?
    .map_err(|e| {
      if e.authorization.is_some() {
        McpPhase5Error::Forbidden("PDF export access denied".to_string())
      } else {
        McpPhase5Error::Internal(e.message)
      }
    })?;

    if job.status != "done" || job.workspace_id != workspace_id || job.doc_id != doc_id {
      return Err(McpPhase5Error::Internal(format!(
        "PDF export finished with status '{}'",
        job.status
      )));
    }
    let blob_id = job
      .output_blob_id
      .ok_or_else(|| McpPhase5Error::Internal("PDF export artifact blob ID missing".to_string()))?;
    let blob_key = myoxus_application::pdf_export::jobs::pdf_export_blob_key(blob_id);
    let bytes = self
      .state
      .blob()
      .get_blob(workspace_id, &blob_key)
      .await
      .map_err(map_auth_err)?
      .data
      .to_vec();
    let mut warnings = Vec::new();
    if !job.unmapped_font_families.is_empty() {
      warnings.push(ConversionWarning {
        code: "unmapped_font_families",
        count: job.unmapped_font_families.len(),
      });
    }
    Ok((bytes, warnings))
  }
}

#[async_trait]
impl McpPhase5Services for ApiPhase5Services {
  #[instrument(skip_all, fields(%actor_id, %workspace_id, %doc_id))]
  async fn doc_permissions_get(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    external_id: &str,
  ) -> McpPhase5Result<DocPermissionsOutput> {
    let doc = self
      .state
      .doc()
      .get_doc_metadata(doc_id)
      .await
      .map_err(map_auth_err)?
      .filter(|d| d.workspace_id == Some(workspace_id) && !d.blocked)
      .ok_or_else(|| McpPhase5Error::NotFound("Document not found".to_string()))?;

    let access = self
      .state
      .permission_service()
      .resolve_workspace_access(actor_id, workspace_id)
      .await
      .map_err(map_auth_err)?;
    let effective_role = self
      .state
      .permission_service()
      .doc_role_with_access(actor_id, doc_id, access)
      .await
      .map_err(map_auth_err)?;
    if !effective_role.can(DocAction::Read) {
      return Err(McpPhase5Error::Forbidden("Permission denied".to_string()));
    }

    let mut permissions = doc_permission_flags_for_role(effective_role);
    if permissions.doc_read
      && let Some(metadata) = self.state.document_metadata_service()
      && metadata
        .is_guide_document(doc_id, workspace_id)
        .await
        .map_err(|e| McpPhase5Error::Internal(e.to_string()))?
    {
      permissions.doc_update = false;
      permissions.doc_properties_update = false;
    }
    if let Some(registry) = self.state.template_registry()
      && registry
        .is_managed_source(workspace_id, doc_id)
        .await
        .map_err(map_auth_err)?
    {
      permissions.doc_delete = false;
      permissions.doc_trash = false;
    }

    let granted_users_visible = permissions.doc_users_read;
    let granted_users = if granted_users_visible {
      self
        .state
        .doc()
        .list_granted_users(doc_id)
        .await
        .map_err(map_auth_err)?
        .into_iter()
        .map(|row| DocGrantedUserEntry {
          user_id: row.user_id,
          name: row.name,
          email: row.email,
          role: doc_role_label(row.role).to_string(),
        })
        .collect()
    } else {
      Vec::new()
    };

    Ok(DocPermissionsOutput {
      workspace_id,
      external_id: external_id.to_string(),
      effective_role: doc_role_label(effective_role).to_string(),
      default_role: doc_default_role_label(doc.default_role).to_string(),
      permissions,
      granted_users_visible,
      granted_users,
    })
  }

  #[instrument(skip_all, fields(%actor_id, %workspace_id, %doc_id))]
  async fn doc_access_update(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    external_id: &str,
    input: DocAccessUpdateInput,
  ) -> McpPhase5Result<DocAccessUpdateOutput> {
    self
      .state
      .permission_service()
      .assert(
        &DocResource {
          user_id: actor_id,
          workspace_id,
          doc_id,
        },
        DocAction::UsersManage,
      )
      .await
      .map_err(map_auth_err)?;

    let mut default_role_updated = false;
    if let Some(default_role) = input.default_role {
      self
        .state
        .doc()
        .update_default_role(workspace_id, doc_id, default_role, actor_id)
        .await
        .map_err(map_auth_err)?
        .ok_or_else(|| McpPhase5Error::NotFound("Document not found".to_string()))?;
      default_role_updated = true;
    }

    let mut granted_count = 0usize;
    if !input.grants.is_empty() {
      let mut by_role: BTreeMap<DocRole, Vec<Uuid>> = BTreeMap::new();
      for grant in input.grants {
        by_role.entry(grant.role).or_default().push(grant.user_id);
      }
      for (role, user_ids) in by_role {
        granted_count += user_ids.len();
        self
          .state
          .doc()
          .bulk_grant_doc_permission(doc_id, &user_ids, role, actor_id)
          .await
          .map_err(map_auth_err)?;
      }
    }

    let mut revoked_count = 0usize;
    if !input.revoke_user_ids.is_empty() {
      revoked_count = input.revoke_user_ids.len();
      self
        .state
        .doc()
        .bulk_revoke_doc_permission(doc_id, &input.revoke_user_ids)
        .await
        .map_err(map_auth_err)?;
    }

    let permissions = self
      .doc_permissions_get(actor_id, workspace_id, doc_id, external_id)
      .await?;

    Ok(DocAccessUpdateOutput {
      permissions,
      default_role_updated,
      granted_count,
      revoked_count,
    })
  }

  #[instrument(skip_all, fields(%actor_id, %workspace_id, %doc_id, %from_version_id, ?to_version_id))]
  async fn doc_version_diff(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    external_id: &str,
    from_version_id: Uuid,
    to_version_id: Option<Uuid>,
    max_blocks: usize,
  ) -> McpPhase5Result<DocVersionDiffOutput> {
    // LRN-20260501-DOCVER-DIFF-AUTH: Authorize live DocAction::Read BEFORE reading
    // any version metadata or snapshot bytes.
    self
      .state
      .permission_service()
      .assert(
        &DocResource {
          user_id: actor_id,
          workspace_id,
          doc_id,
        },
        DocAction::Read,
      )
      .await
      .map_err(map_auth_err)?;

    let repo = self
      .state
      .document_version_repo()
      .ok_or_else(|| McpPhase5Error::Unavailable("Document versioning repository is unavailable".to_string()))?;

    let belongs = |version: &DocumentVersion| version.workspace_id == workspace_id && version.doc_id == doc_id;
    let Some(from_meta) = repo.get(from_version_id).await.map_err(map_repo_err)? else {
      return Err(McpPhase5Error::NotFound("from_version_id not found".to_string()));
    };
    if !belongs(&from_meta) {
      return Err(McpPhase5Error::NotFound(
        "from_version_id does not belong to target document".to_string(),
      ));
    }
    if let Some(target_id) = to_version_id {
      let Some(to_meta) = repo.get(target_id).await.map_err(map_repo_err)? else {
        return Err(McpPhase5Error::NotFound("to_version_id not found".to_string()));
      };
      if !belongs(&to_meta) {
        return Err(McpPhase5Error::NotFound(
          "to_version_id does not belong to target document".to_string(),
        ));
      }
    }

    let Some((from_loaded, from_snapshot)) = repo.snapshot_for_version(from_version_id).await.map_err(map_repo_err)?
    else {
      return Err(McpPhase5Error::NotFound(
        "from_version_id snapshot not found".to_string(),
      ));
    };
    if !belongs(&from_loaded) {
      return Err(McpPhase5Error::NotFound(
        "from_version_id does not belong to target document".to_string(),
      ));
    }

    let (to_snapshot, compared_against_current) = if let Some(target_id) = to_version_id {
      let Some((to_loaded, snapshot)) = repo.snapshot_for_version(target_id).await.map_err(map_repo_err)? else {
        return Err(McpPhase5Error::NotFound("to_version_id snapshot not found".to_string()));
      };
      if !belongs(&to_loaded) {
        return Err(McpPhase5Error::NotFound(
          "to_version_id does not belong to target document".to_string(),
        ));
      }
      (snapshot, false)
    } else {
      let current = self
        .state
        .doc()
        .load
        .load_full_doc_with_revision(workspace_id, doc_id)
        .await
        .map_err(map_auth_err)?;
      (current.payload, true)
    };

    let diff = tokio::task::spawn_blocking(move || diff_snapshots(&from_snapshot, &to_snapshot))
      .await
      .map_err(|_| McpPhase5Error::Internal("Version diff worker failed".to_string()))?
      .map_err(|err| match err {
        DocumentVersionDiffError::Limit(limit) => {
          McpPhase5Error::TooLarge(format!("Document version diff exceeds its {limit} limit"))
        }
        DocumentVersionDiffError::Yjs(msg) => McpPhase5Error::Internal(msg),
      })?;

    let total_block_diffs = diff.block_diffs.len();
    let truncated = total_block_diffs > max_blocks;
    let block_diffs: Vec<DocVersionBlockDiffItem> = diff
      .block_diffs
      .into_iter()
      .take(max_blocks)
      .map(|item| DocVersionBlockDiffItem {
        block_id: item.block_id,
        kind: match item.kind {
          DocumentVersionBlockDiffKind::Added => "added",
          DocumentVersionBlockDiffKind::Removed => "removed",
          DocumentVersionBlockDiffKind::Modified => "modified",
        }
        .to_string(),
        from_flavour: item.from_flavour,
        to_flavour: item.to_flavour,
        from_text: item.from_text,
        to_text: item.to_text,
        from_children: item.from_children,
        to_children: item.to_children,
      })
      .collect();
    let included_ids: BTreeSet<&str> = block_diffs.iter().map(|b| b.block_id.as_str()).collect();
    let text_diffs: Vec<DocVersionTextDiffItem> = diff
      .text_diffs
      .into_iter()
      .filter(|item| !truncated || included_ids.contains(item.block_id.as_str()))
      .take(max_blocks)
      .map(|item| DocVersionTextDiffItem {
        block_id: item.block_id,
        from_text: item.from_text,
        to_text: item.to_text,
        removed_lines: item.removed_lines,
        added_lines: item.added_lines,
        removed_words: item.removed_words,
        added_words: item.added_words,
        runs: item
          .runs
          .into_iter()
          .map(|run| DocVersionDiffRun {
            kind: match run.kind {
              DocumentTextRunKind::Unchanged => "unchanged",
              DocumentTextRunKind::Added => "added",
              DocumentTextRunKind::Removed => "removed",
            }
            .to_string(),
            text: run.text,
          })
          .collect(),
      })
      .collect();
    let notices: Vec<DocVersionDiffNotice> = diff
      .notices
      .into_iter()
      .map(|notice| DocVersionDiffNotice {
        kind: match notice.kind {
          DocumentComparisonNoticeKind::PresentationNotCompared => "presentation_not_compared",
          DocumentComparisonNoticeKind::UnsupportedContent => "unsupported_content",
          DocumentComparisonNoticeKind::PartialExtraction => "partial_extraction",
          DocumentComparisonNoticeKind::IncompleteStructure => "incomplete_structure",
          DocumentComparisonNoticeKind::StructureChanged => "structure_changed",
          DocumentComparisonNoticeKind::AmbiguousRemovalAnchor => "ambiguous_removal_anchor",
        }
        .to_string(),
        block_id: notice.block_id,
      })
      .collect();

    Ok(DocVersionDiffOutput {
      workspace_id,
      external_id: external_id.to_string(),
      from_version_id,
      to_version_id,
      compared_against_current,
      changed: diff.state_vector.changed,
      from_state_vector_sha256: diff.state_vector.from_state_vector_sha256,
      to_state_vector_sha256: diff.state_vector.to_state_vector_sha256,
      from_block_count: diff.from_block_count,
      to_block_count: diff.to_block_count,
      extraction_partial: diff.extraction_partial,
      total_block_diffs,
      returned_block_diffs: block_diffs.len(),
      truncated,
      block_diffs,
      text_diffs,
      notices,
    })
  }

  #[instrument(skip_all, fields(%actor_id, %workspace_id, %doc_id, %version_id))]
  async fn doc_version_update(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    version_id: Uuid,
    input: DocVersionUpdateInput,
  ) -> McpPhase5Result<DocumentVersion> {
    self
      .state
      .permission_service()
      .assert(
        &DocResource {
          user_id: actor_id,
          workspace_id,
          doc_id,
        },
        DocAction::Update,
      )
      .await
      .map_err(map_auth_err)?;

    let repo = self
      .state
      .document_version_repo()
      .ok_or_else(|| McpPhase5Error::Unavailable("Document versioning repository is unavailable".to_string()))?;
    let Some(existing) = repo.get(version_id).await.map_err(map_repo_err)? else {
      return Err(McpPhase5Error::NotFound("Document version not found".to_string()));
    };
    if existing.workspace_id != workspace_id || existing.doc_id != doc_id {
      return Err(McpPhase5Error::NotFound(
        "Document version does not belong to target document".to_string(),
      ));
    }

    if input.label.is_some() || input.description.is_some() {
      let ws_role = self
        .state
        .permission_service()
        .get_effective_workspace_role(actor_id, workspace_id)
        .await
        .map_err(map_auth_err)?;
      let is_creator = existing.created_by == actor_id;
      let is_ws_admin = matches!(ws_role, Some(WorkspaceRole::Admin | WorkspaceRole::Owner));
      if !is_creator && !is_ws_admin {
        return Err(McpPhase5Error::Forbidden(
          "Only the version creator or a workspace admin/owner may edit version label or description".to_string(),
        ));
      }
      let next_label = input.label.unwrap_or_else(|| existing.label.clone());
      let next_desc = match input.description {
        Some(explicit) => explicit,
        None => existing.description.clone(),
      };
      repo
        .update_metadata(version_id, &next_label, next_desc.as_deref())
        .await
        .map_err(map_repo_err)?;
    }

    if let Some(pinned) = input.pinned {
      if pinned {
        repo.pin(version_id).await.map_err(map_repo_err)?;
      } else {
        repo.unpin(version_id).await.map_err(map_repo_err)?;
      }
    }

    repo
      .get(version_id)
      .await
      .map_err(map_repo_err)?
      .ok_or_else(|| McpPhase5Error::NotFound("Document version not found after update".to_string()))
  }

  #[instrument(skip_all, fields(%actor_id, %workspace_id, %doc_id, %version_id))]
  async fn doc_version_delete(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    version_id: Uuid,
  ) -> McpPhase5Result<bool> {
    self
      .state
      .permission_service()
      .assert(
        &DocResource {
          user_id: actor_id,
          workspace_id,
          doc_id,
        },
        DocAction::Update,
      )
      .await
      .map_err(map_auth_err)?;

    let repo = self
      .state
      .document_version_repo()
      .ok_or_else(|| McpPhase5Error::Unavailable("Document versioning repository is unavailable".to_string()))?;
    let Some(existing) = repo.get(version_id).await.map_err(map_repo_err)? else {
      return Err(McpPhase5Error::NotFound("Document version not found".to_string()));
    };
    if existing.workspace_id != workspace_id || existing.doc_id != doc_id {
      return Err(McpPhase5Error::NotFound(
        "Document version does not belong to target document".to_string(),
      ));
    }
    repo.delete(version_id).await.map_err(map_repo_err)?;
    Ok(true)
  }

  #[instrument(skip_all, fields(%actor_id, %workspace_id, %doc_id, %request_key))]
  async fn doc_history_capture(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    request_key: Uuid,
    name: Option<String>,
    description: Option<String>,
  ) -> McpPhase5Result<DocHistoryCaptureOutput> {
    self
      .state
      .permission_service()
      .assert(
        &DocResource {
          user_id: actor_id,
          workspace_id,
          doc_id,
        },
        DocAction::Update,
      )
      .await
      .map_err(map_auth_err)?;

    let repo = self
      .state
      .document_version_repo()
      .ok_or_else(|| McpPhase5Error::Unavailable("Document versioning repository is unavailable".to_string()))?;
    let history_port: Arc<dyn DocumentVersionHistoryPort> = Arc::new(self.state.doc().clone());
    let service = DocumentVersionCreateService::new(history_port, repo);
    let saved = service
      .save_current(DocumentHistorySaveRequest {
        doc_id,
        workspace_id,
        actor_id,
        request_key,
        name,
        description,
      })
      .await
      .map_err(|err| match err {
        DocumentVersionCreateError::InvalidInput(msg) => McpPhase5Error::InvalidInput(msg),
        DocumentVersionCreateError::Label(e) => McpPhase5Error::InvalidInput(e.to_string()),
        DocumentVersionCreateError::History(e) => McpPhase5Error::Internal(e.to_string()),
      })?;

    Ok(DocHistoryCaptureOutput {
      history_id: saved.history_id,
      replayed: saved.replayed,
      version: saved.version,
    })
  }

  #[instrument(skip_all, fields(%actor_id, %workspace_id, limit, include_databases))]
  async fn trash_list(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    limit: usize,
    include_databases: bool,
  ) -> McpPhase5Result<TrashListOutput> {
    let access = self
      .state
      .permission_service()
      .resolve_workspace_access(actor_id, workspace_id)
      .await
      .map_err(map_auth_err)?;
    if !access.effective_role.is_some_and(|r| r.can(WorkspaceAction::Read)) {
      return Err(McpPhase5Error::Forbidden("Permission denied".to_string()));
    }

    // Fetch a slightly wider candidate window so per-doc ACL filtering returns
    // up to `limit` readable trashed Content/Template documents.
    let fetch_limit = (limit.saturating_mul(4)).clamp(limit, 1000) as i64;
    let candidates = self
      .state
      .doc()
      .list_trashed_delete_candidates(workspace_id, fetch_limit)
      .await
      .map_err(map_auth_err)?;
    let user_trash: Vec<_> = candidates
      .into_iter()
      .filter(|c| !c.is_workspace_root && matches!(c.doc_kind, DocKind::Content | DocKind::Template))
      .collect();
    let doc_ids: Vec<Uuid> = user_trash.iter().map(|c| c.doc_id).collect();
    let roles = self
      .state
      .permission_service()
      .effective_doc_roles_with_access(actor_id, access, &doc_ids)
      .await
      .map_err(map_auth_err)?;
    let documents: Vec<TrashedDocItem> = user_trash
      .into_iter()
      .filter(|c| roles.get(&c.doc_id).is_some_and(|r| r.can(DocAction::Read)))
      .take(limit)
      .map(|c| TrashedDocItem {
        external_id: c.client_doc_id,
        title: c.title,
        doc_kind: doc_kind_label(c.doc_kind).to_string(),
        deleted_at: c.deleted_at,
      })
      .collect();

    let mut databases = Vec::new();
    if include_databases && let Some(db_services) = self.state.database_services() {
      let filter = DatabaseInventoryFilter {
        lifecycle: DatabaseLifecycleFilter::Trashed,
        ..Default::default()
      };
      let rows = db_services
        .views
        .list_databases(
          actor_id,
          workspace_id,
          PageRequest {
            limit: limit as i64,
            offset: 0,
          },
          filter,
        )
        .await
        .map_err(|e| McpPhase5Error::Internal(e.message))?;
      databases = rows
        .into_iter()
        .map(|db| TrashedDatabaseItem {
          id: db.id,
          title: db.title,
          deleted_at: db.deleted_at,
          row_count: db.row_count,
          field_count: db.field_count,
          view_count: db.view_count,
        })
        .collect();
    }

    Ok(TrashListOutput {
      workspace_id,
      documents,
      databases,
      include_databases,
    })
  }

  #[instrument(skip_all, fields(%actor_id, %workspace_id, external_id))]
  async fn doc_delete_permanently(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    external_id: &str,
  ) -> McpPhase5Result<DocPermanentDeleteOutput> {
    let document_key =
      myoxus_domain::document_key::DocumentKey::parse(external_id.to_string()).map_err(McpPhase5Error::InvalidInput)?;
    let doc_id = self
      .state
      .doc()
      .resolve_document_key(workspace_id, DocSpaceKind::Workspace, &document_key)
      .await
      .map_err(map_auth_err)?
      .ok_or_else(|| McpPhase5Error::NotFound("Document not found".to_string()))?;

    self
      .state
      .permission_service()
      .assert(
        &DocResource {
          user_id: actor_id,
          workspace_id,
          doc_id,
        },
        DocAction::Delete,
      )
      .await
      .map_err(map_auth_err)?;

    let doc = self
      .state
      .doc()
      .get_metadata_including_deleted(doc_id)
      .await
      .map_err(map_auth_err)?
      .filter(|d| d.workspace_id == Some(workspace_id))
      .ok_or_else(|| McpPhase5Error::NotFound("Document not found".to_string()))?;

    if doc.is_workspace_root || !matches!(doc.doc_kind, DocKind::Content | DocKind::Template) {
      return Err(McpPhase5Error::Forbidden(
        "MIX_MCP_PERMANENT_DELETE_PROTECTED_KIND: only trashed Content or Template documents may be permanently deleted"
          .to_string(),
      ));
    }
    if doc.deleted_at.is_none() {
      return Err(McpPhase5Error::Conflict(
        "MIX_MCP_PERMANENT_DELETE_NOT_TRASHED: document must be moved to trash before permanent deletion".to_string(),
      ));
    }

    let summary = self
      .state
      .doc()
      .permanently_delete_documents(PermanentDeleteRequest {
        workspace_id,
        actor_user_id: Some(actor_id),
        mode: PermanentDeleteMode::SelectedDocs,
        doc_ids: vec![doc.external_id.clone()],
      })
      .await
      .map_err(map_auth_err)?;

    let item = summary.documents.first();
    let status = item.map(|r| r.status).unwrap_or(PermanentDeleteStatus::Failed);
    match status {
      PermanentDeleteStatus::NotTrashed => {
        return Err(McpPhase5Error::Conflict(
          "MIX_MCP_PERMANENT_DELETE_NOT_TRASHED: document must be moved to trash before permanent deletion".to_string(),
        ));
      }
      PermanentDeleteStatus::Forbidden => {
        return Err(McpPhase5Error::Forbidden(
          item
            .and_then(|r| r.reason.clone())
            .unwrap_or_else(|| "Permanent delete forbidden".to_string()),
        ));
      }
      PermanentDeleteStatus::NotFound => {
        return Err(McpPhase5Error::NotFound("Document not found".to_string()));
      }
      PermanentDeleteStatus::Failed => {
        return Err(McpPhase5Error::Internal(
          item
            .and_then(|r| r.reason.clone())
            .unwrap_or_else(|| "Permanent delete failed".to_string()),
        ));
      }
      PermanentDeleteStatus::Deleted | PermanentDeleteStatus::AlreadyDeleted => {}
    }

    self.state.metrics().record(
      MetricsCategory::Doc,
      "doc_deleted_permanent",
      &[("source", "mcp"), ("mode", "single")],
    );
    crate::websocket::publish_workspace_doc_deletions(&self.state, workspace_id, &summary).await;

    Ok(DocPermanentDeleteOutput {
      workspace_id,
      external_id: doc.external_id,
      internal_doc_id: Some(doc_id),
      status: match status {
        PermanentDeleteStatus::Deleted => "deleted",
        PermanentDeleteStatus::AlreadyDeleted => "already_deleted",
        _ => "failed",
      }
      .to_string(),
      deleted: status == PermanentDeleteStatus::Deleted,
      root_meta_removed: summary.root_meta_removed,
      reason: item.and_then(|r| r.reason.clone()),
    })
  }

  #[instrument(skip_all, fields(%actor_id, %workspace_id, blob_key = %input.blob_key))]
  async fn attachment_page_create(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    input: AttachmentPageCreateInput,
  ) -> McpPhase5Result<AttachmentPageCreateOutput> {
    self
      .state
      .permission_service()
      .assert(
        &WorkspaceResource {
          user_id: actor_id,
          workspace_id,
        },
        WorkspaceAction::CreateDoc,
      )
      .await
      .map_err(map_auth_err)?;
    self
      .state
      .permission_service()
      .assert(
        &WorkspaceResource {
          user_id: actor_id,
          workspace_id,
        },
        WorkspaceAction::BlobsRead,
      )
      .await
      .map_err(map_auth_err)?;

    let parsed_key = BlobKey::parse(&input.blob_key)
      .map_err(|_| McpPhase5Error::InvalidInput("Invalid workspace blob key".to_string()))?;
    if BlobService::is_disallowed_attachment_blob_key(&parsed_key) {
      return Err(McpPhase5Error::InvalidInput(
        "Reserved blob key cannot be wrapped as an attachment page".to_string(),
      ));
    }

    let meta = self
      .state
      .blob()
      .get_blob_metadata(workspace_id, &input.blob_key)
      .await
      .map_err(map_auth_err)?
      .filter(|m| m.workspace_id == workspace_id && m.status == BlobStatus::Completed && m.deleted_at.is_none())
      .ok_or_else(|| McpPhase5Error::NotFound("Completed workspace blob not found".to_string()))?;

    let derived_name = input
      .name
      .or_else(|| {
        input
          .blob_key
          .rsplit(['/', '\\'])
          .next()
          .filter(|s| !s.trim().is_empty())
          .map(ToOwned::to_owned)
      })
      .unwrap_or_else(|| "attachment".to_string());
    let title = input.title.unwrap_or_else(|| derived_name.clone());
    let size_i64 = i64::try_from(meta.size).unwrap_or(i64::MAX);
    let spec = yjs::attachment_page::AttachmentBlockSpec {
      source_id: &meta.key,
      name: &derived_name,
      mime: &meta.mime,
      size: size_i64,
      embed: input.embed,
      style: input.style.as_deref(),
    };
    let snapshot = yjs::attachment_page::build_attachment_page_yjs(&title, &spec);

    let (doc, sync_updates) = self
      .state
      .doc()
      .create_page_from_snapshot_with_sync_updates(workspace_id, actor_id, Some(title.clone()), snapshot)
      .await
      .map_err(map_auth_err)?;

    // Broadcast leaf document before workspace root so subscribed clients observe
    // content before workspace root membership.
    for (key, delta) in [
      (doc.external_id.clone(), &sync_updates.document),
      (workspace_id.to_string(), &sync_updates.workspace_root),
    ] {
      if crate::websocket::publish_persisted_workspace_doc_update(&self.state, workspace_id, &key, delta, actor_id)
        .await
        .is_err()
      {
        warn!(%workspace_id, "Attachment page committed but live WS broadcast was delayed");
      }
    }

    Ok(AttachmentPageCreateOutput {
      doc_id: doc.id,
      external_id: doc.external_id,
      title: doc.title,
      blob_key: meta.key,
      filename: derived_name,
      mime_type: meta.mime,
      size_bytes: size_i64,
    })
  }

  #[instrument(skip_all, fields(include_svg))]
  async fn mermaid_validate(
    &self,
    source: &str,
    diagram_id: Option<&str>,
    include_svg: bool,
  ) -> McpPhase5Result<MermaidValidateOutput> {
    let source_owned = source.to_string();
    let diagram_id_owned = diagram_id.unwrap_or("mcp-mermaid-validate").to_string();
    let diagram_type = detect_mermaid_diagram_type(&source_owned);

    let render_result =
      tokio::task::spawn_blocking(move || MermanSvgRenderer.render_svg(&source_owned, &diagram_id_owned))
        .await
        .map_err(|_| McpPhase5Error::Internal("Mermaid validator task failed".to_string()))?;

    match render_result {
      Ok(svg) => {
        let (width, height) = parse_svg_dimensions(&svg);
        let (svg_out, svg_omitted) = if include_svg {
          if svg.len() <= MAX_MERMAID_SVG_BYTES {
            (Some(svg), false)
          } else {
            (None, true)
          }
        } else {
          (None, false)
        };
        Ok(MermaidValidateOutput {
          valid: true,
          diagram_type,
          diagnostics: Vec::new(),
          width,
          height,
          svg: svg_out,
          svg_omitted,
        })
      }
      Err(err) => Ok(MermaidValidateOutput {
        valid: false,
        diagram_type,
        diagnostics: vec![err.to_string()],
        width: None,
        height: None,
        svg: None,
        svg_omitted: false,
      }),
    }
  }

  #[instrument(skip_all, fields(%actor_id, %workspace_id))]
  async fn diagram_template_list(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    filter: DiagramTemplateListFilter,
  ) -> McpPhase5Result<DiagramTemplateListOutput> {
    use myoxus_domain::template_registry::{RevisionState, SelectionMode, TemplateStatus};

    self
      .state
      .permission_service()
      .assert_template_catalog_read(actor_id, workspace_id)
      .await
      .map_err(map_auth_err)?;

    let requested_locale = filter
      .locale
      .as_deref()
      .map(|s| s.trim().replace('_', "-").to_ascii_lowercase())
      .filter(|s| !s.is_empty())
      .unwrap_or_else(|| "en".to_string());
    let base_locale = requested_locale.split('-').next().unwrap_or("en").to_string();

    let state_arc = Arc::new(self.state.clone());
    let Some(registry) = crate::graphql::template_registry::optional_template_registry(&state_arc).await else {
      return Ok(DiagramTemplateListOutput {
        workspace_id,
        locale: requested_locale,
        total_templates: 0,
        bundles: Vec::new(),
      });
    };

    let policies = registry
      .store()
      .list_policies_for_workspace(workspace_id)
      .await
      .map_err(map_auth_err)?;

    let requested_format = filter
      .format
      .as_deref()
      .map(|raw| match raw.trim().to_ascii_lowercase().as_str() {
        "mermaid" => Ok(DiagramTemplateFormat::Mermaid),
        "bpmn" => Ok(DiagramTemplateFormat::Bpmn),
        other => Err(McpPhase5Error::InvalidInput(format!(
          "Unsupported diagram format '{other}'"
        ))),
      })
      .transpose()?;
    let requested_diagram_type = filter
      .diagram_type
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(|raw| normalize_diagram_type(raw).to_string());
    let requested_category = filter
      .category
      .as_deref()
      .map(|s| s.trim().to_ascii_lowercase())
      .filter(|s| !s.is_empty());
    let requested_complexity = filter
      .complexity
      .as_deref()
      .map(|s| s.trim().to_ascii_lowercase())
      .filter(|s| !s.is_empty());

    let pick_string_locale = |map: &BTreeMap<String, String>| -> Option<String> {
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
    let pick_entry_locale =
      |map: &BTreeMap<String, DiagramTemplateLocaleOverride>| -> Option<DiagramTemplateLocaleOverride> {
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

    let mut bundles = Vec::new();
    let mut total_templates = 0usize;
    for policy in policies.into_iter().filter(|p| p.is_enabled) {
      let Some(entry) = registry
        .store()
        .get_catalog_entry(policy.template_id)
        .await
        .map_err(map_auth_err)?
      else {
        continue;
      };
      if entry.status != TemplateStatus::Active {
        continue;
      }
      let revision = match policy.selection_mode {
        SelectionMode::Published => registry
          .store()
          .get_latest_published_revision(entry.id)
          .await
          .map_err(map_auth_err)?,
        SelectionMode::PinnedRevision => match policy.selected_revision_id {
          Some(rev_id) => registry.store().get_revision(rev_id).await.map_err(map_auth_err)?,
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
      if manifest.kind.as_deref() != Some("diagram") {
        continue;
      }
      let Some(diagram) = manifest.diagram else {
        continue;
      };
      if requested_format.is_some_and(|expected| expected != diagram.format) {
        continue;
      }

      let mut templates = Vec::new();
      for item in diagram.templates {
        let canonical_type = normalize_diagram_type(&item.diagram_type);
        if requested_diagram_type
          .as_deref()
          .is_some_and(|expected| expected != canonical_type)
        {
          continue;
        }
        if requested_category
          .as_deref()
          .is_some_and(|expected| expected != item.category.as_str())
        {
          continue;
        }
        if requested_complexity
          .as_deref()
          .is_some_and(|expected| expected != item.complexity.as_str())
        {
          continue;
        }
        let localized = pick_entry_locale(&item.locales);
        let item_title = localized
          .as_ref()
          .map(|l| l.title.clone())
          .filter(|s| !s.trim().is_empty())
          .unwrap_or(item.title);
        let item_description = localized
          .and_then(|l| l.description)
          .filter(|s| !s.trim().is_empty())
          .unwrap_or(item.description);
        templates.push(DiagramTemplateEntryOutput {
          id: item.id,
          diagram_type: canonical_type.to_string(),
          category: item.category.as_str().to_string(),
          complexity: item.complexity.as_str().to_string(),
          title: item_title,
          description: item_description,
          tags: item.tags,
          has_preview: item.preview_path.is_some(),
        });
      }

      if templates.is_empty() {
        continue;
      }
      total_templates += templates.len();

      let bundle_locale = pick_entry_locale(&manifest.locales);
      let bundle_title = pick_string_locale(&manifest.localized_titles)
        .or_else(|| bundle_locale.as_ref().map(|l| l.title.clone()))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(entry.title);
      let bundle_description = bundle_locale
        .and_then(|l| l.description)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| entry.description.unwrap_or_default());

      bundles.push(DiagramTemplateBundleOutput {
        template_id: entry.id,
        revision_id: revision.id,
        slug: entry.slug,
        title: bundle_title,
        description: bundle_description,
        format: diagram.format.as_str().to_string(),
        templates,
      });
    }

    Ok(DiagramTemplateListOutput {
      workspace_id,
      locale: requested_locale,
      total_templates,
      bundles,
    })
  }

  #[instrument(skip_all, fields(%actor_id, %workspace_id, revision_id = %input.revision_id, template_id = %input.template_id))]
  async fn diagram_template_get(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    input: DiagramTemplateGetInput,
  ) -> McpPhase5Result<DiagramTemplateDetailOutput> {
    use myoxus_domain::template_registry::{RevisionState, SelectionMode, TemplateStatus};

    self
      .state
      .permission_service()
      .assert_template_catalog_read(actor_id, workspace_id)
      .await
      .map_err(map_auth_err)?;

    if !bundle::is_valid_diagram_template_id(&input.template_id) {
      return Err(McpPhase5Error::InvalidInput("Invalid diagram template_id".to_string()));
    }

    let state_arc = Arc::new(self.state.clone());
    let registry = crate::graphql::template_registry::optional_template_registry(&state_arc)
      .await
      .ok_or_else(|| McpPhase5Error::Unavailable("Template registry is not enabled".to_string()))?;

    let policies = registry
      .store()
      .list_policies_for_workspace(workspace_id)
      .await
      .map_err(map_auth_err)?;

    let mut matched_revision = None;
    for policy in policies.into_iter().filter(|p| p.is_enabled) {
      let Some(entry) = registry
        .store()
        .get_catalog_entry(policy.template_id)
        .await
        .map_err(map_auth_err)?
      else {
        continue;
      };
      if entry.status != TemplateStatus::Active {
        continue;
      }
      let revision = match policy.selection_mode {
        SelectionMode::Published => registry
          .store()
          .get_latest_published_revision(entry.id)
          .await
          .map_err(map_auth_err)?,
        SelectionMode::PinnedRevision => match policy.selected_revision_id {
          Some(rev_id) => registry.store().get_revision(rev_id).await.map_err(map_auth_err)?,
          None => None,
        },
      };
      if let Some(rev) = revision
        && rev.id == input.revision_id
        && matches!(rev.state, RevisionState::Published | RevisionState::Deprecated)
      {
        matched_revision = Some(rev);
        break;
      }
    }

    let revision = matched_revision.ok_or_else(|| {
      McpPhase5Error::NotFound("Diagram template revision is not enabled for this workspace".to_string())
    })?;
    let manifest_json = revision
      .manifest
      .as_ref()
      .ok_or_else(|| McpPhase5Error::NotFound("Diagram template manifest missing".to_string()))?;
    let manifest: Manifest = serde_json::from_value(manifest_json.clone())
      .map_err(|_| McpPhase5Error::NotFound("Invalid diagram template manifest".to_string()))?;
    if manifest.kind.as_deref() != Some("diagram") {
      return Err(McpPhase5Error::NotFound(
        "Revision is not a diagram template bundle".to_string(),
      ));
    }
    let diagram = manifest
      .diagram
      .ok_or_else(|| McpPhase5Error::NotFound("Diagram metadata missing".to_string()))?;
    let item = diagram
      .templates
      .into_iter()
      .find(|t| t.id == input.template_id)
      .ok_or_else(|| McpPhase5Error::NotFound("Diagram template_id not found in revision".to_string()))?;

    let bundle_key = revision
      .bundle_blob_id
      .as_deref()
      .ok_or_else(|| McpPhase5Error::NotFound("Diagram template bundle blob missing".to_string()))?;
    let blob = self
      .state
      .storage()
      .read_blob(bundle_key)
      .await
      .map_err(|_| McpPhase5Error::NotFound("Diagram template bundle blob unavailable".to_string()))?;

    let limits = zip_limits(&self.state);
    let data = blob.data;
    let tid = input.template_id.clone();
    let include_preview = input.include_preview_svg && item.preview_path.is_some();
    let (source_asset, preview_asset) = tokio::task::spawn_blocking(move || {
      let src = bundle::extract_diagram_entry_from_bundle(&data, &tid, false, limits)?;
      let prev = if include_preview {
        bundle::extract_diagram_entry_from_bundle(&data, &tid, true, limits)?
      } else {
        None
      };
      Ok::<_, AuthError>((src, prev))
    })
    .await
    .map_err(|_| McpPhase5Error::Internal("Diagram template extraction task failed".to_string()))?
    .map_err(|_| McpPhase5Error::NotFound("Diagram template source could not be extracted".to_string()))?;

    let source_asset =
      source_asset.ok_or_else(|| McpPhase5Error::NotFound("Diagram template source missing in bundle".to_string()))?;
    let source = String::from_utf8(source_asset.bytes)
      .map_err(|_| McpPhase5Error::Internal("Diagram template source is not valid UTF-8".to_string()))?;
    let preview_svg = preview_asset.and_then(|asset| {
      if asset.bytes.len() <= MAX_MERMAID_SVG_BYTES {
        String::from_utf8(asset.bytes).ok()
      } else {
        None
      }
    });

    let requested_locale = input
      .locale
      .as_deref()
      .map(|s| s.trim().replace('_', "-").to_ascii_lowercase())
      .filter(|s| !s.is_empty())
      .unwrap_or_else(|| "en".to_string());
    let base_locale = requested_locale.split('-').next().unwrap_or("en").to_string();
    let localized = [&requested_locale, &base_locale].iter().find_map(|cand| {
      item
        .locales
        .iter()
        .find(|(k, _)| k.replace('_', "-").eq_ignore_ascii_case(cand))
        .map(|(_, v)| v.clone())
    });
    let title = localized
      .as_ref()
      .map(|l| l.title.clone())
      .filter(|s| !s.trim().is_empty())
      .unwrap_or(item.title);
    let description = localized
      .and_then(|l| l.description)
      .filter(|s| !s.trim().is_empty())
      .unwrap_or(item.description);

    Ok(DiagramTemplateDetailOutput {
      workspace_id,
      revision_id: revision.id,
      template_id: item.id,
      format: diagram.format.as_str().to_string(),
      diagram_type: normalize_diagram_type(&item.diagram_type).to_string(),
      category: item.category.as_str().to_string(),
      complexity: item.complexity.as_str().to_string(),
      title,
      description,
      tags: item.tags,
      filename: source_asset.filename,
      content_type: diagram.format.source_content_type().to_string(),
      source,
      preview_svg,
    })
  }

  #[instrument(skip_all, fields(%actor_id, %workspace_id, blob_key = %input.blob_key))]
  async fn document_import_office(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    input: OfficeImportInput,
  ) -> McpPhase5Result<OfficeImportOutput> {
    self
      .state
      .permission_service()
      .assert(
        &WorkspaceResource {
          user_id: actor_id,
          workspace_id,
        },
        WorkspaceAction::CreateDoc,
      )
      .await
      .map_err(map_auth_err)?;
    self
      .state
      .permission_service()
      .assert(
        &WorkspaceResource {
          user_id: actor_id,
          workspace_id,
        },
        WorkspaceAction::BlobsRead,
      )
      .await
      .map_err(map_auth_err)?;

    let parsed_key = BlobKey::parse(&input.blob_key)
      .map_err(|_| McpPhase5Error::InvalidInput("Invalid workspace blob key".to_string()))?;
    let blob = self
      .state
      .blob()
      .read_attachment_blob_bounded(workspace_id, &parsed_key, MAX_OFFICE_BLOB_IMPORT_BYTES)
      .await
      .map_err(|err| match err {
        AttachmentBlobError::DisallowedKey => {
          McpPhase5Error::InvalidInput("Reserved blob key cannot be imported".to_string())
        }
        AttachmentBlobError::NotFound => McpPhase5Error::NotFound("Office blob not found".to_string()),
        AttachmentBlobError::Empty => McpPhase5Error::InvalidInput("Office blob is empty".to_string()),
        AttachmentBlobError::TooLarge => {
          McpPhase5Error::TooLarge("Office blob exceeds maximum import size".to_string())
        }
        AttachmentBlobError::Storage(e) => map_auth_err(e),
      })?;

    let detected_filename = input
      .filename
      .clone()
      .or_else(|| {
        let candidate = input.blob_key.rsplit(['/', '\\']).next().unwrap_or("");
        OfficeImportFormat::is_supported_filename(candidate).then(|| candidate.to_string())
      })
      .or_else(|| match myoxus_doc_pipeline::detect_format(&blob.data, None) {
        myoxus_doc_pipeline::DocumentFormat::Docx => Some("import.docx".to_string()),
        myoxus_doc_pipeline::DocumentFormat::Doc => Some("import.doc".to_string()),
        myoxus_doc_pipeline::DocumentFormat::Odt => Some("import.odt".to_string()),
        myoxus_doc_pipeline::DocumentFormat::Rtf => Some("import.rtf".to_string()),
        _ => None,
      })
      .ok_or_else(|| {
        McpPhase5Error::InvalidInput(
          "Unsupported Office format; provide a .docx, .doc, .odt, .fodt, or .rtf blob or explicit filename"
            .to_string(),
        )
      })?;
    if !OfficeImportFormat::is_supported_filename(&detected_filename) {
      return Err(McpPhase5Error::InvalidInput(
        "Unsupported Office filename extension; expected .docx, .doc, .odt, .fodt, or .rtf".to_string(),
      ));
    }

    let visuals = self
      .state
      .preview_runtime
      .document_figure_context(&self.state, workspace_id)
      .await
      .ok();
    let bytes = blob.data;
    let filename_for_task = detected_filename.clone();
    let password = input.password;
    let parsed = tokio::task::spawn_blocking(move || {
      let pw = password.as_deref().map(String::as_str);
      docx::prepare_office_with_visuals(&bytes, &filename_for_task, pw, visuals.as_ref())
    })
    .await
    .map_err(|_| McpPhase5Error::Internal("Office import task failed".to_string()))?
    .map_err(map_import_err)?;

    let format_label = office_import_format_label(parsed.format()).to_string();
    let result = docx::publish_docx(parsed, workspace_id, actor_id, self.state.blob(), self.state.doc())
      .await
      .map_err(map_import_err)?;

    for (key, delta) in [
      (result.doc.external_id.clone(), &result.sync_updates.document),
      (workspace_id.to_string(), &result.sync_updates.workspace_root),
    ] {
      if crate::websocket::publish_persisted_workspace_doc_update(&self.state, workspace_id, &key, delta, actor_id)
        .await
        .is_err()
      {
        warn!(%workspace_id, "Office page committed but live WS broadcast was delayed");
      }
    }

    let mut final_title = result.doc.title.clone();
    if let Some(custom_title) = input.title
      && custom_title != final_title
    {
      let renamed = self
        .state
        .doc()
        .rename_page(workspace_id, result.doc.id, actor_id, custom_title.clone(), None)
        .await
        .map_err(map_auth_err)?;
      if let Some(leaf) = &renamed.leaf {
        let _ = crate::websocket::publish_persisted_workspace_doc_update(
          &self.state,
          workspace_id,
          &result.doc.external_id,
          &leaf.delta,
          actor_id,
        )
        .await;
      }
      let _ = crate::websocket::publish_persisted_workspace_doc_update(
        &self.state,
        workspace_id,
        &workspace_id.to_string(),
        &renamed.workspace_root.delta,
        actor_id,
      )
      .await;
      final_title = custom_title;
    }

    Ok(OfficeImportOutput {
      doc_id: result.doc.id,
      external_id: result.doc.external_id,
      title: final_title,
      format: format_label,
      warnings: format_warnings(result.warnings),
      best_effort: true,
    })
  }

  #[instrument(skip_all, fields(%actor_id, %workspace_id, %doc_id, format = format.as_str(), inline_base64))]
  async fn document_export_office(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    external_id: &str,
    format: OfficeExportKind,
    inline_base64: bool,
  ) -> McpPhase5Result<OfficeExportOutput> {
    self
      .state
      .permission_service()
      .assert(
        &DocResource {
          user_id: actor_id,
          workspace_id,
          doc_id,
        },
        DocAction::Read,
      )
      .await
      .map_err(map_auth_err)?;

    let (export_fmt, ext, mime_type) = match format {
      OfficeExportKind::Docx => (
        OfficeExportFormat::Docx,
        "docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
      ),
      OfficeExportKind::Odt => (
        OfficeExportFormat::Odt,
        "odt",
        "application/vnd.oasis.opendocument.text",
      ),
    };

    let exported = self
      .render_office_document(actor_id, workspace_id, doc_id, export_fmt)
      .await?;

    let max_bytes = self.state.config.mcp.document_export_max_bytes;
    let size_bytes = exported.bytes.len();
    if size_bytes > max_bytes {
      return Err(McpPhase5Error::TooLarge(format!(
        "Exported {ext} artifact ({size_bytes} bytes) exceeds document_export_max_bytes ({max_bytes})"
      )));
    }
    let sha256 = hex::encode(Sha256::digest(&exported.bytes));
    let filename = sanitize_filename_stem(&exported.title, ext);
    let inline_cap = MAX_INLINE_PHASE5_BASE64_BYTES.min(max_bytes);
    let (data_base64, inline_base64_omitted) = if inline_base64 {
      if size_bytes <= inline_cap {
        (Some(BASE64.encode(&exported.bytes)), false)
      } else {
        (None, true)
      }
    } else {
      (None, false)
    };

    let encoded_ext_id = urlencoding::encode(external_id);
    let download_path = format!("/api/workspaces/{workspace_id}/docs/{encoded_ext_id}/export/{ext}");

    Ok(OfficeExportOutput {
      workspace_id,
      external_id: external_id.to_string(),
      format: ext.to_string(),
      filename,
      mime_type: mime_type.to_string(),
      size_bytes,
      sha256,
      warnings: format_warnings(exported.warnings),
      download_path,
      data_base64,
      inline_base64_omitted,
    })
  }

  #[instrument(skip_all, fields(%actor_id, %workspace_id, key = %input.key))]
  async fn blob_extract_text(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    input: BlobExtractTextInput,
  ) -> McpPhase5Result<BlobExtractTextOutput> {
    self
      .state
      .permission_service()
      .assert(
        &WorkspaceResource {
          user_id: actor_id,
          workspace_id,
        },
        WorkspaceAction::BlobsRead,
      )
      .await
      .map_err(map_auth_err)?;

    let parsed_key =
      BlobKey::parse(&input.key).map_err(|_| McpPhase5Error::InvalidInput("Invalid workspace blob key".to_string()))?;
    let blob = self
      .state
      .blob()
      .read_attachment_blob_bounded(workspace_id, &parsed_key, MAX_TEXT_EXTRACT_BLOB_BYTES)
      .await
      .map_err(|err| match err {
        AttachmentBlobError::DisallowedKey => {
          McpPhase5Error::InvalidInput("Reserved blob key cannot be extracted".to_string())
        }
        AttachmentBlobError::NotFound => McpPhase5Error::NotFound("Workspace blob not found".to_string()),
        AttachmentBlobError::Empty => McpPhase5Error::InvalidInput("Workspace blob is empty".to_string()),
        AttachmentBlobError::TooLarge => {
          McpPhase5Error::TooLarge("Workspace blob exceeds maximum text extraction size (25 MiB)".to_string())
        }
        AttachmentBlobError::Storage(e) => map_auth_err(e),
      })?;

    let filename_hint = input.filename.clone().or_else(|| {
      let leaf = input.key.rsplit(['/', '\\']).next().unwrap_or("");
      (!leaf.trim().is_empty()).then(|| leaf.to_string())
    });

    let data = blob.data;
    let parsed = tokio::task::spawn_blocking(move || {
      let detected = myoxus_doc_pipeline::detect_format(&data, filename_hint.as_deref());
      match myoxus_doc_pipeline::parse(&data, filename_hint.as_deref()) {
        Ok(doc) => Ok(doc),
        Err(myoxus_doc_pipeline::PipelineError::UnsupportedFormat(_))
          if matches!(detected, myoxus_doc_pipeline::DocumentFormat::SourceCode(_)) =>
        {
          let text = std::str::from_utf8(&data)
            .map_err(|e| myoxus_doc_pipeline::PipelineError::ParseError(format!("invalid UTF-8: {e}")))?;
          if text.trim().is_empty() {
            return Err(myoxus_doc_pipeline::PipelineError::NoContent);
          }
          let lang = match &detected {
            myoxus_doc_pipeline::DocumentFormat::SourceCode(l) => Some(l.clone()),
            _ => None,
          };
          Ok(myoxus_doc_pipeline::ParsedDocument {
            title: filename_hint,
            text: text.to_string(),
            chunks: chunk_utf8_source_code(text, 2_000),
            metadata: std::collections::HashMap::new(),
            language: lang,
            format: detected,
            page_count: None,
          })
        }
        Err(err) => Err(err),
      }
    })
    .await
    .map_err(|_| McpPhase5Error::Internal("Blob text extraction worker failed".to_string()))?
    .map_err(|err| match err {
      myoxus_doc_pipeline::PipelineError::NoContent => {
        McpPhase5Error::InvalidInput("Blob contains no extractable text".to_string())
      }
      myoxus_doc_pipeline::PipelineError::UnsupportedFormat(msg) => McpPhase5Error::InvalidInput(msg),
      other => McpPhase5Error::InvalidInput(format!("Blob text extraction failed: {other}")),
    })?;

    let all_chunks = if parsed.chunks.is_empty() && !parsed.text.trim().is_empty() {
      vec![myoxus_doc_pipeline::TextChunk {
        content: parsed.text.clone(),
        index: 0,
        start_offset: Some(0),
        end_offset: Some(parsed.text.len()),
        token_count: None,
        chunk_type: myoxus_doc_pipeline::ChunkType::Text,
      }]
    } else {
      parsed.chunks
    };

    let total_chunks = all_chunks.len();
    let mut returned = Vec::new();
    let mut combined_text = String::new();
    let mut remaining_chars = input.max_chars;
    let mut truncated = false;
    let mut last_returned_idx = input.chunk_offset;

    for (idx, chunk) in all_chunks
      .into_iter()
      .enumerate()
      .skip(input.chunk_offset)
      .take(input.chunk_limit)
    {
      if remaining_chars == 0 {
        truncated = true;
        break;
      }
      let (content, clipped) = truncate_chars_bound(&chunk.content, remaining_chars);
      let consumed = content.chars().count();
      remaining_chars = remaining_chars.saturating_sub(consumed);
      if !combined_text.is_empty() && !content.is_empty() {
        combined_text.push('\n');
      }
      combined_text.push_str(&content);
      returned.push(ExtractedTextChunkOutput {
        index: idx,
        chunk_type: chunk_type_label(&chunk.chunk_type).to_string(),
        start_offset: chunk.start_offset,
        end_offset: chunk.end_offset,
        content,
      });
      last_returned_idx = idx + 1;
      if clipped {
        truncated = true;
        break;
      }
    }

    let next_chunk_offset = if last_returned_idx < total_chunks {
      Some(last_returned_idx)
    } else {
      None
    };
    if next_chunk_offset.is_some() {
      truncated = true;
    }

    Ok(BlobExtractTextOutput {
      workspace_id,
      key: input.key,
      format: parsed.format.to_string(),
      title: parsed.title,
      language: parsed.language,
      page_count: parsed.page_count,
      total_chunks,
      returned_chunks: returned.len(),
      chunk_offset: input.chunk_offset,
      next_chunk_offset,
      truncated,
      text: combined_text,
      chunks: returned,
    })
  }

  #[instrument(skip_all, fields(%actor_id, %workspace_id, %doc_id, limit))]
  async fn pdf_export_history_list(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    external_id: &str,
    limit: usize,
  ) -> McpPhase5Result<Vec<PdfExportHistoryItem>> {
    self
      .state
      .permission_service()
      .assert(
        &DocResource {
          user_id: actor_id,
          workspace_id,
          doc_id,
        },
        DocAction::Read,
      )
      .await
      .map_err(map_auth_err)?;

    let origin = self.state.effective_config().await.server_origin();
    let origin = origin.trim_end_matches('/');
    let jobs = self
      .state
      .pdf_export_jobs()
      .list_document(doc_id, limit as i64)
      .await
      .map_err(map_repo_err)?;
    let now = chrono::Utc::now();

    Ok(
      jobs
        .into_iter()
        .filter(|job| job.workspace_id == workspace_id)
        .map(|job| {
          let available =
            job.status == "done" && job.output_blob_id.is_some() && !job.expires_at.is_some_and(|expiry| expiry <= now);
          let url = available.then(|| format!("{origin}/api/pdf-export/{}/download", job.id));
          PdfExportHistoryItem {
            job_id: job.id,
            workspace_id: job.workspace_id,
            external_id: external_id.to_string(),
            template_id: job.template_id,
            status: job.status,
            execution: job.sync_or_async,
            created_at: job.created_at,
            started_at: job.started_at,
            finished_at: job.finished_at,
            artifact_expires_at: job.expires_at,
            page_count: job.page_count,
            error_class: job.error_class,
            delivery: PdfExportDeliveryOutput {
              available,
              url,
              authentication: "session_or_api_key".to_string(),
              api_key_scope: "read:docs".to_string(),
            },
          }
        })
        .collect(),
    )
  }

  #[instrument(skip_all, fields(%actor_id, %job_id))]
  async fn pdf_export_cancel(
    &self,
    actor_id: Uuid,
    api_key_id: Uuid,
    job_id: Uuid,
  ) -> McpPhase5Result<PdfExportCancelOutput> {
    let Some(job) = self.state.pdf_export_jobs().get(job_id).await.map_err(map_repo_err)? else {
      return Err(McpPhase5Error::NotFound("PDF export job not found".to_string()));
    };

    let is_owner = job.requested_by == actor_id;
    let is_active_admin = matches!(
      self.state.auth().get_user_by_id(actor_id).await.map_err(map_auth_err)?,
      Some(user) if user.is_admin && !user.disabled
    );
    if !is_owner && !is_active_admin {
      return Err(McpPhase5Error::Forbidden(
        "Only the job requester or an active global administrator may cancel a PDF export job".to_string(),
      ));
    }
    if !is_active_admin {
      self
        .state
        .permission_service()
        .assert(
          &DocResource {
            user_id: actor_id,
            workspace_id: job.workspace_id,
            doc_id: job.doc_id,
          },
          DocAction::Read,
        )
        .await
        .map_err(map_auth_err)?;
    }

    let external_id = self
      .state
      .doc()
      .resolve_external_doc_ids(job.workspace_id, &[job.doc_id])
      .await
      .map_err(map_auth_err)?
      .remove(&job.doc_id)
      .unwrap_or_else(|| job.doc_id.to_string());

    let detail = if is_active_admin && !is_owner {
      "cancelled by admin"
    } else {
      "cancelled by requester"
    };
    let cancelled_job = self
      .state
      .pdf_export_jobs()
      .cancel_queued(job_id, detail)
      .await
      .map_err(map_repo_err)?;
    let cancelled = cancelled_job.is_some();

    if let Some(cancelled_job) = cancelled_job {
      self
        .state
        .audit_recorder()
        .record(AuditEvent::mutation(
          "pdf_export.cancel",
          AuditCategory::PdfExportConfig,
          Some(AuditTarget::entity("pdf_export_job", job_id, None)),
          AuditActor::api_key(actor_id, api_key_id),
          None,
          Some(serde_json::json!({
            "jobId": job_id.to_string(),
            "workspaceId": cancelled_job.workspace_id.to_string(),
            "docId": cancelled_job.doc_id.to_string(),
            "requestedBy": cancelled_job.requested_by.to_string(),
            "templateId": cancelled_job.template_id,
            "cancelledBy": if is_active_admin && !is_owner { "admin" } else { "requester" },
          })),
        ))
        .await;
    }

    let final_status = self
      .state
      .pdf_export_jobs()
      .get(job_id)
      .await
      .map_err(map_repo_err)?
      .map(|j| j.status)
      .unwrap_or(job.status);

    Ok(PdfExportCancelOutput {
      job_id,
      workspace_id: job.workspace_id,
      external_id,
      status: final_status,
      cancelled,
    })
  }

  #[instrument(skip_all, fields(%actor_id, %workspace_id, format = input.format.as_str(), inline_base64 = input.inline_base64))]
  async fn workspace_export_bundle(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    input: WorkspaceExportBundleInput,
  ) -> McpPhase5Result<WorkspaceExportBundleOutput> {
    self
      .state
      .permission_service()
      .assert(
        &WorkspaceResource {
          user_id: actor_id,
          workspace_id,
        },
        WorkspaceAction::Read,
      )
      .await
      .map_err(map_auth_err)?;

    let max_bytes = self.state.config.mcp.document_export_max_bytes;
    let inline_cap = MAX_INLINE_PHASE5_BASE64_BYTES.min(max_bytes);

    match input.format {
      WorkspaceBundleFormat::ObsidianVault => {
        let service = self
          .state
          .workspace_export_service()
          .ok_or_else(|| McpPhase5Error::Unavailable("Workspace export service is unavailable".to_string()))?;
        let artifact = service.export(actor_id, workspace_id).await.map_err(map_export_err)?;
        let size_bytes = artifact.bytes.len();
        let sha256 = hex::encode(Sha256::digest(&artifact.bytes));
        let (data_base64, inline_base64_omitted) = if input.inline_base64 {
          if size_bytes <= inline_cap {
            (Some(BASE64.encode(&artifact.bytes)), false)
          } else {
            (None, true)
          }
        } else {
          (None, false)
        };
        Ok(WorkspaceExportBundleOutput {
          workspace_id,
          format: "obsidian_vault".to_string(),
          filename: artifact.filename,
          mime_type: "application/zip".to_string(),
          size_bytes,
          sha256,
          warning_count: artifact.report.partial_documents.len(),
          document_count: artifact.report.documents.len(),
          download_path: format!("/api/workspaces/{workspace_id}/export/obsidian-vault"),
          download_method: "GET".to_string(),
          download_body: None,
          data_base64,
          inline_base64_omitted,
        })
      }
      WorkspaceBundleFormat::Selection => {
        for ext_id in &input.external_ids {
          if crate::handlers::rpc::parse_document_key_or_pseudo_not_found(ext_id).is_err() {
            return Err(McpPhase5Error::InvalidInput(format!(
              "Invalid document external_id '{ext_id}'"
            )));
          }
        }
        let metadata = self
          .state
          .document_metadata_service()
          .ok_or_else(|| McpPhase5Error::Unavailable("Document metadata service is unavailable".to_string()))?;
        let permissions = self.state.permission_service();
        let count = input.external_ids.len();
        let selection = Selection::capture(
          self.state.doc(),
          &permissions,
          WorkspaceResource {
            user_id: actor_id,
            workspace_id,
          },
          input.external_ids.clone(),
        )
        .await
        .map_err(map_export_err)?;
        let mut archive = SelectionArchive::new().map_err(map_export_err)?;
        let origin = self.state.effective_config().await.server_origin();

        for index in 0..count {
          let source = selection.source(index, &metadata).await.map_err(map_export_err)?;
          let (title, ext, bytes, warnings) = match source {
            Source::Workbook { title, package } => (title, "xlsx", package.to_vec(), vec![]),
            Source::Page(_) if matches!(input.page_format, SelectionPageFormat::Markdown) => {
              let (title, bytes, warnings) = selection.markdown(index, &origin).await.map_err(map_export_err)?;
              (title, "md", bytes.to_vec(), warnings)
            }
            Source::Page(id) if matches!(input.page_format, SelectionPageFormat::Pdf) => {
              let title = selection.title(index).map_err(map_export_err)?.to_owned();
              let (data, warnings) = self
                .render_page_pdf_for_selection(actor_id, workspace_id, id, &title)
                .await?;
              (title, "pdf", data, warnings)
            }
            Source::Page(id) => {
              let output = self
                .render_office_document(actor_id, workspace_id, id, OfficeExportFormat::Docx)
                .await?;
              (output.title, "docx", output.bytes, output.warnings)
            }
            Source::Presentation(id) => {
              let output = self
                .render_presentation_for_selection(actor_id, workspace_id, id)
                .await?;
              (output.title, "pptx", output.bytes, output.warnings)
            }
            Source::WordDocument(id) if matches!(input.page_format, SelectionPageFormat::Pdf) => {
              let (bytes, title) = crate::handlers::word_doc::render_word_pdf_authorized(
                &self.state,
                actor_id,
                workspace_id,
                id,
                myoxus_domain::word_doc::WordDocMarkupViewMode::NoMarkup,
                false,
              )
              .await
              .map_err(|response| match response.status() {
                axum::http::StatusCode::FORBIDDEN => McpPhase5Error::Forbidden("Permission denied".to_string()),
                axum::http::StatusCode::NOT_FOUND => McpPhase5Error::NotFound("Document not found".to_string()),
                axum::http::StatusCode::PAYLOAD_TOO_LARGE => {
                  McpPhase5Error::TooLarge("Word document exceeds size limit".to_string())
                }
                axum::http::StatusCode::UNPROCESSABLE_ENTITY | axum::http::StatusCode::BAD_REQUEST => {
                  McpPhase5Error::InvalidInput("Word PDF export blocked or invalid".to_string())
                }
                status => McpPhase5Error::Internal(format!("Word PDF export failed ({status})")),
              })?;
              (title, "pdf", bytes, vec![])
            }
            Source::WordDocument(id) => {
              let source = myoxus_application::permission::DocResource {
                user_id: actor_id,
                workspace_id,
                doc_id: id,
              };
              let (record, bytes) = self
                .state
                .word_doc_service()
                .export_package_bytes(
                  &source,
                  myoxus_application::word_doc::WordDocPackageSelection::Current,
                  false,
                  None,
                )
                .await
                .map_err(|err| match err {
                  myoxus_application::word_doc::WordDocServiceError::Auth(auth_err) => map_auth_err(auth_err),
                  myoxus_application::word_doc::WordDocServiceError::Materialize(
                    myoxus_application::word_doc::WordDocMaterializeError::ExceedsMaxBytes,
                  ) => McpPhase5Error::TooLarge("Word document exceeds size limit".to_string()),
                  myoxus_application::word_doc::WordDocServiceError::Materialize(err) => {
                    McpPhase5Error::InvalidInput(err.to_string())
                  }
                  myoxus_application::word_doc::WordDocServiceError::Import(err) => {
                    McpPhase5Error::InvalidInput(err.to_string())
                  }
                })?;
              (
                record.title,
                record.selected_package.package_flavor.extension(),
                bytes,
                vec![],
              )
            }
          };
          archive = tokio::task::spawn_blocking(move || {
            archive.add(index, &title, ext, &bytes, warnings)?;
            Ok(archive)
          })
          .await
          .map_err(|_| McpPhase5Error::Internal("Selection archive task failed".to_string()))?
          .map_err(map_export_err)?;
        }

        let (finished_zip, warning_count) = tokio::task::spawn_blocking(move || archive.finish())
          .await
          .map_err(|_| McpPhase5Error::Internal("Selection archive finish failed".to_string()))?
          .map_err(map_export_err)?;
        selection.verify().await.map_err(map_export_err)?;

        let size_bytes = usize::try_from(finished_zip.size_bytes)
          .map_err(|_| McpPhase5Error::TooLarge("Selection export ZIP exceeds addressable size".to_string()))?;

        // Stream hash from temp file without allocating huge buffers if large;
        // capture bytes only when inline_base64 is requested and within cap.
        let capture_inline = input.inline_base64 && size_bytes <= inline_cap;
        let (sha256, inline_bytes) = tokio::task::spawn_blocking(move || {
          let (mut file, _temp_path) = finished_zip.file.into_parts();
          file
            .seek(SeekFrom::Start(0))
            .map_err(|e| McpPhase5Error::Internal(format!("Failed rewinding selection ZIP: {e}")))?;
          let mut hasher = Sha256::new();
          let mut inline = if capture_inline {
            Vec::with_capacity(size_bytes)
          } else {
            Vec::new()
          };
          let mut buf = [0u8; 64 * 1024];
          loop {
            let read = file
              .read(&mut buf)
              .map_err(|e| McpPhase5Error::Internal(format!("Failed reading selection ZIP: {e}")))?;
            if read == 0 {
              break;
            }
            hasher.update(&buf[..read]);
            if capture_inline {
              inline.extend_from_slice(&buf[..read]);
            }
          }
          Ok::<_, McpPhase5Error>((hex::encode(hasher.finalize()), inline))
        })
        .await
        .map_err(|_| McpPhase5Error::Internal("Selection ZIP hashing task failed".to_string()))??;

        let (data_base64, inline_base64_omitted) = if input.inline_base64 {
          if capture_inline {
            (Some(BASE64.encode(&inline_bytes)), false)
          } else {
            (None, true)
          }
        } else {
          (None, false)
        };

        Ok(WorkspaceExportBundleOutput {
          workspace_id,
          format: "selection".to_string(),
          filename: "Myoxus.zip".to_string(),
          mime_type: "application/zip".to_string(),
          size_bytes,
          sha256,
          warning_count,
          document_count: count,
          download_path: format!("/api/workspaces/{workspace_id}/export/selection"),
          download_method: "POST".to_string(),
          download_body: Some(serde_json::json!({
            "docIds": input.external_ids,
            "pageFormat": input.page_format.as_str(),
          })),
          data_base64,
          inline_base64_omitted,
        })
      }
    }
  }
}
