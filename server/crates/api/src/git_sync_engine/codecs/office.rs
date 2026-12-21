// SPDX-License-Identifier: AGPL-3.0-or-later
//! Bidirectional Office document codec (`.docx`, `.odt`, `.pptx`) for Git Sync.
//!
//! Owns inbound Office->Yjs conversion (including embedded media asset
//! extraction, `document_presentation_state = 'edgeless'` for `.pptx`,
//! deterministic canonical `M_L` hashing, and per-file quarantine diagnostics),
//! outbound Yjs->Office serialization with approved server fonts (API and
//! background worker compatible), and `GitWins` conflict materialization.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;

use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tracing::{debug, warn};
use uuid::Uuid;

use myoxus_application::doc::{DocService, InitialDocumentProvenance, InitialDocumentProvenanceMode};
use myoxus_application::docx::{self, ExportFonts, ExportTypography, FontToEmbed, ImportError};
use myoxus_application::git_sync::backend::GitRepositoryPort;
use myoxus_application::git_sync::doc_reconcile_plan::{MyoxusDocState, SyncAction};
use myoxus_application::git_sync::finalization::PreparedDocumentUpsert;
use myoxus_application::git_sync::format_codec::{
  canonical_doc_ir_hash, canonical_edgeless_deck_hash, push_bounded_diagnostic,
};
use myoxus_application::git_sync::hierarchy::ResolvedInboundPlacement;
use myoxus_application::git_sync::reconcile::ReconcileAction;
use myoxus_application::markdown::{MaterializedMarkdownAsset, PreparedMarkdownAssetWrite};
use myoxus_application::mime_policy::{MimePolicyConfig, MimePolicyDecision, detect_mime, evaluate_policy};
use myoxus_application::ports::BlobStoragePort;
use myoxus_application::pptx::{self, CapturedPptx, PptxExportError, PptxExportFonts, PptxImportError};
use myoxus_domain::git_sync::{GitSyncConflict, GitSyncFileDiagnosticKind, GitSyncProfile, GitSyncSourceFormat};
use myoxus_infrastructure::blob::SqlxBlobStore;
use myoxus_infrastructure::doc::SqlxDocStore;
use myoxus_infrastructure::git_sync::SqlxGitSyncStore;

use super::{
  EncodedOutboundDocument, GitSyncDocumentCodec, OutboundEncodeContext, ResolvedConflictBlob, ResolvedConflictPayload,
  load_workspace_blob_checksums,
};
use crate::git_sync_engine::conflicts::ConflictResolutionError;
use crate::git_sync_engine::executor::{PreparedDocumentAsset, PreparedMyoxusDocumentActions};
use crate::git_sync_engine::loader::{LoadedGitDocument, MAX_FILE_SIZE_BYTES};

pub struct OfficeDocumentCodec {
  format: GitSyncSourceFormat,
}

pub static DOCX_CODEC: OfficeDocumentCodec = OfficeDocumentCodec {
  format: GitSyncSourceFormat::Docx,
};

pub static ODT_CODEC: OfficeDocumentCodec = OfficeDocumentCodec {
  format: GitSyncSourceFormat::Odt,
};

pub static PPTX_CODEC: OfficeDocumentCodec = OfficeDocumentCodec {
  format: GitSyncSourceFormat::Pptx,
};

impl GitSyncDocumentCodec for OfficeDocumentCodec {
  fn source_format(&self) -> GitSyncSourceFormat {
    self.format
  }
}

struct OfficeQuarantine {
  kind: GitSyncFileDiagnosticKind,
  message: String,
}

struct ConvertedOfficeDoc {
  title: String,
  yjs_binary: Vec<u8>,
  assets: Vec<PreparedMarkdownAssetWrite>,
  canonical_ml_hash: String,
  primary_mode: Option<String>,
}

