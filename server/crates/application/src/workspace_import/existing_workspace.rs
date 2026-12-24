// SPDX-License-Identifier: AGPL-3.0-or-later
//! Mode (a) OKF v0.3 bundle import into an existing active workspace / target
//! folder.
//!
//! Execution follows a strict 3-phase boundary:
//! 1. **Off-TX preparation:** validate live-TX caps (2,000 docs / 512 MiB),
//!    pre-upload deduplicated blobs under fresh import-scoped keys tracked as
//!    `asset` compensations (invisible until the catalog commits), and build
//!    every Yjs document snapshot, native metadata hint, tag name-merge plan,
//!    and Organizer placement batch off-TX.
//! 2. **Single PostgreSQL transaction:** acquire locks in global order
//!    (`workspace_imports` -> `workspaces` -> `workspace_document_first_create_lock_key`
//!    if Organizer is absent -> `{root, organizer}` ascending UUID), re-verify
//!    permissions and blob quota (`verify_operation_blob_quota`), write all
//!    product rows/catalogs/overviews/tags/CRDT updates/outbox events, and
//!    transition `workspace_imports` to `succeeded` without ever touching
//!    `workspaces.lifecycle_state` or `workspace_memberships`.
//! 3. **Post-commit invalidation:** invalidate `QuotaCache` usage and refresh
//!    materialized workspace tag projections (`WorkspaceTagService`).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use myoxus_domain::entities::DocKind;
use myoxus_domain::ids::{UserId, WorkspaceId, WorkspaceImportId};
use myoxus_domain::permission::WorkspaceAction;
use myoxus_domain::workspace_content_operation::{WorkspaceContentResourceKind, WorkspaceContentResourceRef};
use myoxus_domain::workspace_import::{
  WorkspaceImportCompensationKind, WorkspaceImportPlacementMode, WorkspaceImportProgressStage, WorkspaceImportRecord,
  WorkspaceImportTargetMode,
};
use myoxus_workspace_import::{WorkspaceDecoder, WorkspaceImportFormat};
use serde_json::Value;
use uuid::Uuid;

use crate::auth::{AuthError, AuthResult};
use crate::markdown::AuthorizedMarkdownDocument;
use crate::organizer::{
  ImportOrganizerDocLinkSpec, ImportOrganizerFolderSpec, ImportOrganizerPlacementInput, OrganizerService,
};
use crate::permission::{AccessController, WorkspaceResource};
use crate::ports::blob_service::{OperationBlobMaterialization, OperationBlobOwnership};

use super::okf::{
  MAX_EXISTING_WORKSPACE_IMPORT_BYTES, MAX_EXISTING_WORKSPACE_IMPORT_DOCS, OkfBundlePlan, OkfNativeMetadataHints,
  OkfPlanningContext,
};
use super::{WorkspaceImportPolicy, WorkspaceImportService, build_id_mappings, build_preview_with_context, target_id};

/// One prepared document ready for atomic single-TX insertion in Mode (a).
#[derive(Debug, Clone)]
pub struct ExistingWorkspaceImportDoc {
  pub doc_id: Uuid,
  pub title: String,
  pub doc_kind: DocKind,
  pub yjs_update: Vec<u8>,
  pub meta: Value,
  pub native_metadata: OkfNativeMetadataHints,
  pub tag_names: Vec<String>,
}

/// One overview binding to create inside `workspace_overview_documents`.
#[derive(Debug, Clone)]
pub struct ExistingWorkspaceOverviewBinding {
  pub folder_id: Option<String>,
  pub doc_id: Uuid,
}

/// Tag name-merge entry planned off-TX and resolved against live
/// `workspace_tags` inside the single commit transaction.
#[derive(Debug, Clone)]
pub struct ExistingWorkspaceTagMergeSpec {
  pub name: String,
  pub fallback_id: Uuid,
  pub color_role: String,
}

/// Complete off-TX prepared commit payload handed to
/// `WorkspaceImportRepository::commit_existing_workspace_import`.
#[derive(Debug, Clone)]
pub struct ExistingWorkspaceImportCommitBatch {
  pub import_id: WorkspaceImportId,
  pub actor_id: UserId,
  pub target_workspace_id: WorkspaceId,
  pub documents: Vec<ExistingWorkspaceImportDoc>,
  pub blob_proofs: Vec<OperationBlobMaterialization>,
  pub overviews: Vec<ExistingWorkspaceOverviewBinding>,
  pub root_overview_doc_id: Option<String>,
  pub tag_specs: Vec<ExistingWorkspaceTagMergeSpec>,
  pub organizer_placement: ImportOrganizerPlacementInput,
  pub requires_organize_update: bool,
  pub requires_blobs_write: bool,
  pub requires_settings_update: bool,
}

