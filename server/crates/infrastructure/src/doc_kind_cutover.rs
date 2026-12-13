// SPDX-License-Identifier: AGPL-3.0-or-later
//! Synchronous, idempotent Stage-2 cutover migrator for `docs.doc_kind`,
//! `workspace_overview_documents`, and `workspace_database_rows` ownership.
//!
//! ## Two-Stage Cutover & Lock Semantics
//!
//! - **Stage 1 (SQL migration `1127_overview_and_database_row_ownership.sql`):**
//!   Creates `workspace_overview_documents`, `legacy_overview_migration_queue`,
//!   and `workspace_database_rows` ownership constraints/triggers, migrates
//!   unambiguous 1:1 `content` introductions in place, queues 1:N / `template` /
//!   `guide` introductions in `legacy_overview_migration_queue` with
//!   `must_clone = true`, and strips legacy `introduction` keys from
//!   `workspaces.overview_settings` JSONB.
//! - **Stage 2 (this module):**
//!   Runs synchronously under a session-level PostgreSQL advisory lock
//!   (`pg_advisory_lock(hashtextextended('myoxus:doc_kind_cutover:stage2:v1', 0))`)
//!   on a dedicated checked-out connection (always unlocked before returning the
//!   connection to the pool). It executes immediately after `migrations::run`
//!   and before startup checks, background workers, or HTTP/WS ingress:
//!   1. Clones queued 1:N / `template` / `guide` overviews through
//!      [`PageLifecycleService`] with `doc_kind = 'overview'`, binds them in
//!      `workspace_overview_documents`, and marks `processed_at`.
//!      `legacy_overview_migration_queue` is never dropped at runtime.
//!   2. Decodes `db$<ws>$folders` across live workspaces so Organizer references
//!      are known before conservative `database_row` backfill.
//!   3. Performs the one-time conservative `database_row` backfill per workspace
//!      (only for workspaces whose root doc does not yet carry
//!      `meta.docKindStage2CutoverVersion = 1`) and stamps that marker atomically
//!      in the same transaction so subsequent restarts never reclassify newly
//!      attached standalone `content` documents.
//!   4. Emits at most one idempotent batched `rootYDoc` delta per workspace
//!      (`meta.docKindProjectionVersion = 1`, `meta.rootOverviewDocId`, and
//!      `meta.pages[].systemDocKind`) and at most one batched `db$<ws>$folders`
//!      delta per workspace (removing redundant local `type = 'doc'` links for
//!      `overview` docs and projecting `overviewDocId` on bound folders).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::Utc;
use myoxus_application::doc::PageLifecycleService;
use myoxus_domain::entities::DocKind;
use sqlx::{PgPool, Row};
use tracing::{debug, info, instrument, warn};
use uuid::Uuid;

use crate::doc::SqlxDocStore;
use crate::document_version::edit_capture_state::lock_key as workspace_document_lock_key;

/// Session-level PostgreSQL advisory lock namespace serializing Stage-2 cutover
/// across concurrent API, worker, or CLI startups.
const STAGE2_CUTOVER_LOCK_NAMESPACE: &str = "myoxus:doc_kind_cutover:stage2:v1";

/// Root-doc JSONB metadata key recording that one-time Stage-2 `database_row`
/// backfill has already completed for a workspace.
pub const STAGE2_CUTOVER_ROOT_META_KEY: &str = "docKindStage2CutoverVersion";

/// Current Stage-2 cutover version written into workspace root `docs.meta`.
pub const STAGE2_CUTOVER_VERSION: &str = "1";