/// Convert all inbound `.docx`, `.odt`, and `.pptx` document actions into Yjs
/// snapshots, embedded media asset writes, `primary_mode` updates, and
/// asymmetric `(M_L, M_G)` baselines.
///
/// Per-file Office errors (`PasswordRequired`, `Encrypted`, `TooLarge`,
/// `Invalid`, `Empty`, `Conversion`) are quarantined cleanly into
/// `prepared.diagnostics` and `prepared.quarantined_doc_ids` without aborting
/// sibling documents in the run.
pub async fn prepare_inbound_office_documents(
  pool: &PgPool,
  blob_storage: Option<&dyn BlobStoragePort>,
  profile: &GitSyncProfile,
  non_markdown_docs: &[LoadedGitDocument],
  resolved_placements: &HashMap<Uuid, ResolvedInboundPlacement>,
  prepared: &mut PreparedMyoxusDocumentActions,
) -> Result<(), String> {
  let doc_by_path: HashMap<&str, &LoadedGitDocument> = non_markdown_docs
    .iter()
    .map(|doc| (doc.repo_path.as_str(), doc))
    .collect();

  let has_pptx = prepared.actions.iter().any(|action| {
    action.source_format == GitSyncSourceFormat::Pptx
      && matches!(
        action.action,
        ReconcileAction::CreateInMyoxus | ReconcileAction::PullToMyoxus | ReconcileAction::PullAndMoveInMyoxus
      )
  });
  let pptx_fonts = if has_pptx {
    Some(load_pptx_import_fonts(pool, blob_storage, profile.workspace_id).await)
  } else {
    None
  };

  for action in &mut prepared.actions {
    if !matches!(
      action.source_format,
      GitSyncSourceFormat::Docx | GitSyncSourceFormat::Odt | GitSyncSourceFormat::Pptx
    ) {
      continue;
    }
    if !matches!(
      action.action,
      ReconcileAction::CreateInMyoxus | ReconcileAction::PullToMyoxus | ReconcileAction::PullAndMoveInMyoxus
    ) {
      continue;
    }

    let repo_path = action
      .repo_path
      .clone()
      .ok_or_else(|| format!("inbound Office action {} has no repository path", action.doc_id))?;
    let git_doc = doc_by_path
      .get(repo_path.as_str())
      .copied()
      .ok_or_else(|| format!("inbound Office file missing from working-tree scan: {repo_path}"))?;

    let source_format = action.source_format;
    let bytes = git_doc.bytes.clone();
    let filename = repo_path.clone();
    let pptx_font_bundle = if source_format == GitSyncSourceFormat::Pptx {
      pptx_fonts.clone()
    } else {
      None
    };

    let converted =
      tokio::task::spawn_blocking(move || convert_office_bytes(source_format, &bytes, &filename, pptx_font_bundle))
        .await
        .map_err(|error| format!("join Office import worker for {repo_path}: {error}"))?;

    match converted {
      Ok(doc) => {
        for asset in doc.assets {
          prepared.document_assets.push(PreparedDocumentAsset {
            repo_path: repo_path.clone(),
            asset,
            extracted_search_text: None,
          });
        }
        if let Some(primary_mode) = doc.primary_mode {
          prepared.primary_mode_updates.push((action.doc_id, primary_mode));
        }
        prepared
          .imported_hashes
          .insert(action.doc_id, (doc.canonical_ml_hash, git_doc.content_hash.clone()));
        let organizer_folder_ids = resolved_placements
          .get(&action.doc_id)
          .map(|placement| placement.folder_ids.clone())
          .unwrap_or_default();
        prepared.upserts.push(PreparedDocumentUpsert {
          observed_at: chrono::DateTime::from_timestamp_micros(chrono::Utc::now().timestamp_micros())
            .expect("current server timestamp"),
          doc_id: action.doc_id,
          workspace_id: profile.workspace_id,
          expected_create: matches!(action.action, ReconcileAction::CreateInMyoxus),
          title: doc.title,
          actor_user_id: profile.owner_id,
          payload: doc.yjs_binary,
          organizer_folder_ids,
          provenance: InitialDocumentProvenance {
            idempotency_key: Some(format!(
              "git-sync-import:{}:{}:{}",
              profile.id, action.sync_id, action.doc_id
            )),
            client_family: Some("git-sync".to_string()),
            client_version: None,
            client_instance_id: Some(profile.id.to_string()),
            provenance_mode: InitialDocumentProvenanceMode::ExplicitImport,
            client_created_at: None,
            client_updated_at: None,
            client_created_by: None,
            client_updated_by: None,
            historical_user_mapping_id: None,
            source_property_doc_revision: Some(repo_path),
          },
        });
      }
      Err(quarantine) => {
        warn!(
          profile_id = %profile.id,
          doc_id = %action.doc_id,
          repo_path = %repo_path,
          source_format = source_format.as_str(),
          kind = quarantine.kind.as_str(),
          reason = %quarantine.message,
          "git-sync: quarantined inbound Office document"
        );
        push_bounded_diagnostic(
          &mut prepared.diagnostics,
          repo_path,
          quarantine.kind,
          Some(git_doc.mime_result.effective_mime.clone()),
          &quarantine.message,
        );
        prepared.quarantined_doc_ids.push(action.doc_id);
        action.action = ReconcileAction::SkippedByPolicy;
        action.supersedes_file_binding_id = None;
      }
    }
  }

  Ok(())
}