/// Post-commit summary returned by `commit_existing_workspace_import` for
/// cache/tag invalidation outside PostgreSQL.
#[derive(Debug, Clone)]
pub struct ExistingWorkspaceImportCommitResult {
  pub record: WorkspaceImportRecord,
  pub touched_tag_ids: Vec<Uuid>,
  pub imported_doc_count: usize,
  pub imported_asset_count: usize,
}

impl WorkspaceImportService {
  /// Gather authorized live-workspace context for Mode (a) preview and apply.
  /// Enforces actor workspace membership/permissions, active workspace state,
  /// and target folder existence before decoding or planning.
  pub(super) async fn load_existing_workspace_context(
    &self,
    record: &WorkspaceImportRecord,
  ) -> AuthResult<OkfPlanningContext> {
    if record.target_mode != WorkspaceImportTargetMode::ExistingWorkspace {
      return Ok(OkfPlanningContext::default());
    }
    let workspace_id = record
      .target_workspace_id
      .ok_or_else(|| AuthError::InvalidInput("existing-workspace OKF import requires targetWorkspaceId".to_string()))?;

    let workspace = self
      .workspaces
      .get_workspace(workspace_id)
      .await?
      .ok_or_else(|| AuthError::NotFound("workspace".to_string()))?;
    if workspace.deleted_at.is_some() {
      return Err(AuthError::NotFound("workspace".to_string()));
    }

    if let Some(permissions) = &self.permissions {
      let resource = WorkspaceResource {
        user_id: record.actor_id,
        workspace_id,
      };
      permissions.assert(&resource, WorkspaceAction::CreateDoc).await?;
      if record.placement_mode == WorkspaceImportPlacementMode::NewSubfolder || record.target_folder_id.is_some() {
        permissions.assert(&resource, WorkspaceAction::OrganizeUpdate).await?;
      }
    }

    if let Some(target_folder_id) = record.target_folder_id.as_deref() {
      let organizer = OrganizerService::new(self.documents.clone());
      let snapshot = organizer
        .snapshot(workspace_id)
        .await
        .map_err(|error| AuthError::InvalidInput(format!("target folder cannot be verified: {error}")))?;
      if snapshot.folder(target_folder_id).is_none() {
        return Err(AuthError::NotFound("target folder".to_string()));
      }
    }

    // Load strictly authorized existing `OrdinaryContent` docs so same-workspace
    // `myoxus://{target_ws}/{external_id}` links resolve without leaking titles
    // or identities of unreadable docs.
    let mut existing_authorized_docs = Vec::new();
    let live_docs = self
      .documents
      .list_content_docs_in_workspace(workspace_id, 10_000)
      .await
      .unwrap_or_default()
      .into_iter()
      .filter(|doc| {
        !doc.is_workspace_root && !doc.blocked && doc.deleted_at.is_none() && doc.doc_kind == DocKind::Content
      })
      .collect::<Vec<_>>();
    if let Some(permissions) = &self.permissions {
      let all_ids: Vec<Uuid> = live_docs.iter().map(|doc| doc.id).collect();
      let readable = permissions
        .readable_doc_ids(record.actor_id, workspace_id, &all_ids)
        .await
        .unwrap_or_default();
      for doc in live_docs {
        if readable.contains(&doc.id) {
          existing_authorized_docs.push(AuthorizedMarkdownDocument {
            external_id: doc.external_id,
            title: doc.title,
          });
        }
      }
    } else {
      for doc in live_docs {
        existing_authorized_docs.push(AuthorizedMarkdownDocument {
          external_id: doc.external_id,
          title: doc.title,
        });
      }
    }

    let target_slot_has_existing_overview = if record.placement_mode == WorkspaceImportPlacementMode::Direct {
      self
        .repository
        .has_live_overview_for_slot(workspace_id, record.target_folder_id.as_deref())
        .await?
    } else {
      false
    };

    Ok(OkfPlanningContext {
      existing_authorized_docs,
      target_slot_has_existing_overview,
    })
  }