/// Summary of mutations applied during a Stage-2 cutover pass.
///
/// On a converged database (e.g. second startup after cutover), every counter is
/// zero and no Yjs or SQL updates are written.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Stage2CutoverSummary {
  pub cloned_overviews: usize,
  pub skipped_or_already_bound_overviews: usize,
  pub retired_deleted_queue_entries: usize,
  pub database_rows_backfilled: usize,
  pub workspaces_stamped: usize,
  pub root_projections_updated: usize,
  pub organizer_projections_updated: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum DocKindCutoverError {
  #[error("database error during doc_kind Stage-2 cutover: {0}")]
  Database(#[from] sqlx::Error),
  #[error("lifecycle error during doc_kind Stage-2 cutover: {0}")]
  Lifecycle(String),
  #[error("CRDT projection error during doc_kind Stage-2 cutover: {0}")]
  Projection(String),
  #[error("doc_kind Stage-2 cutover is incomplete: {0}")]
  Incomplete(String),
}

/// Fail-closed check verifying that Stage-2 cutover has completed across the
/// database before workers or workspace operations proceed.
#[instrument(skip(pool))]
pub async fn assert_stage2_cutover_complete(pool: &PgPool) -> Result<(), DocKindCutoverError> {
  let pending_overviews: i64 =
    sqlx::query_scalar("SELECT COUNT(*) FROM public.legacy_overview_migration_queue WHERE processed_at IS NULL")
      .fetch_one(pool)
      .await?;
  if pending_overviews > 0 {
    return Err(DocKindCutoverError::Incomplete(format!(
      "{pending_overviews} pending legacy_overview_migration_queue row(s) not yet cloned"
    )));
  }

  let unstamped_workspaces: i64 = sqlx::query_scalar(
    "SELECT COUNT(*)
     FROM public.workspaces w
     JOIN public.docs r
       ON r.id = w.id
      AND r.workspace_id = w.id
      AND r.is_workspace_root
      AND r.deleted_at IS NULL
     WHERE w.deleted_at IS NULL
       AND COALESCE(r.meta->>'docKindStage2CutoverVersion', '') <> $1",
  )
  .bind(STAGE2_CUTOVER_VERSION)
  .fetch_one(pool)
  .await?;
  if unstamped_workspaces > 0 {
    return Err(DocKindCutoverError::Incomplete(format!(
      "{unstamped_workspaces} live workspace(s) have not completed Stage-2 doc_kind cutover"
    )));
  }

  Ok(())
}

/// Run the synchronous, idempotent Stage-2 `doc_kind` cutover under a global
/// PostgreSQL advisory lock.
///
/// Always unlocks the session advisory lock before returning the pinned
/// connection to the pool, even if an error occurs.
#[instrument(skip(pool))]
pub async fn run_stage2_cutover(pool: &PgPool) -> Result<Stage2CutoverSummary, DocKindCutoverError> {
  let mut lock_conn = pool.acquire().await?;
  sqlx::query("SELECT pg_advisory_lock(hashtextextended($1, 0))")
    .bind(STAGE2_CUTOVER_LOCK_NAMESPACE)
    .execute(&mut *lock_conn)
    .await?;

  let outcome = run_stage2_cutover_locked(pool).await;

  if let Err(unlock_err) = sqlx::query("SELECT pg_advisory_unlock(hashtextextended($1, 0))")
    .bind(STAGE2_CUTOVER_LOCK_NAMESPACE)
    .execute(&mut *lock_conn)
    .await
  {
    warn!(
      error = %unlock_err,
      "failed to release Stage-2 cutover advisory lock explicitly; dropping pinned connection"
    );
    lock_conn.close().await.ok();
  }

  outcome
}

async fn run_stage2_cutover_locked(pool: &PgPool) -> Result<Stage2CutoverSummary, DocKindCutoverError> {
  let mut summary = Stage2CutoverSummary::default();

  // Step (1): Clone queued 1:N / template / guide overviews via PageLifecycleService.
  clone_queued_legacy_overviews(pool, &mut summary).await?;

  // Decode Organizer (`db$<ws>$folders`) doc targets before conservative Step (3).
  let organizer_doc_targets = collect_all_organizer_doc_targets(pool).await?;

  // Step (3): Conservative one-time `database_row` backfill per unstamped workspace.
  backfill_database_row_ownership(pool, &organizer_doc_targets, &mut summary).await?;

  // Steps (2) & (4): Emit at most one batched `rootYDoc` delta and at most one
  // batched `db$<ws>$folders` delta per live workspace.
  reconcile_workspace_projections(pool, &mut summary).await?;

  info!(
    cloned_overviews = summary.cloned_overviews,
    skipped_overviews = summary.skipped_or_already_bound_overviews,
    retired_queue_entries = summary.retired_deleted_queue_entries,
    database_rows_backfilled = summary.database_rows_backfilled,
    workspaces_stamped = summary.workspaces_stamped,
    root_projections_updated = summary.root_projections_updated,
    organizer_projections_updated = summary.organizer_projections_updated,
    "completed doc_kind Stage-2 cutover"
  );

  Ok(summary)
}

async fn clone_queued_legacy_overviews(
  pool: &PgPool,
  summary: &mut Stage2CutoverSummary,
) -> Result<(), DocKindCutoverError> {
  // Retire pending queue entries whose workspace or source document was already
  // soft-deleted before Stage-2 executed so startup never wedges on tombstones.
  let retired = sqlx::query(
    "UPDATE public.legacy_overview_migration_queue q
     SET processed_at = now()
     WHERE q.processed_at IS NULL
       AND (
         EXISTS (SELECT 1 FROM public.workspaces w WHERE w.id = q.workspace_id AND w.deleted_at IS NOT NULL)
         OR EXISTS (SELECT 1 FROM public.docs d WHERE d.id = q.source_doc_id AND d.deleted_at IS NOT NULL)
       )",
  )
  .execute(pool)
  .await?
  .rows_affected() as usize;
  summary.retired_deleted_queue_entries += retired;

  let pending_rows = sqlx::query(
    "SELECT
       q.id AS queue_id,
       q.workspace_id,
       q.folder_id,
       q.source_doc_id,
       d.title AS source_title,
       d.created_by AS source_created_by,
       w.owner_user_id AS workspace_owner_user_id
     FROM public.legacy_overview_migration_queue q
     JOIN public.workspaces w
       ON w.id = q.workspace_id
      AND w.deleted_at IS NULL
     JOIN public.docs d
       ON d.id = q.source_doc_id
      AND d.workspace_id = q.workspace_id
      AND d.deleted_at IS NULL
     WHERE q.processed_at IS NULL
     ORDER BY q.workspace_id, q.id",
  )
  .fetch_all(pool)
  .await?;

  if pending_rows.is_empty() {
    return Ok(());
  }

  let doc_store = Arc::new(SqlxDocStore::new(pool.clone()));
  let page_lifecycle = PageLifecycleService::new(doc_store);

  for row in pending_rows {
    let queue_id: Uuid = row.get("queue_id");
    let workspace_id: Uuid = row.get("workspace_id");
    let folder_id: Option<String> = row.get("folder_id");
    let source_doc_id: Uuid = row.get("source_doc_id");
    let source_title: String = row.get("source_title");
    let source_created_by: Option<Uuid> = row.get("source_created_by");
    let workspace_owner_user_id: Option<Uuid> = row.get("workspace_owner_user_id");

    // Idempotency guard: if this scope already has a live binding, only stamp
    // `processed_at` without creating a duplicate overview clone.
    let already_bound: bool = sqlx::query_scalar(
      "SELECT EXISTS(
         SELECT 1
         FROM public.workspace_overview_documents
         WHERE workspace_id = $1
           AND folder_id IS NOT DISTINCT FROM $2
           AND folder_deleted_at IS NULL
       )",
    )
    .bind(workspace_id)
    .bind(&folder_id)
    .fetch_one(pool)
    .await?;

    if already_bound {
      sqlx::query("UPDATE public.legacy_overview_migration_queue SET processed_at = now() WHERE id = $1")
        .bind(queue_id)
        .execute(pool)
        .await?;
      summary.skipped_or_already_bound_overviews += 1;
      continue;
    }

    let source_snapshot = {
      let mut tx = pool.begin().await?;
      let snapshot = SqlxDocStore::load_full_doc_in_tx(&mut tx, workspace_id, source_doc_id)
        .await
        .map_err(|error| DocKindCutoverError::Projection(error.to_string()))?;
      tx.rollback().await?;
      snapshot
    };

    let title = if source_title.trim().is_empty() {
      "Overview".to_string()
    } else {
      source_title
    };

    let clone_snapshot = if !source_snapshot.is_empty() && yjs::update_document_title(&source_snapshot, &title).is_ok()
    {
      source_snapshot
    } else {
      myoxus_application::markdown::empty_page_to_yjs(&title)
    };

    let actor_user_id = source_created_by.or(workspace_owner_user_id);
    let new_doc_id = Uuid::new_v4();
    page_lifecycle
      .create_from_snapshot_with_doc_kind(
        workspace_id,
        new_doc_id,
        actor_user_id,
        DocKind::Overview,
        Some(title),
        clone_snapshot,
        Utc::now(),
      )
      .await
      .map_err(|error| DocKindCutoverError::Lifecycle(error.to_string()))?;

    let mut tx = pool.begin().await?;
    sqlx::query(
      "INSERT INTO public.workspace_overview_documents (workspace_id, folder_id, doc_id, doc_kind)
       VALUES ($1, $2, $3, 'overview')",
    )
    .bind(workspace_id)
    .bind(&folder_id)
    .bind(new_doc_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE public.legacy_overview_migration_queue SET processed_at = now() WHERE id = $1")
      .bind(queue_id)
      .execute(&mut *tx)
      .await?;
    tx.commit().await?;

    summary.cloned_overviews += 1;
  }

  Ok(())
}

async fn collect_all_organizer_doc_targets(
  pool: &PgPool,
) -> Result<HashMap<Uuid, HashSet<String>>, DocKindCutoverError> {
  let organizers = sqlx::query(
    "SELECT d.workspace_id, d.id AS organizer_id
     FROM public.docs d
     JOIN public.workspaces w
       ON w.id = d.workspace_id
      AND w.deleted_at IS NULL
     WHERE d.deleted_at IS NULL
       AND d.external_id = 'db$' || d.workspace_id::text || '$folders'
     ORDER BY d.workspace_id",
  )
  .fetch_all(pool)
  .await?;

  let mut targets_by_workspace: HashMap<Uuid, HashSet<String>> = HashMap::new();
  for row in organizers {
    let workspace_id: Uuid = row.get("workspace_id");
    let organizer_id: Uuid = row.get("organizer_id");
    let payload = {
      let mut tx = pool.begin().await?;
      let bytes = SqlxDocStore::load_full_doc_in_tx(&mut tx, workspace_id, organizer_id)
        .await
        .map_err(|error| DocKindCutoverError::Projection(error.to_string()))?;
      tx.rollback().await?;
      bytes
    };
    if payload.is_empty() {
      continue;
    }
    let targets = myoxus_application::organizer::list_organizer_doc_targets(&payload, workspace_id)
      .map_err(|error| DocKindCutoverError::Projection(format!("workspace {workspace_id}: {error}")))?;
    for (target_workspace_id, doc_key) in targets {
      targets_by_workspace
        .entry(target_workspace_id)
        .or_default()
        .insert(doc_key);
    }
  }

  Ok(targets_by_workspace)
}

async fn backfill_database_row_ownership(
  pool: &PgPool,
  organizer_doc_targets: &HashMap<Uuid, HashSet<String>>,
  summary: &mut Stage2CutoverSummary,
) -> Result<(), DocKindCutoverError> {
  let unstamped_workspaces: Vec<Uuid> = sqlx::query_scalar(
    "SELECT w.id
     FROM public.workspaces w
     JOIN public.docs r
       ON r.id = w.id
      AND r.workspace_id = w.id
      AND r.is_workspace_root
      AND r.deleted_at IS NULL
     WHERE w.deleted_at IS NULL
       AND COALESCE(r.meta->>'docKindStage2CutoverVersion', '') <> $1
     ORDER BY w.id",
  )
  .bind(STAGE2_CUTOVER_VERSION)
  .fetch_all(pool)
  .await?;

  for workspace_id in unstamped_workspaces {
    let mut tx = pool.begin().await?;

    // Lock the workspace root row to serialize stamping with any workspace DDL.
    let still_unstamped: Option<bool> = sqlx::query_scalar(
      "SELECT COALESCE(meta->>'docKindStage2CutoverVersion', '') <> $2
       FROM public.docs
       WHERE id = $1 AND workspace_id = $1 AND is_workspace_root AND deleted_at IS NULL
       FOR UPDATE",
    )
    .bind(workspace_id)
    .bind(STAGE2_CUTOVER_VERSION)
    .fetch_optional(&mut *tx)
    .await?;

    if still_unstamped != Some(true) {
      tx.rollback().await?;
      continue;
    }

    // Conservative candidate query: only live rows in live databases whose
    // `content` document has zero external references, zero sharing/git-sync,
    // is not a template/overview/row-template, and belongs to exactly one row.
    let candidate_rows = sqlx::query(
      "SELECT r.id AS row_id, d.id AS doc_id, d.external_id
       FROM public.workspace_database_rows r
       JOIN public.workspace_databases db
         ON db.id = r.database_id
        AND db.workspace_id = $1
        AND db.deleted_at IS NULL
       JOIN public.docs d
         ON d.id = r.doc_id
        AND d.workspace_id = $1
        AND d.deleted_at IS NULL
        AND NOT d.is_workspace_root
        AND d.doc_kind = 'content'
        AND d.public_mode IS NULL
       WHERE r.deleted_at IS NULL
         AND r.doc_id IS NOT NULL
         AND NOT r.owns_content_doc
         AND (
           SELECT COUNT(*)
           FROM public.workspace_database_rows r2
           WHERE r2.doc_id = d.id
         ) = 1
         AND NOT EXISTS (
           SELECT 1
           FROM public.workspace_overview_documents wod
           WHERE wod.doc_id = d.id
         )
         AND NOT EXISTS (
           SELECT 1
           FROM public.legacy_overview_migration_queue q
           WHERE q.source_doc_id = d.id
         )
         AND NOT EXISTS (
           SELECT 1
           FROM public.workspace_database_row_templates rt
           WHERE rt.content_document_id = d.id OR rt.template_id = d.id
         )
         AND NOT EXISTS (
           SELECT 1
           FROM public.git_sync_bindings gsb
           WHERE gsb.doc_id = d.id
         )
         AND NOT EXISTS (
           SELECT 1
           FROM public.database_document_references ddr
           WHERE ddr.reference_kind IN ('document_link_field', 'task_source')
             AND (
               ddr.resolved_target_doc_id = d.id
               OR (
                 ddr.workspace_id = d.workspace_id
                 AND ddr.raw_target_doc_id IN (d.external_id, d.id::text)
               )
             )
         )
         AND NOT EXISTS (
           SELECT 1
           FROM public.database_row_source_links drsl
           WHERE drsl.source_document_id = d.id
         )
         AND NOT EXISTS (
           SELECT 1
           FROM public.document_graph_occurrences dgo
           WHERE dgo.target_doc_id = d.id
              OR (
                dgo.workspace_id = d.workspace_id
                AND dgo.raw_target_doc_id IN (d.external_id, d.id::text)
              )
         )
       ORDER BY r.id",
    )
    .bind(workspace_id)
    .fetch_all(&mut *tx)
    .await?;

    let ws_organizer_keys = organizer_doc_targets.get(&workspace_id);
    let mut row_ids = Vec::new();
    let mut doc_ids = Vec::new();
    for candidate in candidate_rows {
      let row_id: Uuid = candidate.get("row_id");
      let doc_id: Uuid = candidate.get("doc_id");
      let external_id: String = candidate.get("external_id");
      let in_organizer =
        ws_organizer_keys.is_some_and(|keys| keys.contains(&external_id) || keys.contains(&doc_id.to_string()));
      if in_organizer {
        continue;
      }
      row_ids.push(row_id);
      doc_ids.push(doc_id);
    }

    if !row_ids.is_empty() {
      // Managed Project databases guard direct row updates via
      // `myoxus_database_content_guard`; transaction-local managed-write
      // opt-in allows cutover to flip `owns_content_doc = TRUE` cleanly.
      sqlx::query("SELECT set_config('myoxus.managed_schema_write', 'on', true)")
        .execute(&mut *tx)
        .await?;
      sqlx::query(
        "UPDATE public.docs
         SET doc_kind = 'database_row'
         WHERE workspace_id = $1 AND id = ANY($2) AND doc_kind = 'content'",
      )
      .bind(workspace_id)
      .bind(&doc_ids)
      .execute(&mut *tx)
      .await?;
      let updated_rows = sqlx::query(
        "UPDATE public.workspace_database_rows
         SET owns_content_doc = TRUE
         WHERE id = ANY($1) AND doc_id IS NOT NULL AND NOT owns_content_doc",
      )
      .bind(&row_ids)
      .execute(&mut *tx)
      .await?
      .rows_affected() as usize;
      summary.database_rows_backfilled += updated_rows;
    }

    sqlx::query(
      "UPDATE public.docs
       SET meta = jsonb_set(COALESCE(meta, '{}'::jsonb), $2, to_jsonb($3::text), true)
       WHERE id = $1 AND workspace_id = $1 AND is_workspace_root",
    )
    .bind(workspace_id)
    .bind(vec![STAGE2_CUTOVER_ROOT_META_KEY])
    .bind(STAGE2_CUTOVER_VERSION)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    summary.workspaces_stamped += 1;
  }

  Ok(())
}

async fn reconcile_workspace_projections(
  pool: &PgPool,
  summary: &mut Stage2CutoverSummary,
) -> Result<(), DocKindCutoverError> {
  let workspace_ids: Vec<Uuid> =
    sqlx::query_scalar("SELECT id FROM public.workspaces WHERE deleted_at IS NULL ORDER BY id")
      .fetch_all(pool)
      .await?;

  for workspace_id in workspace_ids {
    if reconcile_workspace_root_projection(pool, workspace_id).await? {
      summary.root_projections_updated += 1;
    }
    if reconcile_workspace_organizer_projection(pool, workspace_id).await? {
      summary.organizer_projections_updated += 1;
    }
  }

  Ok(())
}

async fn reconcile_workspace_root_projection(pool: &PgPool, workspace_id: Uuid) -> Result<bool, DocKindCutoverError> {
  let mut tx = pool.begin().await?;
  let root_exists: bool = sqlx::query_scalar(
    "SELECT EXISTS(
       SELECT 1
       FROM public.docs
       WHERE id = $1 AND workspace_id = $1 AND is_workspace_root AND deleted_at IS NULL
     )",
  )
  .bind(workspace_id)
  .fetch_one(&mut *tx)
  .await?;
  if !root_exists {
    tx.rollback().await?;
    return Ok(false);
  }

  sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
    .bind(workspace_document_lock_key(workspace_id, workspace_id))
    .execute(&mut *tx)
    .await?;

  let root_bytes = SqlxDocStore::load_full_doc_in_tx(&mut tx, workspace_id, workspace_id)
    .await
    .map_err(|error| DocKindCutoverError::Projection(error.to_string()))?;
  if root_bytes.is_empty() {
    tx.rollback().await?;
    return Ok(false);
  }

  let doc_rows = sqlx::query(
    "SELECT id, external_id, doc_kind
     FROM public.docs
     WHERE workspace_id = $1 AND NOT is_workspace_root",
  )
  .bind(workspace_id)
  .fetch_all(&mut *tx)
  .await?;

  let mut expected_page_kinds: HashMap<String, Option<String>> = HashMap::with_capacity(doc_rows.len() * 2);
  for row in doc_rows {
    let doc_id: Uuid = row.get("id");
    let external_id: String = row.get("external_id");
    let doc_kind: String = row.get("doc_kind");
    let projected_kind = (doc_kind != "content").then_some(doc_kind);
    expected_page_kinds.insert(external_id, projected_kind.clone());
    expected_page_kinds.insert(doc_id.to_string(), projected_kind);
  }

  let root_overview_external_id: Option<String> = sqlx::query_scalar(
    "SELECT d.external_id
     FROM public.workspace_overview_documents wod
     JOIN public.docs d ON d.id = wod.doc_id
     WHERE wod.workspace_id = $1
       AND wod.folder_id IS NULL
       AND wod.folder_deleted_at IS NULL
       AND d.deleted_at IS NULL
     LIMIT 1",
  )
  .bind(workspace_id)
  .fetch_optional(&mut *tx)
  .await?;

  let delta = yjs::reconcile_root_doc_kind_and_overview_projection(
    &root_bytes,
    &expected_page_kinds,
    root_overview_external_id.as_deref(),
  )
  .map_err(|error| DocKindCutoverError::Projection(format!("workspace {workspace_id}: {error}")))?;

  if delta.is_empty() {
    tx.rollback().await?;
    return Ok(false);
  }

  let persisted = SqlxDocStore::append_lifecycle_delta(&mut tx, workspace_id, workspace_id, delta)
    .await
    .map_err(|error| DocKindCutoverError::Projection(error.to_string()))?;
  SqlxDocStore::append_workspace_doc_broadcast_outbox(
    &mut tx,
    workspace_id,
    workspace_id,
    None,
    "doc_kind_cutover_root_projection",
    &[persisted],
  )
  .await
  .map_err(|error| DocKindCutoverError::Projection(error.to_string()))?;
  tx.commit().await?;
  debug!(%workspace_id, "emitted batched Stage-2 rootYDoc doc_kind/overview projection");
  Ok(true)
}