/// Compute the deterministic canonical Myoxus-side content hash (`M_L`) for an
/// existing `.docx`, `.odt`, or `.pptx` document snapshot.
pub async fn compute_myoxus_office_hash(
  pool: &PgPool,
  workspace_id: Uuid,
  source_format: GitSyncSourceFormat,
  title: &str,
  yjs_payload: &[u8],
) -> Result<String, String> {
  let payload_owned = yjs_payload.to_vec();
  let title_owned = title.to_string();

  let referenced_keys: Vec<String> = match source_format {
    GitSyncSourceFormat::Docx | GitSyncSourceFormat::Odt => {
      let payload_for_keys = payload_owned.clone();
      let title_for_keys = title_owned.clone();
      tokio::task::spawn_blocking(move || {
        let mut keys = BTreeSet::new();
        if let Ok(refs) = yjs::extract_portable_asset_references(&payload_for_keys) {
          for asset in refs {
            keys.insert(asset.source_key);
          }
        }
        if let Ok(ir) = myoxus_public_render::document_from_yjs_for_editing(
          Uuid::nil(),
          Uuid::nil(),
          &title_for_keys,
          "",
          &payload_for_keys,
        ) {
          for candidate in myoxus_public_render::resolve_asset_candidates(&ir) {
            keys.insert(candidate.blob_key);
          }
        }
        keys.into_iter().collect::<Vec<_>>()
      })
      .await
      .map_err(|error| format!("extract Office asset keys: {error}"))?
    }
    GitSyncSourceFormat::Pptx => {
      let payload_for_keys = payload_owned.clone();
      tokio::task::spawn_blocking(move || {
        let deck = yjs::edgeless::read_edgeless_deck(&payload_for_keys)
          .map_err(|error| format!("decode Edgeless deck for canonical hash: {error}"))?;
        Ok::<_, String>(
          pptx::collect_referenced_blob_keys(&deck)
            .into_iter()
            .collect::<Vec<_>>(),
        )
      })
      .await
      .map_err(|error| format!("extract PPTX asset keys: {error}"))??
    }
    other => {
      return Err(format!(
        "compute_myoxus_office_hash called for non-Office format {}",
        other.as_str()
      ));
    }
  };

  let checksums = load_workspace_blob_checksums(pool, workspace_id, &referenced_keys).await?;

  tokio::task::spawn_blocking(move || match source_format {
    GitSyncSourceFormat::Docx | GitSyncSourceFormat::Odt => {
      canonical_doc_ir_hash(&payload_owned, &title_owned, &checksums)
    }
    GitSyncSourceFormat::Pptx => canonical_edgeless_deck_hash(&payload_owned, &checksums),
    other => Err(format!("unsupported Office hash format {}", other.as_str())),
  })
  .await
  .map_err(|error| format!("join Office canonical hash worker: {error}"))?
}