  /// Execute Mode (a) existing-workspace OKF bundle import across its 3 phases.
  #[tracing::instrument(skip(self, record, staged_path), fields(import_id = %record.id, actor_id = %record.actor_id))]
  pub(super) async fn run_existing_workspace_okf_apply(
    &self,
    record: WorkspaceImportRecord,
    staged_path: &Path,
    policy: WorkspaceImportPolicy,
  ) -> AuthResult<WorkspaceImportRecord> {
    let target_workspace_id = record
      .target_workspace_id
      .ok_or_else(|| AuthError::InvalidInput("existing-workspace OKF import requires targetWorkspaceId".to_string()))?;

    let context = self.load_existing_workspace_context(&record).await?;
    let decoder = WorkspaceDecoder::new(policy.limits);
    self
      .repository
      .update_progress(record.id, WorkspaceImportProgressStage::DocumentDecode, 0, 1)
      .await?;
    let decoded = match decoder.decode_path_as(staged_path, Some(WorkspaceImportFormat::OkfBundle)) {
      Ok(decoded) => decoded,
      Err(diagnostic) => {
        return self
          .repository
          .mark_failed(record.id, diagnostic.code.as_str(), &diagnostic.message, false)
          .await;
      }
    };
    self
      .repository
      .update_progress(record.id, WorkspaceImportProgressStage::DocumentDecode, 1, 1)
      .await?;

    self
      .repository
      .update_progress(record.id, WorkspaceImportProgressStage::AssetPlanning, 1, 1)
      .await?;
    self
      .repository
      .update_progress(record.id, WorkspaceImportProgressStage::DatabasePlanning, 1, 1)
      .await?;

    let database_plan = crate::database::plan_fresh_workspace_legacy_database_migration(record.id, &[], policy.limits);
    let preview = build_preview_with_context(&record, &decoded, database_plan.clone(), &context);
    let stored_preview = record
      .preview
      .as_ref()
      .ok_or_else(|| AuthError::InvalidInput("workspace import has no durable preview".to_string()))?;
    let expected_target_plan =
      serde_json::to_value(&preview.target_plan).map_err(|error| AuthError::Storage(error.to_string()))?;
    if !preview.apply_allowed
      || stored_preview.get("sourceHash") != Some(&Value::String(record.source_hash.clone()))
      || stored_preview.get("configFingerprint") != Some(&Value::String(record.config_fingerprint.clone()))
      || stored_preview.get("planFingerprint") != Some(&Value::String(preview.plan_fingerprint.clone()))
      || stored_preview.get("targetPlan") != Some(&expected_target_plan)
    {
      return Err(AuthError::InvalidInput(
        "workspace import preview is stale or blocks apply".to_string(),
      ));
    }

    let okf_plan = preview
      .target_plan
      .okf
      .as_ref()
      .ok_or_else(|| AuthError::Storage("OKF bundle plan is missing".to_string()))?;

    enforce_existing_workspace_caps(okf_plan)?;

    // Check fine-grained permissions up front (re-verified inside the TX).
    let requires_blobs_write = !okf_plan.assets.is_empty();
    let requires_organize_update = !okf_plan.folders.is_empty()
      || okf_plan.documents.iter().any(|doc| doc.organizer_folder_id.is_some())
      || okf_plan.existing_folder_overview.is_some();
    let requires_settings_update = okf_plan.root_overview_doc_id.is_some();
    if let Some(permissions) = &self.permissions {
      let resource = WorkspaceResource {
        user_id: record.actor_id,
        workspace_id: target_workspace_id,
      };
      permissions.assert(&resource, WorkspaceAction::CreateDoc).await?;
      if requires_organize_update {
        permissions.assert(&resource, WorkspaceAction::OrganizeUpdate).await?;
      }
      if requires_blobs_write {
        permissions.assert(&resource, WorkspaceAction::BlobsWrite).await?;
      }
      if requires_settings_update {
        permissions.assert(&resource, WorkspaceAction::SettingsUpdate).await?;
      }
    }

    let mappings = build_id_mappings(record.id, &decoded, &database_plan, &preview.target_plan);
    self.repository.upsert_id_mappings(&mappings).await?;

    // Phase 1: Single-pass streaming asset extraction + uncommitted blob staging
    // tracked via durable `asset` compensations.
    let mut representative_keys_by_asset_id: HashMap<Uuid, (&str, u64, &str)> = HashMap::new();
    let mut aliases_by_asset_id: HashMap<Uuid, Vec<&str>> = HashMap::new();
    for asset in &okf_plan.assets {
      representative_keys_by_asset_id.entry(asset.target_asset_id).or_insert((
        asset.source_path.as_str(),
        asset.size_bytes,
        asset.content_hash.as_str(),
      ));
      aliases_by_asset_id
        .entry(asset.target_asset_id)
        .or_default()
        .push(asset.source_path.as_str());
    }
    for aliases in aliases_by_asset_id.values_mut() {
      aliases.sort_unstable();
      aliases.dedup();
    }
    let unique_count = representative_keys_by_asset_id.len();
    self
      .repository
      .update_progress(
        record.id,
        WorkspaceImportProgressStage::TargetCreation,
        0,
        unique_count.max(1) as i64,
      )
      .await?;

    let mut asset_replacements: HashMap<String, String> = HashMap::new();
    let mut blob_proofs: Vec<OperationBlobMaterialization> = Vec::with_capacity(unique_count);
    let doc_payload_bytes = okf_plan
      .documents
      .iter()
      .fold(0_u64, |acc, doc| acc.saturating_add(doc.prepared_yjs.len() as u64));
    let mut sanitized_blob_bytes = 0_u64;
    if !representative_keys_by_asset_id.is_empty() {
      let requested_keys: HashSet<String> = representative_keys_by_asset_id
        .values()
        .map(|(source_path, _, _)| (*source_path).to_string())
        .collect();
      let temp_dir = tempfile::tempdir().map_err(|error| AuthError::Storage(error.to_string()))?;
      let extracted = decoder
        .extract_validated_assets_as(
          staged_path,
          Some(WorkspaceImportFormat::OkfBundle),
          temp_dir.path(),
          &requested_keys,
        )
        .map_err(super::diagnostic_error)?;
      let extracted_by_key: HashMap<&str, &myoxus_workspace_import::ExtractedArchiveAsset> =
        extracted.iter().map(|item| (item.source_key.as_str(), item)).collect();

      let mut sorted_unique: Vec<(Uuid, &str, u64, &str)> = representative_keys_by_asset_id
        .into_iter()
        .map(|(id, (path, size, hash))| (id, path, size, hash))
        .collect();
      sorted_unique.sort_by(|left, right| left.1.cmp(right.1));

      for (idx, (target_asset_id, source_path, expected_size, expected_hash)) in sorted_unique.into_iter().enumerate() {
        let Some(item) = extracted_by_key.get(source_path) else {
          return Err(AuthError::InvalidInput(
            "OKF bundle asset missing during single-pass extraction".to_string(),
          ));
        };
        if item.size_bytes != expected_size || item.content_hash != expected_hash {
          return Err(AuthError::InvalidInput(
            "workspace import asset fingerprint changed after preview".to_string(),
          ));
        }
        let fallback_aliases = [source_path];
        let alias_paths = aliases_by_asset_id
          .get(&target_asset_id)
          .map(Vec::as_slice)
          .unwrap_or(&fallback_aliases);
        let validated = super::validate_and_sanitize_staged_asset(
          &item.path,
          alias_paths,
          item.size_bytes,
          &item.content_hash,
          &policy,
        )?;
        sanitized_blob_bytes = sanitized_blob_bytes.saturating_add(validated.size_bytes);
        if doc_payload_bytes.saturating_add(sanitized_blob_bytes) > MAX_EXISTING_WORKSPACE_IMPORT_BYTES {
          return Err(AuthError::InvalidInput(format!(
            "MIX_WORKSPACE_IMPORT_UPLOAD_LIMIT: existing-workspace OKF import exceeds {MAX_EXISTING_WORKSPACE_IMPORT_BYTES} bytes after asset sanitization"
          )));
        }
        let blob_key = target_asset_id.to_string();
        // Record durable compensation BEFORE writing bytes to object storage.
        self
          .repository
          .append_compensation(
            record.id,
            1_000 + idx as i64,
            WorkspaceImportCompensationKind::Asset,
            &format!("{target_workspace_id}:{blob_key}"),
          )
          .await?;
        let object_key = self
          .blobs
          .stage_uncommitted_blob_from_path(
            target_workspace_id,
            &blob_key,
            item.path.clone(),
            validated.size_bytes,
            &validated.mime,
          )
          .await?;
        let resource =
          WorkspaceContentResourceRef::new(target_workspace_id, WorkspaceContentResourceKind::Blob, &blob_key)
            .map_err(|error| AuthError::InvalidInput(error.to_string()))?;
        blob_proofs.push(OperationBlobMaterialization {
          operation_id: record.id,
          resource,
          object_key,
          sha256: validated.content_hash,
          size_bytes: validated.size_bytes,
          content_type: validated.mime,
          ownership: OperationBlobOwnership::OperationOwned,
        });
        self
          .repository
          .update_progress(
            record.id,
            WorkspaceImportProgressStage::TargetCreation,
            idx as i64 + 1,
            unique_count.max(1) as i64,
          )
          .await?;
        self.ensure_not_cancelled(record.id).await?;
      }
    } else {
      self
        .repository
        .update_progress(record.id, WorkspaceImportProgressStage::TargetCreation, 1, 1)
        .await?;
    }

    // Register every asset source path (both raw and percent-encoded + aliases)
    // so image sourceIds rewrite cleanly to their deduplicated blob key.
    for asset in &okf_plan.assets {
      let blob_key = asset.target_asset_id.to_string();
      asset_replacements.insert(asset.source_path.clone(), blob_key.clone());
      let encoded = asset
        .source_path
        .split('/')
        .map(|segment| urlencoding::encode(segment).into_owned())
        .collect::<Vec<_>>()
        .join("/");
      asset_replacements.insert(encoded, blob_key.clone());
      for alias in myoxus_workspace_import::asset_aliases(&asset.source_path) {
        asset_replacements.insert(alias, blob_key.clone());
      }
    }

    // Build all Yjs snapshots & metadata off-TX.
    let doc_total = okf_plan.documents.len().max(1) as i64;
    self
      .repository
      .update_progress(
        record.id,
        WorkspaceImportProgressStage::DocumentMaterialization,
        0,
        doc_total,
      )
      .await?;

    let mut prepared_docs = Vec::with_capacity(okf_plan.documents.len());
    let mut overviews = Vec::new();
    for (idx, planned) in okf_plan.documents.iter().enumerate() {
      if planned.prepared_yjs.is_empty() {
        return Err(AuthError::Storage(
          "OKF bundle document Yjs preparation is missing".to_string(),
        ));
      }
      let rewritten = yjs::rewrite_snapshot_resource_uris(&planned.prepared_yjs, &asset_replacements)
        .map_err(AuthError::InvalidInput)?;
      let editable = self.documents.prepare_editable_document_copy(rewritten).await?;
      let meta = match (&planned.doc_kind, &planned.okf_meta) {
        (DocKind::Content, Some(okf_value)) => serde_json::json!({
          "mode": "page",
          "okf": okf_value,
        }),
        _ => serde_json::json!({
          "mode": "page",
        }),
      };
      if planned.doc_kind == DocKind::Overview {
        overviews.push(ExistingWorkspaceOverviewBinding {
          folder_id: planned.overview_folder_id.clone(),
          doc_id: planned.target_document_id,
        });
      }
      prepared_docs.push(ExistingWorkspaceImportDoc {
        doc_id: planned.target_document_id,
        title: planned.display_title.clone(),
        doc_kind: planned.doc_kind,
        yjs_update: editable,
        meta,
        native_metadata: planned.native_metadata.clone(),
        tag_names: planned.tags.clone(),
      });
      self
        .repository
        .update_progress(
          record.id,
          WorkspaceImportProgressStage::DocumentMaterialization,
          idx as i64 + 1,
          doc_total,
        )
        .await?;
      self.ensure_not_cancelled(record.id).await?;
    }

    let tag_specs: Vec<ExistingWorkspaceTagMergeSpec> = okf_plan
      .labels
      .iter()
      .map(|label| ExistingWorkspaceTagMergeSpec {
        name: label.name.clone(),
        fallback_id: target_id(record.id, "tag", &label.name.to_lowercase()),
        color_role: "tag.grey".to_string(),
      })
      .collect();

    let organizer_placement = build_organizer_placement_input(record.id, okf_plan);

    self
      .repository
      .update_progress(record.id, WorkspaceImportProgressStage::ReferenceRewrite, 1, 1)
      .await?;
    self
      .repository
      .update_progress(record.id, WorkspaceImportProgressStage::FinalValidation, 1, 1)
      .await?;
    self.ensure_not_cancelled(record.id).await?;
    self
      .repository
      .update_progress(record.id, WorkspaceImportProgressStage::Publication, 0, 1)
      .await?;

    // Phase 2: Atomic single-TX commit.
    let commit_batch = ExistingWorkspaceImportCommitBatch {
      import_id: record.id,
      actor_id: record.actor_id,
      target_workspace_id,
      documents: prepared_docs,
      blob_proofs,
      overviews,
      root_overview_doc_id: okf_plan.root_overview_doc_id.map(|id| id.to_string()),
      tag_specs,
      organizer_placement,
      requires_organize_update,
      requires_blobs_write,
      requires_settings_update,
    };
    let committed = self.repository.commit_existing_workspace_import(commit_batch).await?;

    // Phase 3: Post-commit cache & tag projection refresh.
    if let Some(invalidator) = &self.quota_invalidator {
      invalidator.invalidate_usage(target_workspace_id).await;
    }
    if !committed.touched_tag_ids.is_empty()
      && let Some(tag_service) = &self.tags
      && let Err(error) = tag_service
        .refresh_workspace_content_tags(target_workspace_id, &committed.touched_tag_ids)
        .await
    {
      tracing::warn!(
        import_id = %record.id,
        workspace_id = %target_workspace_id,
        error = %error,
        "post-commit OKF workspace tag projection refresh failed"
      );
    }

    tracing::info!(
      import_id = %record.id,
      workspace_id = %target_workspace_id,
      docs = committed.imported_doc_count,
      assets = committed.imported_asset_count,
      "existing-workspace OKF bundle import committed"
    );
    for (metric, count) in [
      (
        "workspace_import_migrated_documents_total",
        committed.imported_doc_count,
      ),
      ("workspace_import_migrated_assets_total", committed.imported_asset_count),
    ] {
      self.record_metric(metric, &[], count as f64);
    }
    if let Err(error) = self.delete_staging_parts(record.id).await {
      tracing::warn!(
        import_id = %record.id,
        error = %error,
        "workspace import staging cleanup deferred to retention"
      );
    }
    Ok(committed.record)
  }
}