async fn reconcile_workspace_organizer_projection(
  pool: &PgPool,
  workspace_id: Uuid,
) -> Result<bool, DocKindCutoverError> {
  let mut tx = pool.begin().await?;
  let organizer_id: Option<Uuid> = sqlx::query_scalar(
    "SELECT id
     FROM public.docs
     WHERE workspace_id = $1
       AND external_id = $2
       AND deleted_at IS NULL",
  )
  .bind(workspace_id)
  .bind(format!("db${workspace_id}$folders"))
  .fetch_optional(&mut *tx)
  .await?;
  let Some(organizer_id) = organizer_id else {
    tx.rollback().await?;
    return Ok(false);
  };

  sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
    .bind(workspace_document_lock_key(workspace_id, organizer_id))
    .execute(&mut *tx)
    .await?;

  let organizer_bytes = SqlxDocStore::load_full_doc_in_tx(&mut tx, workspace_id, organizer_id)
    .await
    .map_err(|error| DocKindCutoverError::Projection(error.to_string()))?;
  if organizer_bytes.is_empty() {
    tx.rollback().await?;
    return Ok(false);
  }

  let overview_docs = sqlx::query(
    "SELECT id, external_id
     FROM public.docs
     WHERE workspace_id = $1 AND doc_kind = 'overview'",
  )
  .bind(workspace_id)
  .fetch_all(&mut *tx)
  .await?;
  let mut overview_doc_keys = HashSet::with_capacity(overview_docs.len() * 2);
  for row in overview_docs {
    let doc_id: Uuid = row.get("id");
    let external_id: String = row.get("external_id");
    overview_doc_keys.insert(external_id);
    overview_doc_keys.insert(doc_id.to_string());
  }

  let folder_bindings = sqlx::query(
    "SELECT wod.folder_id, d.external_id
     FROM public.workspace_overview_documents wod
     JOIN public.docs d ON d.id = wod.doc_id
     WHERE wod.workspace_id = $1
       AND wod.folder_id IS NOT NULL
       AND wod.folder_deleted_at IS NULL
       AND d.deleted_at IS NULL",
  )
  .bind(workspace_id)
  .fetch_all(&mut *tx)
  .await?;
  let mut folder_overviews = HashMap::with_capacity(folder_bindings.len());
  for row in folder_bindings {
    let folder_id: String = row.get("folder_id");
    let external_id: String = row.get("external_id");
    folder_overviews.insert(folder_id, external_id);
  }

  let reconciled = myoxus_application::organizer::reconcile_organizer_overview_projections(
    &organizer_bytes,
    workspace_id,
    &overview_doc_keys,
    &folder_overviews,
  )
  .map_err(|error| DocKindCutoverError::Projection(format!("workspace {workspace_id}: {error}")))?;

  if reconciled.update.is_empty() {
    tx.rollback().await?;
    return Ok(false);
  }

  let persisted = SqlxDocStore::append_lifecycle_delta(&mut tx, workspace_id, organizer_id, reconciled.update)
    .await
    .map_err(|error| DocKindCutoverError::Projection(error.to_string()))?;
  SqlxDocStore::append_workspace_doc_broadcast_outbox(
    &mut tx,
    organizer_id,
    workspace_id,
    None,
    "doc_kind_cutover_organizer_projection",
    &[persisted],
  )
  .await
  .map_err(|error| DocKindCutoverError::Projection(error.to_string()))?;
  tx.commit().await?;
  debug!(
    %workspace_id,
    removed_doc_links = reconciled.removed_entry_ids.len(),
    updated_folders = reconciled.updated_folder_ids.len(),
    "emitted batched Stage-2 Organizer overview projection"
  );
  Ok(true)
}