/// Encode an outbound Myoxus document into `.docx`, `.odt`, or `.pptx` bytes
/// using its frozen Yjs snapshot, workspace media blobs, and approved server
/// typography catalog.
pub async fn encode_outbound_office(
  ctx: &OutboundEncodeContext<'_>,
  source_format: GitSyncSourceFormat,
  action: &SyncAction,
  doc: &MyoxusDocState,
  profile: &GitSyncProfile,
) -> Result<EncodedOutboundDocument, String> {
  let snapshot_bytes = match ctx.non_markdown_snapshots.get(&doc.doc_id) {
    Some(bytes) => bytes.clone(),
    None => {
      let doc_service = DocService::new(Arc::new(SqlxDocStore::new(ctx.pool.clone())));
      doc_service
        .load
        .load_full_doc_with_revision_bounded(
          profile.workspace_id,
          doc.doc_id,
          doc_service.snapshot_ingress_max_bytes(),
        )
        .await
        .map_err(|error| {
          format!(
            "load snapshot for outbound {} {}: {error}",
            source_format.as_str(),
            doc.doc_id
          )
        })?
        .payload
    }
  };

  let blob_store = SqlxBlobStore::new(ctx.pool.clone());
  let bytes = match source_format {
    GitSyncSourceFormat::Docx | GitSyncSourceFormat::Odt => {
      let workspace_id = profile.workspace_id;
      let doc_id = doc.doc_id;
      let title = doc.title.clone();
      let captured = tokio::task::spawn_blocking(move || {
        docx::capture_export_source_from_payload(workspace_id, doc_id, &title, &snapshot_bytes)
      })
      .await
      .map_err(|error| format!("join Office export capture for {}: {error}", doc.doc_id))?
      .map_err(|error| {
        format!(
          "capture {} export source for {}: {error:?}",
          source_format.as_str(),
          doc.doc_id
        )
      })?;

      let export_source = docx::resolve_export_assets_with_ports(
        captured,
        &blob_store,
        ctx.blob_storage,
        true,
        docx::ExportReferencePresentation::default(),
      )
      .await
      .map_err(|error| {
        format!(
          "resolve {} export assets for {}: {error:?}",
          source_format.as_str(),
          doc.doc_id
        )
      })?;

      let fonts = load_docx_export_fonts(ctx.pool, Some(ctx.blob_storage), profile.workspace_id).await;
      tokio::task::spawn_blocking(move || match source_format {
        GitSyncSourceFormat::Docx => docx::encode_export(export_source, fonts).map(|exported| exported.bytes),
        GitSyncSourceFormat::Odt => docx::encode_odt_export(export_source, fonts).map(|exported| exported.bytes),
        _ => Err(ImportError::Conversion),
      })
      .await
      .map_err(|error| format!("join Office encode worker for {}: {error}", doc.doc_id))?
      .map_err(|error| {
        format!(
          "encode outbound {} for {}: {error:?}",
          source_format.as_str(),
          doc.doc_id
        )
      })?
    }
    GitSyncSourceFormat::Pptx => {
      let deck = tokio::task::spawn_blocking(move || yjs::edgeless::read_edgeless_deck(&snapshot_bytes))
        .await
        .map_err(|error| format!("join PPTX deck decode for {}: {error}", doc.doc_id))?
        .map_err(|error| format!("decode Edgeless deck for outbound PPTX {}: {error}", doc.doc_id))?;
      if deck.frames.is_empty() {
        return Err(format!(
          "cannot export PPTX for document {}: presentation has no slide frames",
          doc.doc_id
        ));
      }
      let blob_keys = pptx::collect_referenced_blob_keys(&deck);
      let extra_families = pptx::collect_referenced_font_families(&deck);
      let blobs =
        pptx::resolve_export_blobs_with_ports(profile.workspace_id, &blob_keys, &blob_store, ctx.blob_storage, true)
          .await
          .map_err(|error| format!("resolve PPTX export blobs for {}: {error}", doc.doc_id))?;
      let (fonts, embedded_fonts) =
        load_pptx_font_profile(ctx.pool, Some(ctx.blob_storage), profile.workspace_id, &extra_families).await;
      let captured = CapturedPptx {
        title: doc.title.clone(),
        deck,
      };
      tokio::task::spawn_blocking(move || {
        pptx::encode_export_with_fonts_and_limits(&captured, &blobs, &fonts, &embedded_fonts, None, None)
          .map(|exported| exported.bytes)
      })
      .await
      .map_err(|error| format!("join PPTX encode worker for {}: {error}", doc.doc_id))?
      .map_err(|error| match error {
        PptxExportError::EmptyDeck => format!("PPTX document {} has no slide frames to export", doc.doc_id),
        PptxExportError::TooLarge => format!("PPTX document {} exceeds export size limits", doc.doc_id),
        other => format!("encode outbound PPTX for {}: {other}", doc.doc_id),
      })?
    }
    other => {
      return Err(format!(
        "encode_outbound_office called for non-Office format {} on doc {}",
        other.as_str(),
        action.doc_id
      ));
    }
  };

  let git_source_hash = hex::encode(Sha256::digest(&bytes));
  debug!(
    doc_id = %doc.doc_id,
    format = source_format.as_str(),
    byte_len = bytes.len(),
    "encoded outbound Office document"
  );
  Ok(EncodedOutboundDocument {
    bytes,
    git_source_hash,
    source_blob_key_update: None,
    extracted_search_text: None,
  })
}