pub(super) fn build_organizer_placement_input(
  import_id: WorkspaceImportId,
  plan: &OkfBundlePlan,
) -> ImportOrganizerPlacementInput {
  let folders = plan
    .folders
    .iter()
    .map(|folder| ImportOrganizerFolderSpec {
      id: folder.target_folder_id.clone(),
      parent_id: folder.parent_folder_id.clone(),
      name: folder.name.clone(),
      overview_doc_external_id: folder.overview_doc_id.map(|id| id.to_string()),
    })
    .collect();
  let links = plan
    .documents
    .iter()
    .filter(|doc| doc.doc_kind == DocKind::Content)
    .filter_map(|doc| {
      let folder_id = doc.organizer_folder_id.as_ref()?;
      Some(ImportOrganizerDocLinkSpec {
        entry_id: target_id(import_id, "organizer-link", &doc.source_path).to_string(),
        folder_id: folder_id.clone(),
        doc_external_id: doc.target_document_id.to_string(),
      })
    })
    .collect();
  let existing_folder_overview = plan
    .existing_folder_overview
    .as_ref()
    .map(|(folder_id, doc_id)| (folder_id.clone(), doc_id.to_string()));
  ImportOrganizerPlacementInput {
    target_folder_id: plan.target_folder_id.clone(),
    folders,
    links,
    existing_folder_overview,
  }
}

