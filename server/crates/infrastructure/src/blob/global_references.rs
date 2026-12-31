// SPDX-License-Identifier: AGPL-3.0-or-later
//! Authoritative global object-storage reference collector.
//!
//! Collects every live object-storage reference across PostgreSQL inside a
//! single `REPEATABLE READ READ ONLY` transaction and provides a live,
//! transactionally fenced single-key verification helper (`check_storage_key_status_in_tx`)
//! that honors canonical lock order (`workspace_storage_stats FOR UPDATE`
//! before `blobs` / `git_sync_blob_promotions`).
//!
//! ## Covered object-storage namespaces
//! - Workspace blobs (`{workspace_id}/{key}`): workspace avatars, trashed/non-active
//!   workspace blobs, in-flight `pending`/`uploading` blobs, `document_blob_usage`,
//!   `public_asset_manifest`, `git_sync_file_bindings`, `git_sync_document_bindings`,
//!   `git_sync_blob_promotions`, `git_sync_file_baselines`, `git_sync_file_conflicts`,
//!   `comment_attachments`, `copilot_messages` (`__attachmentRefs`),
//!   `copilot_context_items`, `workspace_database_cell_values`,
//!   `workspace_database_row_templates`, `pdf_export_jobs`, and non-deleted
//!   `workspace_content_operation_staging`.
//! - Staging & multipart: `{workspace_id}/multipart/{upload_id}/`, `__multipart/{upload_id}/`,
//!   `git-sync-staging/{profile_id}/{uuid}`, `workspace-content/{op_id}/...`,
//!   `workspace-import/{actor_id}/{import_id}`, and ephemeral `startup-probe/`.
//! - Global assets: `avatars/`, `copilot-output/`, legacy `copilot/`, `pdf-export/`,
//!   `pdf-brand/` (`storage_kind = 'pdf_blob'`), `pdf-fonts/` (`pdf_fonts` +
//!   non-bundled `font_assets`), `pdf-icc/`, `pdf-templates/`, and
//!   `template-registry/` (bundles, previews, derived `.../layouts/*.webp`,
//!   and `template_import_jobs.uploaded_blob_id`),
//!   `word-doc-packages/` (`document_word_doc_packages`), and
//!   `doc_history_blob_pins` (WordDocument history-pinned workspace image/SVG blobs).
//!
//! ## Explicitly excluded non-object-storage owners
//! - `document_workbooks` / `workbook_revisions` (inline PostgreSQL `bytea`)
//! - `brand_assets` with `storage_kind = 'style_static'` (local branding style directory)
//! - Bundled disk fonts (`font_families.source = 'bundled'`)

use async_trait::async_trait;
use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::ports::blob::{
  BlobReferenceInventoryPort, GlobalBlobReferenceSnapshot, StorageKeyReferenceStatus, StorageObjectNamespace,
};
use sqlx::{PgPool, Postgres, Transaction};
use tracing::instrument;
use uuid::Uuid;

use super::SqlxBlobStore;

/// PostgreSQL implementation of [`BlobReferenceInventoryPort`].
#[derive(Clone)]
pub struct SqlxBlobReferenceInventory {
  pool: PgPool,
}

impl SqlxBlobReferenceInventory {
  /// Construct an authoritative reference inventory collector backed by `pool`.
  pub fn new(pool: PgPool) -> Self {
    Self { pool }
  }

  fn map_db_err(err: sqlx::Error) -> AuthError {
    AuthError::Storage(err.to_string())
  }

  fn normalize_copilot_prefix(raw: &str) -> String {
    let trimmed = raw.trim_matches('/');
    if trimmed.is_empty() {
      String::new()
    } else {
      format!("{trimmed}/")
    }
  }

  fn insert_key(snapshot: &mut GlobalBlobReferenceSnapshot, key: String, copilot_prefix: &str) {
    let trimmed = key.trim().trim_start_matches('/');
    if trimmed.is_empty() {
      return;
    }
    let ns = StorageObjectNamespace::classify(trimmed, copilot_prefix);
    if snapshot.live_storage_keys.insert(trimmed.to_string()) {
      *snapshot.referenced_counts_by_namespace.entry(ns).or_insert(0) += 1;
    }
  }

  fn insert_workspace_or_qualified(
    snapshot: &mut GlobalBlobReferenceSnapshot,
    workspace_id: Uuid,
    raw_key: &str,
    copilot_prefix: &str,
  ) {
    let trimmed = raw_key.trim().trim_start_matches('/');
    if trimmed.is_empty() {
      return;
    }
    if trimmed.starts_with(&format!("{workspace_id}/"))
      || trimmed.starts_with("git-sync-staging/")
      || trimmed.starts_with("copilot-output/")
      || (!copilot_prefix.is_empty() && trimmed.starts_with(copilot_prefix))
    {
      Self::insert_key(snapshot, trimmed.to_string(), copilot_prefix);
    } else {
      Self::insert_key(snapshot, format!("{workspace_id}/{trimmed}"), copilot_prefix);
    }
  }