/// Materialize Git Office bytes (`.docx`, `.odt`, `.pptx`) during `GitWins`
/// conflict resolution, enforcing the live Admin `mime_policy` before
/// conversion or blob staging, and returning the replacement Yjs snapshot,
/// extracted media blobs, optional `primary_mode = "presentation"`, and exact
/// `(M_L, M_G)` hashes.
#[allow(clippy::too_many_arguments)]
pub async fn prepare_conflict_git_wins(
  source_format: GitSyncSourceFormat,
  store: &SqlxGitSyncStore,
  blob_storage: Option<&dyn BlobStoragePort>,
  profile: &GitSyncProfile,
  conflict: &GitSyncConflict,
  target_git_path: &str,
  git_repo: Option<&dyn GitRepositoryPort>,
  mime_policy: &MimePolicyConfig,
) -> Result<ResolvedConflictPayload, ConflictResolutionError> {
  let repo = git_repo.ok_or_else(|| {
    ConflictResolutionError::Validation(format!(
      "prepared Git repository is required to resolve {} GitWins conflict",
      source_format.as_str()
    ))
  })?;
  let bytes = repo
    .read_file_bounded(target_git_path, MAX_FILE_SIZE_BYTES)
    .await
    .map_err(|error| ConflictResolutionError::Git(format!("read Git file {target_git_path}: {error}")))?;

  let file_name = Path::new(target_git_path)
    .file_name()
    .and_then(|name| name.to_str())
    .filter(|name| !name.is_empty())
    .unwrap_or(target_git_path);
  let detected = detect_mime(&bytes, file_name, "");
  match evaluate_policy(&detected, mime_policy) {
    MimePolicyDecision::Allow => {}
    MimePolicyDecision::Warn { reason } => {
      warn!(
        conflict_id = %conflict.id,
        repo_path = %target_git_path,
        source_format = source_format.as_str(),
        effective_mime = %detected.effective_mime,
        reason = %reason,
        "git-sync Office conflict GitWins admitted under warn MIME policy"
      );
    }
    MimePolicyDecision::Deny { reason } => {
      return Err(ConflictResolutionError::Validation(reason));
    }
  }

  let git_source_hash = hex::encode(Sha256::digest(&bytes));
  let pptx_fonts = if source_format == GitSyncSourceFormat::Pptx {
    Some(load_pptx_import_fonts(&store.pool(), blob_storage, profile.workspace_id).await)
  } else {
    None
  };
  let filename = target_git_path.to_string();
  let converted =
    tokio::task::spawn_blocking(move || convert_office_bytes(source_format, &bytes, &filename, pptx_fonts))
      .await
      .map_err(|error| ConflictResolutionError::Storage(format!("join Office conflict conversion: {error}")))?
      .map_err(|quarantine| ConflictResolutionError::Validation(quarantine.message))?;

  let blobs = converted
    .assets
    .into_iter()
    .map(|asset| ResolvedConflictBlob {
      original_source: asset.metadata.original_source,
      blob_key: asset.metadata.blob_key,
      mime: asset.metadata.mime,
      size: asset.metadata.size,
      checksum: asset.metadata.checksum,
      bytes: asset.bytes,
      extracted_search_text: None,
    })
    .collect();

  Ok(ResolvedConflictPayload {
    title: converted.title,
    yjs_binary: converted.yjs_binary,
    baseline_content_hash: converted.canonical_ml_hash,
    git_source_hash,
    primary_mode: converted.primary_mode,
    source_blob_key: None,
    blobs,
  })
}