fn enforce_existing_workspace_caps(plan: &OkfBundlePlan) -> AuthResult<()> {
  if plan.documents.len() > MAX_EXISTING_WORKSPACE_IMPORT_DOCS {
    return Err(AuthError::InvalidInput(format!(
      "MIX_WORKSPACE_IMPORT_UPLOAD_LIMIT: existing-workspace OKF import exceeds {MAX_EXISTING_WORKSPACE_IMPORT_DOCS} documents"
    )));
  }
  let mut total_bytes = 0_u64;
  for doc in &plan.documents {
    total_bytes = total_bytes.saturating_add(doc.prepared_yjs.len() as u64);
  }
  let mut seen_hashes = HashSet::new();
  for asset in &plan.assets {
    if seen_hashes.insert(asset.content_hash.as_str()) {
      total_bytes = total_bytes.saturating_add(asset.size_bytes);
    }
  }
  if total_bytes > MAX_EXISTING_WORKSPACE_IMPORT_BYTES {
    return Err(AuthError::InvalidInput(format!(
      "MIX_WORKSPACE_IMPORT_UPLOAD_LIMIT: existing-workspace OKF import exceeds {MAX_EXISTING_WORKSPACE_IMPORT_BYTES} bytes"
    )));
  }
  Ok(())
}