  fn derive_template_layout_prefix(preview_blob_id: &str) -> Option<String> {
    let trimmed = preview_blob_id.trim().trim_start_matches('/');
    if !trimmed.starts_with("template-registry/previews/") {
      return None;
    }
    let (parent, _leaf) = trimmed.rsplit_once('/')?;
    if parent.is_empty() {
      return None;
    }
    Some(format!("{parent}/layouts/"))
  }

  /// Perform a live, fail-closed reference verification for one object key
  /// inside an open caller transaction.
  ///
  /// For workspace-scoped keys (`{workspace_id}/{key}`), this acquires
  /// `workspace_storage_stats FOR UPDATE` BEFORE reading `blobs` or
  /// `git_sync_blob_promotions` to strictly preserve canonical lock ordering.
  #[instrument(skip(tx), fields(storage_key))]
  pub async fn check_storage_key_status_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    storage_key: &str,
    copilot_storage_prefix: &str,
  ) -> AuthResult<StorageKeyReferenceStatus> {
    let copilot_prefix = Self::normalize_copilot_prefix(copilot_storage_prefix);
    let namespace = StorageObjectNamespace::classify(storage_key, &copilot_prefix);

    match namespace {
      StorageObjectNamespace::Unknown => Ok(StorageKeyReferenceStatus::Fenced),
      StorageObjectNamespace::StartupProbe => Ok(StorageKeyReferenceStatus::Unreferenced),
      StorageObjectNamespace::WorkspaceBlob => {
        let Some((ws_raw, relative_key)) = storage_key.split_once('/') else {
          return Ok(StorageKeyReferenceStatus::Fenced);
        };
        let Ok(workspace_id) = Uuid::parse_str(ws_raw) else {
          return Ok(StorageKeyReferenceStatus::Fenced);
        };

        // Canonical lock order: acquire `workspace_storage_stats FOR UPDATE`
        // BEFORE checking `blobs` or `git_sync_blob_promotions`.
        SqlxBlobStore::lock_workspace_storage_stats_for_storage_key_in_tx(tx, storage_key).await?;

        // Global dirty-usage fence (protects cross-workspace references).
        let dirty_exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM document_blob_usage WHERE dirty)")
          .fetch_one(&mut **tx)
          .await
          .map_err(Self::map_db_err)?;
        if dirty_exists {
          return Ok(StorageKeyReferenceStatus::Fenced);
        }

        let pdf_export_blob_id = relative_key
          .strip_prefix("pdf-export/")
          .and_then(|id| Uuid::parse_str(id).ok());

        let referenced: bool = sqlx::query_scalar(
          r#"
          SELECT
            EXISTS(
              SELECT 1 FROM workspaces w
              WHERE w.id = $1 AND w.avatar_key = $2
            )
            OR EXISTS(
              SELECT 1 FROM blobs b
              JOIN workspaces w ON w.id = b.workspace_id
              WHERE b.workspace_id = $1
                AND b.key = $2
                AND (
                  (b.deleted_at IS NULL AND b.status IN ('pending', 'uploading'))
                  OR w.deleted_at IS NOT NULL
                  OR w.lifecycle_state <> 'active'
                )
            )
            OR EXISTS(
              SELECT 1 FROM document_blob_usage u
              WHERE cardinality(u.keys) > 0 AND u.keys @> ARRAY[$3::text]
            )
            OR EXISTS(
              SELECT 1 FROM public_asset_manifest a
              WHERE a.workspace_id = $1 AND a.blob_key = $2
            )
            OR EXISTS(
              SELECT 1 FROM git_sync_file_bindings g
              WHERE g.workspace_id = $1 AND NOT g.tombstoned
                AND (g.blob_key = $2 OR g.blob_key = $3)
            )
            OR EXISTS(
              SELECT 1 FROM git_sync_document_bindings g
              WHERE g.workspace_id = $1 AND NOT g.tombstone
                AND g.source_blob_key IS NOT NULL
                AND (g.source_blob_key = $2 OR g.source_blob_key = $3)
            )
            OR EXISTS(
              SELECT 1 FROM git_sync_blob_promotions p
              WHERE p.stage_key = $2 OR p.final_key = $2
                 OR p.stage_key = $3 OR p.final_key = $3
            )
            OR EXISTS(
              SELECT 1 FROM git_sync_file_baselines fb
              JOIN git_sync_profiles gp ON gp.id = fb.profile_id
              WHERE gp.workspace_id = $1
                AND (fb.blob_key = $2 OR fb.blob_key = $3)
            )
            OR EXISTS(
              SELECT 1 FROM git_sync_file_conflicts fc
              JOIN git_sync_profiles gp ON gp.id = fc.profile_id
              WHERE gp.workspace_id = $1
                AND fc.blob_key IS NOT NULL
                AND (fc.blob_key = $2 OR fc.blob_key = $3)
            )
            OR EXISTS(
              SELECT 1 FROM comment_attachments a
              WHERE a.workspace_id = $1 AND a.storage_key = $2
            )
            OR EXISTS(
              SELECT 1 FROM copilot_messages m
              JOIN copilot_sessions s ON s.id = m.session_id
              WHERE s.workspace_id = $1
                AND m.content ? '__attachmentRefs'
                AND (
                  m.content->'__attachmentRefs' @> jsonb_build_array(jsonb_build_object('blobKey', $2::text))
                  OR m.content->'__attachmentRefs' @> jsonb_build_array(jsonb_build_object('blobKey', $3::text))
                )
            )
            OR EXISTS(
              SELECT 1 FROM copilot_context_items i
              JOIN copilot_contexts c ON c.id = i.context_id
              WHERE c.workspace_id = $1
                AND i.item_type = 'file'
                AND (
                  i.item_ref = $2 OR i.item_ref = $3
                  OR i.metadata->>'blobId' = $2 OR i.metadata->>'blobId' = $3
                )
            )
            OR EXISTS(
              SELECT 1 FROM workspace_database_cell_values c
              JOIN workspace_databases d ON d.id = c.database_id
              WHERE d.workspace_id = $1
                AND c.value_json @> jsonb_build_object('files', jsonb_build_array(jsonb_build_object('blobKey', $2::text)))
            )
            OR EXISTS(
              SELECT 1 FROM workspace_database_row_templates t,
                LATERAL jsonb_each(t.initial_cell_values_json) v
              WHERE t.workspace_id = $1
                AND v.value @> jsonb_build_object('files', jsonb_build_array(jsonb_build_object('blobKey', $2::text)))
            )
            OR (
              $4::uuid IS NOT NULL AND EXISTS(
                SELECT 1 FROM pdf_export_jobs j
                WHERE j.workspace_id = $1 AND j.output_blob_id = $4
              )
            )
            OR EXISTS(
              SELECT 1 FROM workspace_content_operation_staging s
              WHERE s.publication_status <> 'deleted'
                AND (
                  s.object_key = $3
                  OR (s.resource_workspace_id = $1 AND s.resource_kind = 'blob' AND s.resource_id = $2)
                )
            )
            OR EXISTS(
              SELECT 1 FROM doc_history_blob_pins p
              WHERE p.blob_workspace_id = $1 AND p.blob_key = $2
            )
          "#,
        )
        .bind(workspace_id)
        .bind(relative_key)
        .bind(storage_key)
        .bind(pdf_export_blob_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;

        Ok(if referenced {
          StorageKeyReferenceStatus::Referenced
        } else {
          StorageKeyReferenceStatus::Unreferenced
        })
      }
      StorageObjectNamespace::MultipartStaging => {
        let upload_id = if let Some(rest) = storage_key.strip_prefix("__multipart/") {
          rest.split('/').next()
        } else {
          storage_key
            .split_once("/multipart/")
            .and_then(|(_, rest)| rest.split('/').next())
        };
        let Some(upload_id) = upload_id.filter(|s| !s.is_empty()) else {
          return Ok(StorageKeyReferenceStatus::Fenced);
        };
        let active: bool = sqlx::query_scalar(
          r#"
          SELECT
            EXISTS(
              SELECT 1 FROM blobs
              WHERE upload_id = $1 AND deleted_at IS NULL AND status IN ('pending', 'uploading')
            )
            OR EXISTS(
              SELECT 1 FROM multipart_blob_parts
              WHERE upload_id = $1
            )
          "#,
        )
        .bind(upload_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
        Ok(if active {
          StorageKeyReferenceStatus::Referenced
        } else {
          StorageKeyReferenceStatus::Unreferenced
        })
      }
      StorageObjectNamespace::GitSyncStaging => {
        let referenced: bool = sqlx::query_scalar(
          "SELECT EXISTS(SELECT 1 FROM git_sync_blob_promotions WHERE stage_key = $1 OR final_key = $1)",
        )
        .bind(storage_key)
        .fetch_one(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
        Ok(if referenced {
          StorageKeyReferenceStatus::Referenced
        } else {
          StorageKeyReferenceStatus::Unreferenced
        })
      }
      StorageObjectNamespace::WorkspaceContentStaging => {
        let op_id = storage_key
          .strip_prefix("workspace-content/")
          .and_then(|rest| rest.split('/').next())
          .and_then(|raw| Uuid::parse_str(raw).ok());
        let referenced: bool = sqlx::query_scalar(
          r#"
          SELECT
            EXISTS(
              SELECT 1 FROM workspace_content_operation_staging
              WHERE object_key = $1 AND publication_status <> 'deleted'
            )
            OR (
              $2::uuid IS NOT NULL AND EXISTS(
                SELECT 1 FROM workspace_content_operations
                WHERE id = $2 AND status IN ('draft', 'previewed', 'queued', 'running', 'cleanup_required')
              )
            )
          "#,
        )
        .bind(storage_key)
        .bind(op_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
        Ok(if referenced {
          StorageKeyReferenceStatus::Referenced
        } else {
          StorageKeyReferenceStatus::Unreferenced
        })
      }
      StorageObjectNamespace::WorkspaceImportStaging => {
        let referenced: bool = sqlx::query_scalar(
          "SELECT EXISTS(SELECT 1 FROM workspace_imports WHERE staging_object_key = $1 OR $1 LIKE staging_object_key || '/%')",
        )
        .bind(storage_key)
        .fetch_one(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
        Ok(if referenced {
          StorageKeyReferenceStatus::Referenced
        } else {
          StorageKeyReferenceStatus::Unreferenced
        })
      }
      StorageObjectNamespace::Avatars => {
        let relative = storage_key.strip_prefix("avatars/").unwrap_or(storage_key);
        let referenced: bool =
          sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE avatar_key = $1 OR avatar_key = $2)")
            .bind(relative)
            .bind(storage_key)
            .fetch_one(&mut **tx)
            .await
            .map_err(Self::map_db_err)?;
        Ok(if referenced {
          StorageKeyReferenceStatus::Referenced
        } else {
          StorageKeyReferenceStatus::Unreferenced
        })
      }
      StorageObjectNamespace::Copilot => {
        let stripped_legacy = if !copilot_prefix.is_empty() {
          storage_key.strip_prefix(&copilot_prefix)
        } else {
          None
        };
        let referenced: bool = sqlx::query_scalar(
          r#"
          SELECT EXISTS(
            SELECT 1
            FROM copilot_messages m
            JOIN copilot_sessions s ON s.id = m.session_id
            WHERE m.content ? '__attachmentRefs'
              AND (
                m.content->'__attachmentRefs' @> jsonb_build_array(jsonb_build_object('blobKey', $1::text))
                OR (
                  $2::text IS NOT NULL
                  AND m.content->'__attachmentRefs' @> jsonb_build_array(jsonb_build_object('blobKey', $2::text))
                )
              )
          )
          "#,
        )
        .bind(storage_key)
        .bind(stripped_legacy)
        .fetch_one(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
        Ok(if referenced {
          StorageKeyReferenceStatus::Referenced
        } else {
          StorageKeyReferenceStatus::Unreferenced
        })
      }
      StorageObjectNamespace::PdfExport => {
        let blob_id = storage_key
          .strip_prefix("pdf-export/")
          .and_then(|id| Uuid::parse_str(id).ok());
        let referenced: bool = match blob_id {
          Some(id) => sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pdf_export_jobs WHERE output_blob_id = $1)")
            .bind(id)
            .fetch_one(&mut **tx)
            .await
            .map_err(Self::map_db_err)?,
          None => false,
        };
        Ok(if referenced {
          StorageKeyReferenceStatus::Referenced
        } else {
          StorageKeyReferenceStatus::Unreferenced
        })
      }
      StorageObjectNamespace::PdfBrand => {
        let referenced: bool = sqlx::query_scalar(
          "SELECT EXISTS(SELECT 1 FROM brand_assets WHERE storage_kind = 'pdf_blob' AND storage_key = $1)",
        )
        .bind(storage_key)
        .fetch_one(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
        Ok(if referenced {
          StorageKeyReferenceStatus::Referenced
        } else {
          StorageKeyReferenceStatus::Unreferenced
        })
      }
      StorageObjectNamespace::PdfFonts => {
        let relative = storage_key.strip_prefix("pdf-fonts/").unwrap_or(storage_key);
        let referenced: bool = sqlx::query_scalar(
          r#"
          SELECT
            EXISTS(SELECT 1 FROM pdf_fonts WHERE blob_key = $1)
            OR EXISTS(
              SELECT 1 FROM font_assets fa
              JOIN font_families ff ON ff.id = fa.family_id
              WHERE ff.source <> 'bundled'
                AND (fa.asset_key = $1 OR fa.asset_key = $2)
            )
          "#,
        )
        .bind(storage_key)
        .bind(relative)
        .fetch_one(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
        Ok(if referenced {
          StorageKeyReferenceStatus::Referenced
        } else {
          StorageKeyReferenceStatus::Unreferenced
        })
      }
      StorageObjectNamespace::PdfIcc => {
        let referenced: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pdf_icc_profiles WHERE blob_key = $1)")
          .bind(storage_key)
          .fetch_one(&mut **tx)
          .await
          .map_err(Self::map_db_err)?;
        Ok(if referenced {
          StorageKeyReferenceStatus::Referenced
        } else {
          StorageKeyReferenceStatus::Unreferenced
        })
      }
      StorageObjectNamespace::PdfTemplates => {
        let referenced: bool =
          sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pdf_template_files WHERE blob_key = $1)")
            .bind(storage_key)
            .fetch_one(&mut **tx)
            .await
            .map_err(Self::map_db_err)?;
        Ok(if referenced {
          StorageKeyReferenceStatus::Referenced
        } else {
          StorageKeyReferenceStatus::Unreferenced
        })
      }
      StorageObjectNamespace::WordDocPackages => {
        let referenced: bool = sqlx::query_scalar(
          r#"
          SELECT
            EXISTS(
              SELECT 1 FROM document_word_doc_packages
              WHERE object_key = $1
            )
            OR EXISTS(
              SELECT 1 FROM workspace_content_operation_staging
              WHERE object_key = $1 AND publication_status <> 'deleted'
            )
          "#,
        )
        .bind(storage_key)
        .fetch_one(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
        Ok(if referenced {
          StorageKeyReferenceStatus::Referenced
        } else {
          StorageKeyReferenceStatus::Unreferenced
        })
      }
      StorageObjectNamespace::TemplateRegistry => {
        // Check direct bundle/preview/import job references first, then derived
        // `.../layouts/*.webp` sibling previews under any live `preview_blob_id`.
        let layout_parent_prefix = storage_key
          .split_once("/layouts/")
          .map(|(parent, _)| format!("{parent}/"));
        let referenced: bool = sqlx::query_scalar(
          r#"
          SELECT
            EXISTS(
              SELECT 1 FROM template_revisions
              WHERE bundle_blob_id = $1 OR preview_blob_id = $1
            )
            OR (
              $2::text IS NOT NULL AND EXISTS(
                SELECT 1 FROM template_revisions
                WHERE preview_blob_id IS NOT NULL
                  AND preview_blob_id LIKE $2 || '%'
              )
            )
            OR EXISTS(
              SELECT 1 FROM template_import_jobs
              WHERE uploaded_blob_id = $1
            )
          "#,
        )
        .bind(storage_key)
        .bind(layout_parent_prefix)
        .fetch_one(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
        Ok(if referenced {
          StorageKeyReferenceStatus::Referenced
        } else {
          StorageKeyReferenceStatus::Unreferenced
        })
      }
    }
  }
}

#[async_trait]
impl BlobReferenceInventoryPort for SqlxBlobReferenceInventory {
  #[instrument(skip(self), fields(copilot_storage_prefix))]
  async fn collect_global_references(&self, copilot_storage_prefix: &str) -> AuthResult<GlobalBlobReferenceSnapshot> {
    let copilot_prefix = Self::normalize_copilot_prefix(copilot_storage_prefix);
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

    let mut snapshot = GlobalBlobReferenceSnapshot::default();

    // Global dirty-usage fence: any unprojected document may hold cross-workspace references.
    let dirty_exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM document_blob_usage WHERE dirty)")
      .fetch_one(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    snapshot.workspace_usage_fence_ready = !dirty_exists;

    // 1. Workspace blobs (`{workspace_id}/{key}`) — all 14+ authoritative sources.
    // 1a. Workspace avatars
    let ws_avatars: Vec<(Uuid, String)> =
      sqlx::query_as("SELECT id, avatar_key FROM workspaces WHERE avatar_key IS NOT NULL AND btrim(avatar_key) <> ''")
        .fetch_all(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    for (ws_id, key) in ws_avatars {
      Self::insert_workspace_or_qualified(&mut snapshot, ws_id, &key, &copilot_prefix);
    }

    // 1b. In-flight (`pending`/`uploading`) blobs and blobs belonging to trashed/archived workspaces
    let protected_blobs: Vec<(Uuid, String)> = sqlx::query_as(
      r#"
      SELECT b.workspace_id, b.key
      FROM blobs b
      JOIN workspaces w ON w.id = b.workspace_id
      WHERE (b.deleted_at IS NULL AND b.status IN ('pending', 'uploading'))
         OR w.deleted_at IS NOT NULL
         OR w.lifecycle_state <> 'active'
      "#,
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    for (ws_id, key) in protected_blobs {
      Self::insert_workspace_or_qualified(&mut snapshot, ws_id, &key, &copilot_prefix);
    }

    // 1c. Document blob usage (already qualified as `{workspace_id}/{key}`)
    let doc_usage_keys: Vec<String> =
      sqlx::query_scalar("SELECT DISTINCT unnest(keys) FROM document_blob_usage WHERE cardinality(keys) > 0")
        .fetch_all(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    for key in doc_usage_keys {
      Self::insert_key(&mut snapshot, key, &copilot_prefix);
    }

    // 1d. Public asset manifest
    let public_assets: Vec<(Uuid, String)> =
      sqlx::query_as("SELECT workspace_id, blob_key FROM public_asset_manifest WHERE btrim(blob_key) <> ''")
        .fetch_all(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    for (ws_id, key) in public_assets {
      Self::insert_workspace_or_qualified(&mut snapshot, ws_id, &key, &copilot_prefix);
    }

    // 1e. Git-Sync file bindings, document bindings, promotions, file baselines, file conflicts
    let git_file_bindings: Vec<(Uuid, String)> = sqlx::query_as(
      "SELECT workspace_id, blob_key FROM git_sync_file_bindings WHERE NOT tombstoned AND btrim(blob_key) <> ''",
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    for (ws_id, key) in git_file_bindings {
      Self::insert_workspace_or_qualified(&mut snapshot, ws_id, &key, &copilot_prefix);
    }

    let git_doc_bindings: Vec<(Uuid, String)> = sqlx::query_as(
      "SELECT workspace_id, source_blob_key FROM git_sync_document_bindings WHERE NOT tombstone AND source_blob_key IS NOT NULL AND btrim(source_blob_key) <> ''",
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    for (ws_id, key) in git_doc_bindings {
      Self::insert_workspace_or_qualified(&mut snapshot, ws_id, &key, &copilot_prefix);
    }

    let git_promotions: Vec<(Uuid, String, String)> =
      sqlx::query_as("SELECT workspace_id, stage_key, final_key FROM git_sync_blob_promotions")
        .fetch_all(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    for (ws_id, stage_key, final_key) in git_promotions {
      Self::insert_workspace_or_qualified(&mut snapshot, ws_id, &stage_key, &copilot_prefix);
      Self::insert_workspace_or_qualified(&mut snapshot, ws_id, &final_key, &copilot_prefix);
    }

    let git_baselines: Vec<(Uuid, String)> = sqlx::query_as(
      "SELECT gp.workspace_id, fb.blob_key FROM git_sync_file_baselines fb JOIN git_sync_profiles gp ON gp.id = fb.profile_id WHERE btrim(fb.blob_key) <> ''",
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    for (ws_id, key) in git_baselines {
      Self::insert_workspace_or_qualified(&mut snapshot, ws_id, &key, &copilot_prefix);
    }

    let git_conflicts: Vec<(Uuid, String)> = sqlx::query_as(
      "SELECT gp.workspace_id, fc.blob_key FROM git_sync_file_conflicts fc JOIN git_sync_profiles gp ON gp.id = fc.profile_id WHERE fc.blob_key IS NOT NULL AND btrim(fc.blob_key) <> ''",
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    for (ws_id, key) in git_conflicts {
      Self::insert_workspace_or_qualified(&mut snapshot, ws_id, &key, &copilot_prefix);
    }

    // 1f. Comment attachments
    let comment_attachments: Vec<(Uuid, String)> =
      sqlx::query_as("SELECT workspace_id, storage_key FROM comment_attachments WHERE btrim(storage_key) <> ''")
        .fetch_all(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    for (ws_id, key) in comment_attachments {
      Self::insert_workspace_or_qualified(&mut snapshot, ws_id, &key, &copilot_prefix);
    }

    // 1g. Copilot messages (`__attachmentRefs` covering workspace attachments, `copilot-output/`, and legacy `copilot/`)
    let copilot_msg_keys: Vec<(Option<Uuid>, String)> = sqlx::query_as(
      r#"
      SELECT DISTINCT s.workspace_id, elem ->> 'blobKey' AS blob_key
      FROM copilot_messages m
      JOIN copilot_sessions s ON s.id = m.session_id,
      LATERAL jsonb_array_elements(m.content -> '__attachmentRefs') AS elem
      WHERE m.content ? '__attachmentRefs'
        AND jsonb_typeof(m.content -> '__attachmentRefs') = 'array'
        AND elem ? 'blobKey'
        AND btrim(COALESCE(elem ->> 'blobKey', '')) <> ''
      "#,
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    for (ws_id, blob_key) in copilot_msg_keys {
      let trimmed = blob_key.trim().trim_start_matches('/');
      if trimmed.starts_with("copilot-output/") || (!copilot_prefix.is_empty() && trimmed.starts_with(&copilot_prefix))
      {
        Self::insert_key(&mut snapshot, trimmed.to_string(), &copilot_prefix);
      } else {
        if let Some(ws) = ws_id {
          Self::insert_workspace_or_qualified(&mut snapshot, ws, trimmed, &copilot_prefix);
        }
        if !copilot_prefix.is_empty() {
          Self::insert_key(&mut snapshot, format!("{copilot_prefix}{trimmed}"), &copilot_prefix);
        }
      }
    }

    // 1h. Copilot context items
    let copilot_ctx_keys: Vec<(Uuid, Option<String>, Option<String>)> = sqlx::query_as(
      r#"
      SELECT c.workspace_id, i.item_ref, i.metadata ->> 'blobId'
      FROM copilot_context_items i
      JOIN copilot_contexts c ON c.id = i.context_id
      WHERE i.item_type = 'file'
      "#,
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    for (ws_id, item_ref, blob_id) in copilot_ctx_keys {
      if let Some(k) = item_ref {
        Self::insert_workspace_or_qualified(&mut snapshot, ws_id, &k, &copilot_prefix);
      }
      if let Some(k) = blob_id {
        Self::insert_workspace_or_qualified(&mut snapshot, ws_id, &k, &copilot_prefix);
      }
    }

    // 1i. Database cell values (`files[].blobKey`) and row templates
    let db_cell_keys: Vec<(Uuid, String)> = sqlx::query_as(
      r#"
      SELECT DISTINCT d.workspace_id, f ->> 'blobKey' AS blob_key
      FROM workspace_database_cell_values c
      JOIN workspace_databases d ON d.id = c.database_id,
      LATERAL jsonb_array_elements(c.value_json -> 'files') AS f
      WHERE c.value_json ? 'files'
        AND jsonb_typeof(c.value_json -> 'files') = 'array'
        AND btrim(COALESCE(f ->> 'blobKey', '')) <> ''
      "#,
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    for (ws_id, key) in db_cell_keys {
      Self::insert_workspace_or_qualified(&mut snapshot, ws_id, &key, &copilot_prefix);
    }

    let db_tpl_keys: Vec<(Uuid, String)> = sqlx::query_as(
      r#"
      SELECT DISTINCT t.workspace_id, f ->> 'blobKey' AS blob_key
      FROM workspace_database_row_templates t,
      LATERAL jsonb_each(t.initial_cell_values_json) v,
      LATERAL jsonb_array_elements(v.value -> 'files') AS f
      WHERE v.value ? 'files'
        AND jsonb_typeof(v.value -> 'files') = 'array'
        AND btrim(COALESCE(f ->> 'blobKey', '')) <> ''
      "#,
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    for (ws_id, key) in db_tpl_keys {
      Self::insert_workspace_or_qualified(&mut snapshot, ws_id, &key, &copilot_prefix);
    }

    // 1j-bis. WordDocument history blob pins (`doc_history_blob_pins`)
    let history_blob_pins: Vec<(Uuid, String)> = sqlx::query_as(
      "SELECT DISTINCT blob_workspace_id, blob_key FROM doc_history_blob_pins WHERE btrim(blob_key) <> ''",
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    for (ws_id, key) in history_blob_pins {
      Self::insert_workspace_or_qualified(&mut snapshot, ws_id, &key, &copilot_prefix);
    }

    // 1j. PDF export jobs (`{workspace_id}/pdf-export/{output_blob_id}` and legacy root `pdf-export/{output_blob_id}`)
    let pdf_exports: Vec<(Uuid, Uuid)> =
      sqlx::query_as("SELECT workspace_id, output_blob_id FROM pdf_export_jobs WHERE output_blob_id IS NOT NULL")
        .fetch_all(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    for (ws_id, blob_id) in pdf_exports {
      Self::insert_key(&mut snapshot, format!("{ws_id}/pdf-export/{blob_id}"), &copilot_prefix);
      Self::insert_key(&mut snapshot, format!("pdf-export/{blob_id}"), &copilot_prefix);
    }

    // 2. Staging & multipart namespaces
    // 2a. Active multipart uploads (`{workspace_id}/multipart/{upload_id}/` and `__multipart/{upload_id}/`)
    let multipart_rows: Vec<(Uuid, String)> = sqlx::query_as(
      r#"
      SELECT workspace_id, upload_id
      FROM blobs
      WHERE upload_id IS NOT NULL AND deleted_at IS NULL AND status IN ('pending', 'uploading')
      UNION
      SELECT DISTINCT workspace_id, upload_id
      FROM multipart_blob_parts
      "#,
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    for (ws_id, upload_id) in multipart_rows {
      let trimmed = upload_id.trim();
      if !trimmed.is_empty() {
        if snapshot
          .active_multipart_prefixes
          .insert(format!("{ws_id}/multipart/{trimmed}/"))
        {
          *snapshot
            .referenced_counts_by_namespace
            .entry(StorageObjectNamespace::MultipartStaging)
            .or_insert(0) += 1;
        }
        snapshot
          .active_multipart_prefixes
          .insert(format!("__multipart/{trimmed}/"));
      }
    }

    // 2b. Cross-workspace content operation staging
    let xws_staging: Vec<(Uuid, String, String, String)> = sqlx::query_as(
      r#"
      SELECT resource_workspace_id, resource_kind, resource_id, object_key
      FROM workspace_content_operation_staging
      WHERE publication_status <> 'deleted'
      "#,
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    for (res_ws, res_kind, res_id, object_key) in xws_staging {
      Self::insert_key(&mut snapshot, object_key, &copilot_prefix);
      if res_kind == "blob" {
        Self::insert_workspace_or_qualified(&mut snapshot, res_ws, &res_id, &copilot_prefix);
      }
    }
    let active_xws_ops: Vec<Uuid> = sqlx::query_scalar(
      "SELECT id FROM workspace_content_operations WHERE status IN ('draft', 'previewed', 'queued', 'running', 'cleanup_required')",
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    for op_id in active_xws_ops {
      if snapshot
        .active_workspace_content_prefixes
        .insert(format!("workspace-content/{op_id}/"))
      {
        *snapshot
          .referenced_counts_by_namespace
          .entry(StorageObjectNamespace::WorkspaceContentStaging)
          .or_insert(0) += 1;
      }
    }

    // 2c. Workspace import staging
    let ws_imports: Vec<String> =
      sqlx::query_scalar("SELECT staging_object_key FROM workspace_imports WHERE btrim(staging_object_key) <> ''")
        .fetch_all(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    for staging_key in ws_imports {
      let trimmed = staging_key.trim().trim_start_matches('/').to_string();
      if !trimmed.is_empty() {
        snapshot.active_workspace_import_prefixes.insert(format!("{trimmed}/"));
        Self::insert_key(&mut snapshot, trimmed, &copilot_prefix);
      }
    }

    // 3. Global & asset namespaces
    // 3a. User avatars (`avatars/`)
    let user_avatars: Vec<String> =
      sqlx::query_scalar("SELECT avatar_key FROM users WHERE avatar_key IS NOT NULL AND btrim(avatar_key) <> ''")
        .fetch_all(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    for key in user_avatars {
      let trimmed = key.trim().trim_start_matches('/');
      if trimmed.starts_with("avatars/") {
        Self::insert_key(&mut snapshot, trimmed.to_string(), &copilot_prefix);
      } else {
        Self::insert_key(&mut snapshot, format!("avatars/{trimmed}"), &copilot_prefix);
      }
    }

    // 3b. PDF brand assets (`storage_kind = 'pdf_blob'`; explicitly excludes `'style_static'`)
    let pdf_brand_keys: Vec<String> = sqlx::query_scalar(
      "SELECT storage_key FROM brand_assets WHERE storage_kind = 'pdf_blob' AND btrim(storage_key) <> ''",
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    for key in pdf_brand_keys {
      Self::insert_key(&mut snapshot, key, &copilot_prefix);
    }

    // 3c. PDF fonts + uploaded `font_assets` (explicitly excludes bundled disk fonts)
    let pdf_font_keys: Vec<String> = sqlx::query_scalar("SELECT blob_key FROM pdf_fonts WHERE btrim(blob_key) <> ''")
      .fetch_all(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    for key in pdf_font_keys {
      Self::insert_key(&mut snapshot, key, &copilot_prefix);
    }

    let uploaded_font_keys: Vec<String> = sqlx::query_scalar(
      r#"
      SELECT fa.asset_key
      FROM font_assets fa
      JOIN font_families ff ON ff.id = fa.family_id
      WHERE ff.source <> 'bundled' AND btrim(fa.asset_key) <> ''
      "#,
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    for key in uploaded_font_keys {
      let trimmed = key.trim().trim_start_matches('/');
      if trimmed.starts_with("pdf-fonts/") {
        Self::insert_key(&mut snapshot, trimmed.to_string(), &copilot_prefix);
      } else {
        Self::insert_key(&mut snapshot, format!("pdf-fonts/{trimmed}"), &copilot_prefix);
      }
    }

    // 3d. PDF ICC profiles
    let pdf_icc_keys: Vec<String> =
      sqlx::query_scalar("SELECT blob_key FROM pdf_icc_profiles WHERE btrim(blob_key) <> ''")
        .fetch_all(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    for key in pdf_icc_keys {
      Self::insert_key(&mut snapshot, key, &copilot_prefix);
    }

    // 3e. PDF template files
    let pdf_template_keys: Vec<String> =
      sqlx::query_scalar("SELECT blob_key FROM pdf_template_files WHERE btrim(blob_key) <> ''")
        .fetch_all(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    for key in pdf_template_keys {
      Self::insert_key(&mut snapshot, key, &copilot_prefix);
    }

    // 3f. Template registry bundles, cover previews, derived `.../layouts/*.webp`, and import jobs
    let template_rev_keys: Vec<(Option<String>, Option<String>)> = sqlx::query_as(
      "SELECT bundle_blob_id, preview_blob_id FROM template_revisions WHERE bundle_blob_id IS NOT NULL OR preview_blob_id IS NOT NULL",
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    for (bundle_id, preview_id) in template_rev_keys {
      if let Some(bundle) = bundle_id {
        Self::insert_key(&mut snapshot, bundle, &copilot_prefix);
      }
      if let Some(preview) = preview_id {
        if let Some(layout_prefix) = Self::derive_template_layout_prefix(&preview) {
          snapshot.live_template_layout_prefixes.insert(layout_prefix);
        }
        Self::insert_key(&mut snapshot, preview, &copilot_prefix);
      }
    }

    let template_import_keys: Vec<String> = sqlx::query_scalar(
      "SELECT uploaded_blob_id FROM template_import_jobs WHERE uploaded_blob_id IS NOT NULL AND btrim(uploaded_blob_id) <> ''",
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    for key in template_import_keys {
      Self::insert_key(&mut snapshot, key, &copilot_prefix);
    }

    // 3g. WordDocument packages (`word-doc-packages/{object_id}`)
    let word_doc_package_keys: Vec<String> =
      sqlx::query_scalar("SELECT DISTINCT object_key FROM document_word_doc_packages WHERE btrim(object_key) <> ''")
        .fetch_all(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    for key in word_doc_package_keys {
      Self::insert_key(&mut snapshot, key, &copilot_prefix);
    }

    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(snapshot)
  }

  #[instrument(skip(self), fields(storage_key))]
  async fn check_storage_key_status(
    &self,
    storage_key: &str,
    copilot_storage_prefix: &str,
  ) -> AuthResult<StorageKeyReferenceStatus> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let status = Self::check_storage_key_status_in_tx(&mut tx, storage_key, copilot_storage_prefix).await?;
    tx.rollback().await.map_err(Self::map_db_err)?;
    Ok(status)
  }
}