fn convert_office_bytes(
  source_format: GitSyncSourceFormat,
  bytes: &[u8],
  filename: &str,
  pptx_fonts: Option<(PptxExportFonts, Vec<Vec<u8>>)>,
) -> Result<ConvertedOfficeDoc, OfficeQuarantine> {
  match source_format {
    GitSyncSourceFormat::Docx | GitSyncSourceFormat::Odt => {
      let prepared = docx::prepare_office_with_visuals(bytes, filename, None, None).map_err(map_docx_import_error)?;
      let assets = prepared.assets_as_prepared_writes();
      let blob_checksums: BTreeMap<String, String> = assets
        .iter()
        .map(|asset| (asset.metadata.blob_key.clone(), asset.metadata.checksum.clone()))
        .collect();
      let canonical_ml_hash =
        canonical_doc_ir_hash(prepared.snapshot(), prepared.title(), &blob_checksums).map_err(|error| {
          OfficeQuarantine {
            kind: GitSyncFileDiagnosticKind::ConversionFailed,
            message: format!("failed to compute canonical Office document hash: {error}"),
          }
        })?;
      Ok(ConvertedOfficeDoc {
        title: prepared.title().to_string(),
        yjs_binary: prepared.snapshot().to_vec(),
        assets,
        canonical_ml_hash,
        primary_mode: None,
      })
    }
    GitSyncSourceFormat::Pptx => {
      let (font_profile, approved_fonts) = pptx_fonts.unwrap_or_else(|| (PptxExportFonts::default(), Vec::new()));
      let prepared = pptx::prepare_pptx_with_fonts(bytes, filename, &font_profile, &approved_fonts)
        .map_err(map_pptx_import_error)?;
      let assets: Vec<PreparedMarkdownAssetWrite> = prepared
        .assets()
        .iter()
        .map(|asset| PreparedMarkdownAssetWrite {
          metadata: MaterializedMarkdownAsset {
            original_source: asset.key.clone(),
            blob_key: asset.key.clone(),
            mime: asset.mime.to_string(),
            size: asset.bytes.len(),
            checksum: asset.checksum.clone(),
          },
          bytes: asset.bytes.clone(),
        })
        .collect();
      let blob_checksums: BTreeMap<String, String> = assets
        .iter()
        .map(|asset| (asset.metadata.blob_key.clone(), asset.metadata.checksum.clone()))
        .collect();
      let canonical_ml_hash =
        canonical_edgeless_deck_hash(prepared.snapshot(), &blob_checksums).map_err(|error| OfficeQuarantine {
          kind: GitSyncFileDiagnosticKind::ConversionFailed,
          message: format!("failed to compute canonical presentation hash: {error}"),
        })?;
      Ok(ConvertedOfficeDoc {
        title: prepared.title().to_string(),
        yjs_binary: prepared.snapshot().to_vec(),
        assets,
        canonical_ml_hash,
        primary_mode: Some("presentation".to_string()),
      })
    }
    other => Err(OfficeQuarantine {
      kind: GitSyncFileDiagnosticKind::ConversionFailed,
      message: format!("unsupported Office codec format {}", other.as_str()),
    }),
  }
}

fn map_docx_import_error(error: ImportError) -> OfficeQuarantine {
  match error {
    ImportError::PasswordRequired | ImportError::InvalidPassword => OfficeQuarantine {
      kind: GitSyncFileDiagnosticKind::PasswordProtected,
      message: "Password-protected Office document skipped; remove encryption or use Attachment Page mode".to_string(),
    },
    ImportError::TooLarge => OfficeQuarantine {
      kind: GitSyncFileDiagnosticKind::SizeLimitExceeded,
      message: "Office document exceeds server conversion limits".to_string(),
    },
    ImportError::Empty => OfficeQuarantine {
      kind: GitSyncFileDiagnosticKind::ConversionFailed,
      message: "Office document contains no readable content".to_string(),
    },
    ImportError::Invalid => OfficeQuarantine {
      kind: GitSyncFileDiagnosticKind::ConversionFailed,
      message: "Office document is malformed or unreadable".to_string(),
    },
    ImportError::Conversion | ImportError::Storage(_) => OfficeQuarantine {
      kind: GitSyncFileDiagnosticKind::ConversionFailed,
      message: "Office document conversion failed".to_string(),
    },
  }
}

fn map_pptx_import_error(error: PptxImportError) -> OfficeQuarantine {
  match error {
    PptxImportError::Encrypted => OfficeQuarantine {
      kind: GitSyncFileDiagnosticKind::PasswordProtected,
      message: "Password-protected PowerPoint presentation skipped; remove encryption or use Attachment Page mode"
        .to_string(),
    },
    PptxImportError::TooLarge => OfficeQuarantine {
      kind: GitSyncFileDiagnosticKind::SizeLimitExceeded,
      message: "PowerPoint presentation exceeds server conversion limits".to_string(),
    },
    PptxImportError::Empty => OfficeQuarantine {
      kind: GitSyncFileDiagnosticKind::ConversionFailed,
      message: "PowerPoint presentation contains no slides".to_string(),
    },
    PptxImportError::Invalid => OfficeQuarantine {
      kind: GitSyncFileDiagnosticKind::ConversionFailed,
      message: "PowerPoint presentation is malformed or unreadable".to_string(),
    },
    PptxImportError::Conversion | PptxImportError::Storage(_) => OfficeQuarantine {
      kind: GitSyncFileDiagnosticKind::ConversionFailed,
      message: "PowerPoint presentation conversion failed".to_string(),
    },
  }
}

fn default_docx_export_fonts() -> ExportFonts {
  ExportFonts {
    assets: Vec::new(),
    body: "Inter".to_string(),
    heading: "Inter".to_string(),
    mono: "JetBrains Mono".to_string(),
    visuals: None,
    typography: BTreeMap::new(),
    table_fill: None,
    table_ink: None,
    table_rule: None,
    colors: BTreeMap::new(),
  }
}

/// Pool-based DOCX/ODT typography & approved font loader usable by both the API
/// server and background worker without requiring `ApiState`.
async fn load_docx_export_fonts(
  pool: &PgPool,
  blob_storage: Option<&dyn BlobStoragePort>,
  workspace_id: Uuid,
) -> ExportFonts {
  let Ok(profile) = myoxus_infrastructure::branding::load_effective_theme_profile(pool, Some(workspace_id)).await
  else {
    return default_docx_export_fonts();
  };

  let mut body = "Inter".to_string();
  let mut heading = "Inter".to_string();
  let mut mono = "JetBrains Mono".to_string();
  for (role, slot) in [("body", &mut body), ("heading", &mut heading), ("mono", &mut mono)] {
    if let Some(style) = profile
      .theme
      .typography_styles
      .iter()
      .find(|style| style.pdf_role.as_deref() == Some(role))
      && !style.font_family.trim().is_empty()
    {
      *slot = style.font_family.clone();
    }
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
      && let Ok(projected) = myoxus_infrastructure::pdf_export::theme::resolve_pdf_typography_role("body", Some(style))
    {
      typography.insert(
        word_style.to_string(),
        ExportTypography {
          family: style.font_family.clone(),
          style: projected,
        },
      );
    }
  }

  let mode = "light";
  let (table_fill, table_ink, table_rule, colors) = match profile.theme.colors.get(mode) {
    Some(palette) => {
      let fill = palette.get("background-code-block").cloned();
      let ink = fill
        .as_deref()
        .map(myoxus_domain::color::adaptive_foreground)
        .map(str::to_owned);
      let rule = palette.get("rule").cloned();
      let doc_colors = myoxus_infrastructure::pdf_export::theme::document_color_values(palette, mode);
      (fill, ink, rule, doc_colors)
    }
    None => (None, None, None, BTreeMap::new()),
  };

  let mut requested = BTreeSet::from([body.clone(), heading.clone(), mono.clone()]);
  requested.extend(typography.values().map(|style| style.family.clone()));
  let (assets, aliases) = load_approved_font_assets(pool, blob_storage, &requested).await;
  if let Some(alias) = aliases.get(&body) {
    body = alias.clone();
  }
  if let Some(alias) = aliases.get(&heading) {
    heading = alias.clone();
  }
  if let Some(alias) = aliases.get(&mono) {
    mono = alias.clone();
  }
  for style in typography.values_mut() {
    if let Some(alias) = aliases.get(&style.family) {
      style.family = alias.clone();
    }
  }

  ExportFonts {
    assets,
    body,
    heading,
    mono,
    visuals: None,
    typography,
    table_fill,
    table_ink,
    table_rule,
    colors,
  }
}

/// Pool-based PPTX import font loader usable by both the API server and worker.
async fn load_pptx_import_fonts(
  pool: &PgPool,
  blob_storage: Option<&dyn BlobStoragePort>,
  workspace_id: Uuid,
) -> (PptxExportFonts, Vec<Vec<u8>>) {
  let (fonts, embedded) = load_pptx_font_profile(pool, blob_storage, workspace_id, &BTreeSet::new()).await;
  let blobs = embedded.into_iter().map(|font| (*font.data).clone()).collect();
  (fonts, blobs)
}

/// Pool-based PPTX export font loader matching `handlers/docx.rs` without
/// requiring `ApiState`.
async fn load_pptx_font_profile(
  pool: &PgPool,
  blob_storage: Option<&dyn BlobStoragePort>,
  workspace_id: Uuid,
  extra_families: &BTreeSet<String>,
) -> (PptxExportFonts, Vec<FontToEmbed>) {
  let Ok(profile) = myoxus_infrastructure::branding::load_effective_theme_profile(pool, Some(workspace_id)).await
  else {
    return (PptxExportFonts::default(), Vec::new());
  };

  let mut body = "Inter".to_string();
  let mut heading = "Inter".to_string();
  let mut mono = "JetBrains Mono".to_string();
  let mut requested = BTreeSet::new();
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

  let catalog = myoxus_infrastructure::branding::list_font_families(pool, true)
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

  let (embedded, aliases) = load_approved_font_assets(pool, blob_storage, &requested).await;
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
    PptxExportFonts {
      heading,
      body,
      mono,
      available,
    },
    embedded,
  )
}

/// Resolve static approved TTF/OTF faces from bundled files or workspace blob
/// storage, enforcing SHA-256 verification and `max_document_bytes` bounds.
async fn load_approved_font_assets(
  pool: &PgPool,
  blob_storage: Option<&dyn BlobStoragePort>,
  requested: &BTreeSet<String>,
) -> (Vec<FontToEmbed>, BTreeMap<String, String>) {
  let Ok(catalog) = myoxus_infrastructure::branding::list_font_families(pool, true).await else {
    return (Vec::new(), BTreeMap::new());
  };
  let mut fonts = Vec::new();
  let mut aliases = BTreeMap::new();
  let mut loaded = BTreeMap::<String, Arc<Vec<u8>>>::new();
  let mut total = 0usize;
  let max_bytes = myoxus_workspace_import::WorkspaceImportLimits::default().max_document_bytes;

  for name in requested {
    let Some(family) = catalog
      .iter()
      .find(|f| (&f.display_name == name || &f.css_family == name) && f.license_status == "approved")
    else {
      continue;
    };
    for italic in [false, true] {
      for bold in [false, true] {
        let weight: i32 = if bold { 700 } else { 400 };
        let Some(asset) = family
          .assets
          .iter()
          .filter(|a| a.usage == "pdf" && matches!(a.format.as_str(), "ttf" | "otf") && (a.style != "normal") == italic)
          .min_by_key(|a| ((a.weight_default - weight).abs(), a.asset_key.as_str()))
        else {
          continue;
        };
        let data = if let Some(bytes) = loaded.get(&asset.sha256) {
          bytes.clone()
        } else {
          let bytes = if family.source == "bundled" {
            if asset.asset_key.contains(['/', '\\']) || asset.asset_key.contains("..") {
              continue;
            }
            let remaining = max_bytes.saturating_sub(total as u64);
            if remaining == 0 {
              return (fonts, aliases);
            }
            let font_path = crate::handlers::fonts::bundled_fonts_dir().join(&asset.asset_key);
            let Ok(meta) = tokio::fs::metadata(&font_path).await else {
              continue;
            };
            if meta.len() > remaining {
              continue;
            }
            let Ok(bytes) = tokio::fs::read(&font_path).await else {
              continue;
            };
            bytes
          } else {
            let Some(storage) = blob_storage else {
              continue;
            };
            let remaining = max_bytes.saturating_sub(total as u64);
            if remaining == 0 {
              return (fonts, aliases);
            }
            let Ok(blob) = storage.read_blob_bounded(&asset.asset_key, remaining).await else {
              continue;
            };
            blob.data.to_vec()
          };
          if hex::encode(Sha256::digest(&bytes)) != asset.sha256 {
            continue;
          }
          let Some(next_total) = total.checked_add(bytes.len()) else {
            return (fonts, aliases);
          };
          if next_total as u64 > max_bytes {
            return (fonts, aliases);
          }
          total = next_total;
          let bytes = Arc::new(bytes);
          loaded.insert(asset.sha256.clone(), bytes.clone());
          bytes
        };
        let Ok(metadata) = myoxus_application::pdf_export::font_validator::validate_font_bytes(&data) else {
          continue;
        };
        if bold && metadata.weight < 600 {
          continue;
        }
        aliases
          .entry(name.clone())
          .or_insert_with(|| metadata.family_name.clone());
        fonts.push(FontToEmbed {
          name: metadata.family_name,
          bold,
          italic,
          data,
        });
      }
    }
  }
  (fonts, aliases)
}
