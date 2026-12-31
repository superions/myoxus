//! SQLx-backed document store implementation.
//!
//! [`SqlxDocStore`] implements the [`DocStore`] application port against
//! PostgreSQL. It stores document metadata, Yjs update payloads with
//! sequence numbers, compacted snapshots, history entries for rollback,
//! and per-document permission records.

use std::collections::BTreeSet;

use futures_util::TryStreamExt;

use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::doc::{
  DocContentMutationCommit, DocDeleteCandidate, DocHistoryEntry, DocHistoryMetadataEntry, DocStore,
  PageLifecycleAuditState, PageLifecycleDelta, SourceRetirementOwnership, canonical_yjs_revision,
};
use myoxus_application::feature_bundle::FeatureInput;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row, postgres::PgRow};
use tracing::{debug, error, info};
use uuid::Uuid;
use yrs::{ReadTxn, Transact};

use myoxus_domain::entities::{Doc as DocModel, DocKind, DocRole};

use crate::document_metadata::initial_sync_audit::workspace_document_first_create_lock_key;

mod history;
pub mod inventory;
mod lifecycle;
mod load;
mod metadata;
mod organizer_retirement;
mod permissions;
pub(crate) mod reference_lineage;
mod registration;
mod snapshots;
pub(crate) use snapshots::ReplaceDocumentSnapshot;
mod updates;
mod views;
mod word_doc;
mod workbook;

use crate::document_version::edit_capture_state::{self, lock_key as workspace_document_lock_key};

pub(crate) const HISTORY_SERIALIZATION_CONFLICT: &str = "document history capture serialization conflict";

fn is_history_serialization_conflict(error: &myoxus_application::doc::history::HistoryCaptureError) -> bool {
  matches!(
    error,
    myoxus_application::doc::history::HistoryCaptureError::Repository(
      myoxus_domain::repositories::RepositoryError::Conflict(HISTORY_SERIALIZATION_CONFLICT)
    )
  )
}

fn history_capture_lock_error(error: sqlx::Error) -> myoxus_application::doc::history::HistoryCaptureError {
  if is_serialization_failure(&error) {
    return myoxus_domain::repositories::RepositoryError::Conflict(HISTORY_SERIALIZATION_CONFLICT).into();
  }
  SqlxDocStore::map_db_err(error).into()
}

fn history_mutation_error(error: MutationWriteError) -> myoxus_application::doc::history::HistoryCaptureError {
  match error {
    MutationWriteError::Serialization => {
      myoxus_domain::repositories::RepositoryError::Conflict(HISTORY_SERIALIZATION_CONFLICT).into()
    }
    MutationWriteError::Operation(err) => err.into(),
  }
}

fn is_serialization_failure(error: &sqlx::Error) -> bool {
  error.as_database_error().and_then(|error| error.code()).as_deref() == Some("40001")
}

/// Parsed Yjs title/trash snapshot captured before acquiring advisory locks so
/// post-lock revalidation can compare against fresh SQL rows without reloading
/// or re-merging Yjs when the target document's revision did not advance.
pub(super) enum TitleLockYjsSummary {
  Leaf {
    current_title: Option<String>,
    projected_title: String,
  },
  Root {
    pages: Vec<yjs::TrashEntry>,
  },
}

/// Candidate lock set together with the observed revision and parsed Yjs state
/// from the same read, used by `push_update` and `push_revision_checked_update`
/// to avoid redundant post-lock reloads and root projections.
pub(super) struct TitleLockCandidateResolution {
  pub(super) candidates: BTreeSet<Uuid>,
  pub(super) revision: (Option<i64>, Option<i64>),
  pub(super) projected_root: Option<Vec<u8>>,
  pub(super) yjs_summary: Option<TitleLockYjsSummary>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum MutationWriteError {
  #[error("document write serialization conflict")]
  Serialization,
  #[error(transparent)]
  Operation(AuthError),
}

impl From<sqlx::Error> for MutationWriteError {
  fn from(error: sqlx::Error) -> Self {
    if is_serialization_failure(&error) {
      Self::Serialization
    } else {
      Self::Operation(SqlxDocStore::map_db_err(error))
    }
  }
}

impl From<AuthError> for MutationWriteError {
  fn from(error: AuthError) -> Self {
    Self::Operation(error)
  }
}

impl From<MutationWriteError> for AuthError {
  fn from(error: MutationWriteError) -> Self {
    match error {
      MutationWriteError::Serialization => {
        Self::InvalidInput("MIX_DOCUMENT_MUTATION_CONFLICT: document changed during capture".into())
      }
      MutationWriteError::Operation(error) => error,
    }
  }
}

fn map_history_metadata(row: &PgRow) -> AuthResult<DocHistoryMetadataEntry> {
  let origin = row
    .get::<Option<String>, _>("origin")
    .map(|value| {
      myoxus_application::doc::history::DocHistoryOrigin::parse(&value)
        .ok_or_else(|| AuthError::Storage(format!("unknown document history origin: {value}")))
    })
    .transpose()?;
  Ok(DocHistoryMetadataEntry {
    id: row.get("id"),
    doc_id: row.get("doc_id"),
    workspace_id: row.get("workspace_id"),
    created_at: row.get("created_at"),
    origin,
    actor_id: row.get("actor_id"),
    actor_name: row.get("actor_name"),
    actor_avatar_key: row.get("actor_avatar_key"),
  })
}

fn map_history_row(row: PgRow) -> AuthResult<DocHistoryEntry> {
  let metadata = map_history_metadata(&row)?;
  Ok(DocHistoryEntry {
    id: metadata.id,
    doc_id: metadata.doc_id,
    workspace_id: metadata.workspace_id,
    snapshot: row.get("snapshot"),
    created_at: metadata.created_at,
    origin: metadata.origin,
    actor_id: metadata.actor_id,
    actor_name: metadata.actor_name,
    actor_avatar_key: metadata.actor_avatar_key,
  })
}

/// PostgreSQL-backed implementation of [`DocStore`].
pub struct SqlxDocStore {
  /// Database connection pool.
  pool: PgPool,
  database_templates: Option<FeatureInput<myoxus_application::database::DatabaseStarterTemplateCatalog>>,
  /// Optional Redis cache for quota checks (P38 performance optimization).
  /// When present, quota and usage are read from cache first, falling back
  /// to DB on cache miss. Write-through updates cache after each write.
  quota_cache: Option<std::sync::Arc<crate::quota_cache::QuotaCache>>,
  /// Default workspace storage quota in MB. 0 = unlimited.
  default_workspace_quota_mb: u64,
  field_capture_default_locale: String,
}

enum ContentChange<'a> {
  Semantic(&'a yjs::DocumentMutation),
  Snapshot(&'a [u8]),
}

impl SqlxDocStore {
  async fn hard_delete_doc_scoped_inner(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    expected_revision: Option<(i64, SourceRetirementOwnership)>,
  ) -> AuthResult<bool> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let organizer_id: Option<Uuid> =
      sqlx::query_scalar("SELECT id FROM docs WHERE workspace_id=$1 AND external_id=$2 AND deleted_at IS NULL")
        .bind(workspace_id)
        .bind(format!("db${workspace_id}$folders"))
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    let external_id: Option<String> =
      sqlx::query_scalar("SELECT external_id FROM docs WHERE id = $1 AND workspace_id = $2")
        .bind(doc_id)
        .bind(workspace_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::map_db_err)?
        .flatten();
    let key = external_id.clone().unwrap_or_else(|| doc_id.to_string());
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
      .bind(workspace_document_first_create_lock_key(workspace_id, &key))
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    // Resolve the complete root/leaf/Organizer lock set before acquiring it;
    // adding a lower UUID later would invert the sync writer's lock ordering.
    let mut lock_ids = BTreeSet::from([workspace_id, doc_id]);
    lock_ids.extend(organizer_id);
    for locked_doc_id in lock_ids {
      sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
        .bind(workspace_document_lock_key(workspace_id, locked_doc_id))
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    }
    // Revalidate after waiting: Move may have transferred the identity while
    // this delete was acquiring the same canonical document locks.
    let exists = sqlx::query_scalar::<_, i32>("SELECT 1 FROM docs WHERE id = $1 AND workspace_id = $2 FOR UPDATE")
      .bind(doc_id)
      .bind(workspace_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    if exists.is_none() {
      return Ok(false);
    }
    if let Some((expected, ownership)) = expected_revision {
      let actual: i64 = sqlx::query_scalar("SELECT GREATEST(COALESCE((SELECT MAX(sequence) FROM doc_updates WHERE workspace_id=$1 AND doc_id=$2),0),COALESCE((SELECT last_sequence FROM doc_snapshots WHERE workspace_id=$1 AND doc_id=$2),0))")
        .bind(workspace_id).bind(doc_id).fetch_one(&mut *tx).await.map_err(Self::map_db_err)?;
      if actual != expected {
        return Err(AuthError::InvalidInput("TEMPLATE_SOURCE_CONTENT_CHANGED".into()));
      }
      let owned: Option<Uuid> = match ownership {
        SourceRetirementOwnership::ManagedAssignment => sqlx::query_scalar("SELECT i.id FROM document_template_state t JOIN workspace_template_instances i ON i.workspace_doc_id=t.doc_id AND (t.instance_id IS NULL OR i.id=t.instance_id) AND (t.template_id IS NULL OR i.template_id=t.template_id) AND (t.revision_id IS NULL OR i.revision_id=t.revision_id) JOIN workspace_template_policies p ON p.workspace_id=i.workspace_id AND p.template_id=i.template_id WHERE t.doc_id=$2 AND t.state IN ('seeded','managed') AND i.workspace_id=$1 AND i.workspace_doc_id=$2 AND i.state='retired' AND p.is_enabled AND p.selection_mode='published' AND p.provisioning_mode='managed_until_local_edit' FOR UPDATE OF i,p,t")
          .bind(workspace_id).bind(doc_id).fetch_optional(&mut *tx).await.map_err(Self::map_db_err)?,
        SourceRetirementOwnership::ConfirmedUnboundTemplate => sqlx::query_scalar("SELECT t.doc_id FROM document_template_state t WHERE t.doc_id=$2 AND t.state IN ('seeded','managed','detached') AND t.template_id IS NULL AND t.instance_id IS NULL AND t.revision_id IS NULL AND NOT EXISTS(SELECT 1 FROM workspace_template_instances i WHERE i.workspace_id=$1 AND (i.workspace_doc_id=$2 OR i.workspace_doc_key=$3 OR i.workspace_doc_key=$2::text)) FOR UPDATE OF t")
          .bind(workspace_id).bind(doc_id).bind(&key).fetch_optional(&mut *tx).await.map_err(Self::map_db_err)?,
      };
      if owned.is_none() {
        return Err(AuthError::InvalidInput("TEMPLATE_SOURCE_OWNERSHIP_CHANGED".into()));
      }
    }
    crate::template_registry::reject_managed_source_write(&mut tx, workspace_id, doc_id).await?;
    if registration::normal_page(workspace_id, &key) {
      sqlx::query(
        "INSERT INTO page_registration_evidence (workspace_id, external_id, doc_id, state)
         VALUES ($1, $2, $3, 'deleted')
         ON CONFLICT (workspace_id, external_id) DO UPDATE SET state = 'deleted'",
      )
      .bind(workspace_id)
      .bind(&key)
      .bind(doc_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      // Close the interval between the caller's root removal and this delete.
      // A previously unseen stale entry may have arrived during that interval.
      let root = Self::load_full_doc_in_tx(&mut tx, workspace_id, workspace_id).await?;
      let removal = yjs::remove_pages_from_root_doc(&root, std::slice::from_ref(&key)).map_err(AuthError::Storage)?;
      if removal.removed_entries > 0 {
        let root = Self::append_lifecycle_delta(&mut tx, workspace_id, workspace_id, removal.update).await?;
        Self::append_workspace_doc_broadcast_outbox(&mut tx, doc_id, workspace_id, None, "page_registration", &[root])
          .await?;
      }
    }
    let mut doc_keys = vec![doc_id.to_string()];
    if let Some(external_id) = external_id
      && external_id != doc_id.to_string()
    {
      doc_keys.push(external_id);
    }

    // Organizer rows are CRDT references, not SQL foreign keys. Commit their
    // tombstones/index removal with the identity deletion and realtime outbox.
    if let Some(organizer_id) = organizer_id {
      let payload = Self::load_full_doc_in_tx(&mut tx, workspace_id, organizer_id).await?;
      let removal =
        myoxus_application::organizer::remove_document_links(&payload, workspace_id, workspace_id, &doc_keys).map_err(
          |error| {
            tracing::error!(%workspace_id, %doc_id, %organizer_id, phase="permanent_delete", error_kind=error.diagnostic_kind(), "document_delete.organizer_projection_failed");
            AuthError::Storage(
              "DOC_DELETE_ORGANIZER_DECODE_FAILED: folder references could not be read; document was not deleted"
                .into(),
            )
          },
        )?;
      if !removal.update.is_empty() {
        let delta = Self::append_lifecycle_delta(&mut tx, workspace_id, organizer_id, removal.update).await?;
        Self::append_workspace_doc_broadcast_outbox(
          &mut tx,
          doc_id,
          workspace_id,
          None,
          "document_permanent_delete",
          &[delta],
        )
        .await?;
      }
      debug!(%workspace_id, %doc_id, organizer_entries_removed = removal.entry_ids.len(), "document_delete.organizer_projected");
    }

    // Remove explicitly owned update data before the document identity.
    sqlx::query("DELETE FROM doc_updates WHERE workspace_id = $1 AND doc_id = $2")
      .bind(workspace_id)
      .bind(doc_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

    sqlx::query("DELETE FROM doc_snapshots WHERE workspace_id = $1 AND doc_id = $2")
      .bind(workspace_id)
      .bind(doc_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

    // These denormalized context tables intentionally store client-facing
    // document keys as TEXT and therefore cannot rely on docs(id) FK cascades.
    sqlx::query(
      "DELETE FROM copilot_embeddings WHERE workspace_id = $1 AND source_type = 'doc' AND source_id = ANY($2)",
    )
    .bind(workspace_id)
    .bind(&doc_keys)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    sqlx::query(
      "DELETE FROM copilot_context_items
       WHERE item_type = 'doc'
         AND item_ref = ANY($1)
         AND context_id IN (SELECT id FROM copilot_contexts WHERE workspace_id = $2)",
    )
    .bind(&doc_keys)
    .bind(workspace_id)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    let workbook = Self::is_workbook_in_tx(&mut tx, doc_id).await?;
    let word_doc = if workbook {
      false
    } else {
      Self::is_word_doc_in_tx(&mut tx, doc_id).await?
    };
    if workbook || word_doc {
      Self::lock_storage_in_tx(&mut tx, workspace_id).await?;
    }
    // Delete the workspace-scoped identity last; its foreign-key cascades then
    // remove every remaining relational dependent.
    let deleted = sqlx::query("DELETE FROM docs WHERE id = $1 AND workspace_id = $2")
      .bind(doc_id)
      .bind(workspace_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?
      .rows_affected()
      > 0;

    if deleted && (workbook || word_doc) {
      Self::recompute_workspace_snapshot_storage_stats_in_tx(&mut tx, workspace_id).await?;
    }
    tx.commit().await.map_err(Self::map_db_err)?;
    if deleted
      && (workbook || word_doc)
      && let Some(cache) = &self.quota_cache
    {
      cache.invalidate_usage(workspace_id).await;
    }
    info!(%workspace_id, %doc_id, outcome = "deleted", "document_delete.committed");
    Ok(deleted)
  }

  fn map_document_mutation_error(error: yjs::DocumentMutationError) -> AuthError {
    match error {
      yjs::DocumentMutationError::TargetNotFound => {
        AuthError::InvalidInput("MIX_DOCUMENT_MUTATION_TARGET_NOT_FOUND".to_string())
      }
      yjs::DocumentMutationError::AmbiguousHeading => {
        AuthError::InvalidInput("MIX_DOCUMENT_MUTATION_TARGET_AMBIGUOUS".to_string())
      }
      yjs::DocumentMutationError::EmptyFragment => {
        AuthError::InvalidInput("MIX_DOCUMENT_MUTATION_FRAGMENT_EMPTY".to_string())
      }
      yjs::DocumentMutationError::InvalidFragment => {
        AuthError::InvalidInput("MIX_DOCUMENT_MUTATION_FRAGMENT_INVALID".to_string())
      }
      yjs::DocumentMutationError::InvalidTextRange => {
        AuthError::InvalidInput("MIX_DOCUMENT_MUTATION_TEXT_RANGE_INVALID".to_string())
      }
      yjs::DocumentMutationError::ExpectedTextMismatch => {
        AuthError::InvalidInput("MIX_DOCUMENT_MUTATION_EXPECTED_TEXT_MISMATCH".to_string())
      }
      yjs::DocumentMutationError::MoveCycle => AuthError::InvalidInput("MIX_DOCUMENT_MUTATION_MOVE_CYCLE".to_string()),
      yjs::DocumentMutationError::InvalidBlockProperties => {
        AuthError::InvalidInput("MIX_DOCUMENT_MUTATION_BLOCK_PROPERTIES_INVALID".to_string())
      }
      yjs::DocumentMutationError::InvalidDocument | yjs::DocumentMutationError::MissingContentRoot => {
        AuthError::Storage("canonical Yjs document state is invalid".to_string())
      }
    }
  }

  /// Shared normal-page boundary for automatic capture and change windows.
  /// Roots, database/userdata records, retired identities and trash are excluded.
  async fn normal_document_eligible_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
  ) -> AuthResult<bool> {
    edit_capture_state::eligible(tx, workspace_id, doc_id)
      .await
      .map_err(Self::map_db_err)
  }

  async fn mark_edit_capture_dirty_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    revision: i64,
  ) -> AuthResult<bool> {
    edit_capture_state::mark_dirty(tx, workspace_id, doc_id, revision)
      .await
      .map_err(Self::map_db_err)
  }

  /// Current-state capture acknowledges its materialized revision; naming an
  /// older snapshot does not acknowledge pending automatic work.
  async fn acknowledge_edit_capture_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    content_hash: &[u8],
  ) -> Result<(), myoxus_application::doc::history::HistoryCaptureError> {
    let revision: i64 = sqlx::query_scalar(
      "SELECT GREATEST(
      COALESCE((SELECT MAX(sequence) FROM doc_updates WHERE workspace_id=$1 AND doc_id=$2),0),
      COALESCE((SELECT last_sequence FROM doc_snapshots WHERE workspace_id=$1 AND doc_id=$2),0))",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(history_capture_lock_error)?;
    edit_capture_state::acknowledge(
      tx,
      workspace_id,
      doc_id,
      revision,
      content_hash,
      None,
      chrono::Utc::now(),
    )
    .await
    .map_err(history_capture_lock_error)
  }
  async fn capture_history_in_tx(
    &self,
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    provenance: myoxus_application::doc::history::HistoryCaptureProvenance,
    named: Option<myoxus_application::doc::history::NamedHistoryCapture>,
  ) -> Result<myoxus_application::doc::history::HistoryCapture, myoxus_application::doc::history::HistoryCaptureError>
  {
    use crate::document_metadata::PgDocumentMetadataRepository;
    use crate::document_version::PgDocumentVersionRepository;
    use myoxus_application::doc::history::HistoryCapture;
    use myoxus_domain::entities::{DocumentVersion, DocumentVersionCreateInput};

    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
      .bind(workspace_document_lock_key(workspace_id, doc_id))
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
    sqlx::query_scalar::<_, i32>(
      "SELECT 1 FROM docs WHERE id = $1 AND workspace_id = $2 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(doc_id)
    .bind(workspace_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(history_capture_lock_error)?
    .ok_or_else(|| AuthError::NotFound("document".into()))?;

    let snapshot = Self::load_full_doc_in_tx(tx, workspace_id, doc_id).await?;
    let workbook = Self::workbook_capture_in_tx(tx, doc_id)
      .await
      .map_err(history_capture_lock_error)?;
    let word_doc = if workbook.is_some() {
      None
    } else {
      Self::word_doc_capture_in_tx(tx, doc_id)
        .await
        .map_err(history_capture_lock_error)?
    };
    let content_hash = if let Some((_, hash)) = &workbook {
      hash.clone()
    } else if let Some((package_id, is_original)) = word_doc {
      Self::word_doc_history_content_hash(package_id, is_original, &snapshot)
    } else {
      Sha256::digest(&snapshot).to_vec()
    };
    let field_capture = if workbook.is_some() || word_doc.is_some() {
      None
    } else {
      crate::document_field_capture::FieldCapture::load(
        tx,
        workspace_id,
        doc_id,
        provenance.actor_id,
        &self.field_capture_default_locale,
        &snapshot,
      )
      .await?
    };
    let comparison = field_capture.as_ref().map(|capture| capture.comparison()).transpose()?;
    if named.as_ref().is_some_and(|request| request.skip_unchanged) {
      type LatestDocumentVersionRow = (Vec<u8>, serde_json::Value, Uuid, Option<Vec<u8>>, Option<Uuid>, bool);
      let latest: Option<LatestDocumentVersionRow> = sqlx::query_as(
        "SELECT h.snapshot, v.metadata, v.id,
                workbook_content_hash(h.doc_id, h.workbook_revision_id, h.workbook_linked_sheets),
                h.word_doc_package_id, h.word_doc_is_original
         FROM document_version v
         JOIN doc_histories h ON h.id = v.doc_history_id
         WHERE v.doc_id = $1
         ORDER BY v.created_at DESC, h.id DESC
         LIMIT 1",
      )
      .bind(doc_id)
      .fetch_optional(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
      let unchanged = if let Some((latest, metadata, version_id, previous_hash, prev_word_pkg, prev_word_orig)) = latest
      {
        match (&comparison, &field_capture) {
          (Some(comparison), Some(fields)) => {
            metadata
              .get("nativeFieldComparison")
              .and_then(serde_json::Value::as_str)
              == Some(comparison.as_str())
              && fields.version_matches_frozen(&latest, version_id)?
          }
          _ if workbook.is_some() => previous_hash.as_ref() == Some(&content_hash),
          _ if word_doc.is_some() => prev_word_pkg
            .is_some_and(|pkg_id| Self::word_doc_history_content_hash(pkg_id, prev_word_orig, &latest) == content_hash),
          _ => Sha256::digest(&latest)[..] == content_hash,
        }
      } else {
        false
      };
      if unchanged {
        Self::acknowledge_edit_capture_in_tx(tx, workspace_id, doc_id, &content_hash).await?;
        return Ok(HistoryCapture::Unchanged);
      }
    }

    let captured_at = chrono::Utc::now();
    // Reserve the actual label and numeric version exactly once, before the
    // immutable body is materialized. Both reservations roll back with capture.
    let mut pending_version = if let Some(request) = named {
      let counter = match &request.label.counter_key {
        Some(key) => Some(PgDocumentVersionRepository::next_counter_in_tx(tx, doc_id, key).await?),
        None => None,
      };
      let label = request.label.render(counter)?;
      let version_no = if label.counter_key.as_deref() == Some("seq") {
        label
          .counter_value
          .ok_or_else(|| AuthError::Storage("version counter unavailable".into()))?
      } else {
        PgDocumentVersionRepository::next_counter_in_tx(tx, doc_id, "seq").await?
      };
      let mut version = DocumentVersion::new_for_create(DocumentVersionCreateInput {
        id: Uuid::new_v4(),
        doc_id,
        workspace_id,
        doc_history_id: 0,
        label: label.label,
        description: request.description,
        event: request.event,
        kind: request.kind,
        created_by: request.actor_id,
        created_at: captured_at,
        is_pinned: false,
        is_protected: false,
        policy_id: label.policy_id,
        policy_snapshot: serde_json::json!({}),
        content_hash: None,
        metadata: comparison.as_ref().map_or_else(
          || serde_json::json!({}),
          |value| serde_json::json!({"nativeFieldComparison":value}),
        ),
      });
      version.version_no = Some(version_no);
      Some(version)
    } else {
      None
    };
    let frozen = match &field_capture {
      Some(capture) => capture.freeze(&snapshot, pending_version.as_ref())?,
      None => snapshot.clone(),
    };
    let history_id: i64 = sqlx::query_scalar(
      "INSERT INTO doc_histories (doc_id, workspace_id, snapshot, created_at, origin, actor_id, reference_workspace_id, workbook_revision_id, workbook_linked_sheets, word_doc_package_id, word_doc_is_original)
       VALUES ($1, $2, $3, $4, $5, $6, $2, $7, (SELECT linked_sheets FROM document_workbooks WHERE doc_id=$1 AND head_revision_id=$7), $8, $9) RETURNING id",
    )
    .bind(doc_id)
    .bind(workspace_id)
    .bind(&frozen)
    .bind(captured_at)
    .bind(provenance.origin.as_str())
    .bind(provenance.actor_id)
    .bind(workbook.as_ref().map(|(revision, _)| *revision))
    .bind(word_doc.map(|(pkg_id, _)| pkg_id))
    .bind(word_doc.is_some_and(|(_, is_orig)| is_orig))
    .fetch_one(&mut **tx)
    .await
    .map_err(history_capture_lock_error)?;

    if workbook.is_none() && word_doc.is_none() {
      Self::capture_history_calc_embeds_in_tx(tx, workspace_id, doc_id, history_id, &frozen)
        .await
        .map_err(history_capture_lock_error)?;
    }
    if word_doc.is_some() {
      Self::capture_history_blob_pins_in_tx(tx, workspace_id, doc_id, history_id, &frozen).await?;
    }

    crate::history_git_sync::record_history_capture(tx, workspace_id, history_id)
      .await
      .map_err(history_capture_lock_error)?;

    Self::acknowledge_edit_capture_in_tx(tx, workspace_id, doc_id, &content_hash).await?;

    let result = if let Some(mut version) = pending_version.take() {
      version.doc_history_id = history_id;
      version.content_hash = Some(hex::encode(if field_capture.is_some() {
        Sha256::digest(&frozen).to_vec()
      } else {
        content_hash
      }));
      let version = PgDocumentVersionRepository::create_in_tx(tx, &version).await?;
      PgDocumentMetadataRepository::mark_current_version_in_tx(tx, doc_id, version.id, captured_at, version.created_by)
        .await?;
      HistoryCapture::Version(Box::new(version))
    } else {
      HistoryCapture::Snapshot(history_id)
    };
    Ok(result)
  }
  /// Caller must hold the document's advisory write lock. Rename and semantic
  /// edits share this check so a precondition cannot race either write owner.
  async fn check_content_revision_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    expected_sequence: Option<i64>,
  ) -> AuthResult<()> {
    let Some(expected_sequence) = expected_sequence else {
      return Ok(());
    };
    if expected_sequence < 0 {
      return Err(AuthError::InvalidInput(
        "expected revision must be non-negative".to_string(),
      ));
    }
    let current_sequence: i64 = sqlx::query_scalar(
      "SELECT GREATEST(
        COALESCE((SELECT MAX(sequence) FROM doc_updates WHERE workspace_id=$1 AND doc_id=$2),0),
        COALESCE((SELECT last_sequence FROM doc_snapshots WHERE workspace_id=$1 AND doc_id=$2),0))",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    if expected_sequence != current_sequence {
      return Err(AuthError::InvalidInput(format!(
        "MIX_DOCUMENT_MUTATION_CONFLICT: expected revision {expected_sequence}, current revision {current_sequence}"
      )));
    }
    Ok(())
  }

  async fn mutate_content_once(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    actor_user_id: Option<Uuid>,
    mutation: &yjs::DocumentMutation,
    capture_recovery_history: bool,
    expected_sequence: Option<i64>,
  ) -> Result<DocContentMutationCommit, MutationWriteError> {
    let mut tx = self.pool.begin().await?;
    Self::require_standard_page_in_tx(&mut tx, doc_id).await?;
    let current = Self::load_full_doc_in_tx(&mut tx, workspace_id, doc_id).await?;
    let preview = yjs::apply_document_mutation(&current, mutation).map_err(Self::map_document_mutation_error)?;
    let mut locked_docs = BTreeSet::from([doc_id]);
    locked_docs
      .extend(Self::title_projection_lock_candidates_in_tx(&mut tx, workspace_id, doc_id, &preview.delta).await?);
    tx.rollback().await?;

    let mut tx = self.pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
      .execute(&mut *tx)
      .await?;
    for locked_doc_id in locked_docs.iter().copied() {
      sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
        .bind(workspace_document_lock_key(workspace_id, locked_doc_id))
        .execute(&mut *tx)
        .await?;
    }
    let result = self
      .mutate_content_in_tx(
        &mut tx,
        workspace_id,
        doc_id,
        actor_user_id,
        ContentChange::Semantic(mutation),
        capture_recovery_history,
        expected_sequence,
        locked_docs.contains(&workspace_id),
      )
      .await?;
    tx.commit().await?;
    Ok(result)
  }

  #[allow(clippy::too_many_arguments)]
  async fn mutate_content_in_tx(
    &self,
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    actor_user_id: Option<Uuid>,
    mutation: ContentChange<'_>,
    capture_recovery_history: bool,
    expected_sequence: Option<i64>,
    project_root_title: bool,
  ) -> Result<DocContentMutationCommit, MutationWriteError> {
    crate::mcp_idempotency::lock_document_write(tx, actor_user_id).await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
      .bind(workspace_document_lock_key(workspace_id, doc_id))
      .execute(&mut **tx)
      .await?;

    // Under the capture snapshot a writer that committed while the advisory
    // lock was awaited must conflict, not be overwritten using an older leaf.
    let doc_kind = sqlx::query_scalar::<_, String>(
      "SELECT doc_kind FROM docs WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(doc_kind) = doc_kind else {
      return Err(AuthError::NotFound("document".to_string()).into());
    };
    Self::require_standard_page_in_tx(tx, doc_id).await?;
    // Semantic edits and user-initiated restores never target `system` docs
    // (workspace roots, Organizer `db$*`, `userdata$*`). System-actor snapshot
    // rollback (`rollback_to_history`) remains permitted for workspace roots.
    if DocKind::from_storage(&doc_kind) == DocKind::System
      && (matches!(mutation, ContentChange::Semantic(_)) || actor_user_id.is_some())
    {
      return Err(AuthError::NotFound("document".to_string()).into());
    }

    crate::document_metadata::reject_guide_content_write(tx, doc_id).await?;

    let snapshot =
      sqlx::query("SELECT payload, last_sequence FROM doc_snapshots WHERE workspace_id = $1 AND doc_id = $2")
        .bind(workspace_id)
        .bind(doc_id)
        .fetch_optional(&mut **tx)
        .await?;
    let (snapshot_payload, last_sequence) = snapshot
      .map(|row| (row.get::<Vec<u8>, _>("payload"), row.get::<i64, _>("last_sequence")))
      .unwrap_or_else(|| (Vec::new(), -1));
    Self::check_content_revision_in_tx(tx, workspace_id, doc_id, expected_sequence).await?;
    let tail = sqlx::query_scalar::<_, Vec<u8>>(
      "SELECT payload FROM doc_updates
       WHERE workspace_id = $1 AND doc_id = $2 AND sequence > $3
       ORDER BY sequence ASC",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .bind(last_sequence)
    .fetch_all(&mut **tx)
    .await?;
    let mut updates = Vec::with_capacity(tail.len() + 1);
    if !snapshot_payload.is_empty() {
      updates.push(snapshot_payload);
    }
    updates.extend(tail);
    let current = if updates.is_empty() {
      yrs::Doc::new().transact().encode_diff_v1(&yrs::StateVector::default())
    } else {
      yjs::merge_updates(updates).map_err(|_| AuthError::Storage("persisted Yjs state is invalid".to_string()))?
    };

    let operation = match &mutation {
      ContentChange::Semantic(mutation) => mutation.name(),
      ContentChange::Snapshot(_) => "restore_snapshot",
    };
    let is_semantic_edit = matches!(&mutation, ContentChange::Semantic(_));
    // A restore still records intentional history when its captured state is
    // current; only the change-window producer is suppressed in that case.
    let unchanged_restore = matches!(&mutation, ContentChange::Snapshot(snapshot) if *snapshot == current.as_slice());
    // Validate and derive the entire delta before the first history/data write.
    let mut applied = match mutation {
      ContentChange::Snapshot(snapshot) => {
        let delta = yjs::restore_document_snapshot(&current, snapshot)
          .map_err(|error| AuthError::InvalidInput(error.to_string()))?;
        let state = yjs::merge_updates(vec![current.clone(), delta.clone()])
          .map_err(|_| AuthError::Storage("restored Yjs state is invalid".to_string()))?;
        yjs::DocumentMutationOutput {
          delta,
          state,
          inserted_block_ids: Vec::new(),
          removed_block_ids: Vec::new(),
          updated_block_ids: Vec::new(),
        }
      }
      ContentChange::Semantic(mutation) => {
        yjs::apply_document_mutation(&current, mutation).map_err(Self::map_document_mutation_error)?
      }
    };
    // Only this explicit materialized content operation performs field admission.
    // Raw synchronization and leaf persistence retain their existing fast path.
    let normalized =
      myoxus_application::document_fields::normalize_snapshot(&applied.state).map_err(AuthError::from)?;
    if let Some(delta) = normalized.delta {
      applied.delta = yjs::merge_updates(vec![applied.delta, delta])
        .map_err(|_| AuthError::InvalidInput("MIX_DOCUMENT_FIELD_INVALID".into()))?;
      applied.state = normalized.state;
    }
    if !yjs::preserves_fixed_text(&current, &applied.state)
      .map_err(|_| AuthError::InvalidInput("MIX_DOCUMENT_TEXT_PROTECTED".into()))?
    {
      return Err(AuthError::InvalidInput("MIX_DOCUMENT_TEXT_PROTECTED".into()).into());
    }
    let recovery_history_id = if capture_recovery_history {
      let frozen = match crate::document_field_capture::FieldCapture::load(
        tx,
        workspace_id,
        doc_id,
        actor_user_id,
        &self.field_capture_default_locale,
        &current,
      )
      .await?
      {
        Some(capture) => capture.freeze(&current, None)?,
        None => current.clone(),
      };
      let history_id = sqlx::query_scalar::<_, i64>(
        "INSERT INTO doc_histories (doc_id, workspace_id, snapshot, origin, actor_id, reference_workspace_id)
           VALUES ($1, $2, $3, 'recovery', $4, $2) RETURNING id",
      )
      .bind(doc_id)
      .bind(workspace_id)
      .bind(&frozen)
      .bind(actor_user_id)
      .fetch_one(&mut **tx)
      .await?;
      Self::capture_history_calc_embeds_in_tx(tx, workspace_id, doc_id, history_id, &frozen).await?;
      crate::history_git_sync::record_history_capture(&mut *tx, workspace_id, history_id).await?;
      Some(history_id)
    } else {
      None
    };
    let sequence: i64 = sqlx::query_scalar(
      "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence)
       VALUES ($1, $2, $3,
         GREATEST(
           COALESCE((SELECT MAX(sequence) FROM doc_updates WHERE workspace_id = $2 AND doc_id = $1), 0),
           COALESCE((SELECT last_sequence FROM doc_snapshots WHERE workspace_id = $2 AND doc_id = $1), 0)
         ) + 1)
       RETURNING sequence",
    )
    .bind(doc_id)
    .bind(workspace_id)
    .bind(&applied.delta)
    .fetch_one(&mut **tx)
    .await?;
    sqlx::query("UPDATE docs SET sync_state_vector_v1 = NULL, updated_at = now() WHERE id = $1")
      .bind(doc_id)
      .execute(&mut **tx)
      .await?;
    // Restore owns its named/unnamed head transition in the same transaction.
    if is_semantic_edit {
      crate::document_metadata::PgDocumentMetadataRepository::mark_named_version_dirty_in_tx(tx, doc_id).await?;
    }
    let eligible = edit_capture_state::mark_dirty(tx, workspace_id, doc_id, sequence).await?;
    if eligible
      && !unchanged_restore
      && applied.state != current
      && let Some(actor_id) = actor_user_id
    {
      crate::notification::document_change::accumulate_in_tx(
        tx,
        workspace_id,
        doc_id,
        actor_id,
        sequence,
        chrono::Utc::now(),
      )
      .await?;
    }
    let accepted = PageLifecycleDelta {
      doc_id,
      sequence,
      delta: applied.delta.clone(),
    };
    let mut updates = vec![accepted];
    if let Some(root) =
      Self::project_leaf_title_in_tx(tx, workspace_id, doc_id, chrono::Utc::now(), project_root_title).await?
    {
      updates.push(root);
    }
    Self::append_workspace_doc_broadcast_outbox(tx, doc_id, workspace_id, actor_user_id, operation, &updates).await?;

    let committed = DocContentMutationCommit {
      doc_id,
      sequence,
      delta: applied.delta,
      state: applied.state,
      inserted_block_ids: applied.inserted_block_ids,
      removed_block_ids: applied.removed_block_ids,
      updated_block_ids: applied.updated_block_ids,
      recovery_history_id,
    };
    // Snapshot restoration owns a wider transaction: defer its receipt until
    // recovery, named version, head, relation and audit are complete.
    if is_semantic_edit {
      crate::mcp_idempotency::commit_document_write(
        tx,
        myoxus_application::mcp::McpDocumentWriteCommit::Content {
          commit: &committed,
          operation,
        },
      )
      .await?;
    }
    Ok(committed)
  }
  /// Construct a `SqlxDocStore` from an existing pool.
  pub fn new(pool: PgPool) -> Self {
    Self {
      pool,
      database_templates: None,
      quota_cache: None,
      default_workspace_quota_mb: 0,
      field_capture_default_locale: "en".into(),
    }
  }

  /// YAML fallback only; a committed `i18n.default_locale` override is read in
  /// the capture's transaction alongside user preferences and metadata facts.
  pub fn with_field_capture_default_locale(mut self, locale: String) -> Self {
    self.field_capture_default_locale = locale;
    self
  }

  /// Share the node's validated catalog with atomic Row-content association.
  /// Ordinary page writes need no managed Database admission.
  pub fn with_database_templates(
    mut self,
    catalog: impl Into<FeatureInput<myoxus_application::database::DatabaseStarterTemplateCatalog>>,
  ) -> Self {
    self.database_templates = Some(catalog.into());
    self
  }

  /// Attach a QuotaCache for faster quota enforcement.
  pub fn with_quota_cache(mut self, cache: std::sync::Arc<crate::quota_cache::QuotaCache>) -> Self {
    self.quota_cache = Some(cache);
    self
  }

  /// Configure storage quota defaults from server config.
  pub fn with_quota_config(mut self, default_workspace_quota_mb: u64) -> Self {
    self.default_workspace_quota_mb = default_workspace_quota_mb;
    self
  }

  fn map_db_err(err: sqlx::Error) -> AuthError {
    // PostgreSQL DETAIL and transport strings may contain user values. Retain
    // the structural cause, not the dependency's free-form rendering.
    let database_code = err.as_database_error().and_then(|error| error.code());
    let constraint = err.as_database_error().and_then(|error| error.constraint());
    let table = err.as_database_error().and_then(|error| error.table());
    let error_kind = match &err {
      sqlx::Error::Database(_) => "database",
      sqlx::Error::Io(_) => "io",
      sqlx::Error::Tls(_) => "tls",
      sqlx::Error::PoolTimedOut => "pool_timed_out",
      sqlx::Error::PoolClosed => "pool_closed",
      sqlx::Error::RowNotFound => "row_not_found",
      sqlx::Error::ColumnDecode { .. } => "column_decode",
      sqlx::Error::Decode(_) => "decode",
      sqlx::Error::Protocol(_) => "protocol",
      sqlx::Error::Configuration(_) => "configuration",
      _ => "other_sqlx",
    };
    error!(
      error_kind,
      database_code = database_code.as_deref(),
      constraint,
      table,
      "database error in doc store"
    );
    AuthError::Storage(err.to_string())
  }

  /// Reuse the bounded P04 Yjs materializer while the document advisory lock
  /// and write transaction remain held.
  ///
  /// Snapshot and tail rows cross a capacity-one channel, so semantic replay
  /// checks cannot collect an unbounded second copy of a document. The shared
  /// decoder worker requests the stream only for legacy vectors or delete-set
  /// candidates; contiguous struct-clock updates never read the full state.
  async fn classify_external_candidate(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    candidate: yjs::ValidatedYjsUpdate,
    current_state_vector: Option<Vec<u8>>,
    max_materialization_bytes: usize,
    registration: yjs::page_registration::PageRegistrationRequest,
  ) -> AuthResult<yjs::ClassifiedYjsCandidate> {
    let mut session = candidate
      .classify_with_registration(current_state_vector, max_materialization_bytes, registration)
      .map_err(|_| AuthError::YjsDecoderUnavailable)?;
    match session.plan().await.map_err(|_| AuthError::YjsDecoderUnavailable)? {
      yjs::YjsCandidatePlan::Complete(result) => return Ok(result),
      yjs::YjsCandidatePlan::Materialize => {}
    }
    let producer_result = async {
      let snapshot = sqlx::query(
        "SELECT payload, last_sequence FROM doc_snapshots
         WHERE workspace_id = $1 AND doc_id = $2",
      )
      .bind(workspace_id)
      .bind(doc_id)
      .fetch_optional(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
      let last_sequence = if let Some(row) = snapshot {
        let payload: Vec<u8> = row.get("payload");
        let last_sequence: i64 = row.get("last_sequence");
        if !payload.is_empty() {
          session
            .send_update(payload)
            .await
            .map_err(|_| AuthError::YjsDecoderUnavailable)?;
        }
        last_sequence
      } else {
        -1
      };

      let mut rows = sqlx::query(
        "SELECT payload FROM doc_updates
         WHERE workspace_id = $1 AND doc_id = $2 AND sequence > $3
         ORDER BY sequence ASC",
      )
      .bind(workspace_id)
      .bind(doc_id)
      .bind(last_sequence)
      .fetch(&mut **tx);
      while let Some(row) = rows.try_next().await.map_err(Self::map_db_err)? {
        let payload: Vec<u8> = row.get("payload");
        session
          .send_update(payload)
          .await
          .map_err(|_| AuthError::YjsDecoderUnavailable)?;
      }
      AuthResult::Ok(())
    }
    .await;

    let classified = session.finish().await;
    let classified = classified.map_err(|error| match error {
      yjs::YjsDiffMaterializationError::InputTooLarge => AuthError::DocSyncPayloadTooLarge {
        max_bytes: max_materialization_bytes,
      },
      yjs::YjsDiffMaterializationError::Cancelled => AuthError::DocSyncCancelled,
      yjs::YjsDiffMaterializationError::InvalidStateVector => AuthError::InvalidYjsStateVector,
      yjs::YjsDiffMaterializationError::WorkerUnavailable => AuthError::YjsDecoderUnavailable,
      yjs::YjsDiffMaterializationError::InvalidUpdate | yjs::YjsDiffMaterializationError::ApplyFailed => {
        AuthError::Storage("persisted Yjs document state is invalid".to_string())
      }
    });
    match classified {
      Err(error) => Err(error),
      Ok(classified) => {
        producer_result?;
        Ok(classified)
      }
    }
  }

  fn map_doc_row(&self, row: sqlx::postgres::PgRow) -> DocModel {
    let default_role_str: String = row.get("default_role");
    let default_role = match default_role_str.to_lowercase().as_str() {
      "editor" => myoxus_domain::entities::DocDefaultRole::Editor,
      _ => myoxus_domain::entities::DocDefaultRole::Viewer,
    };

    let doc_kind = myoxus_domain::entities::DocKind::from_storage(row.get::<String, _>("doc_kind").as_str());
    let editor_kind = myoxus_domain::entities::DocEditorKind::parse(row.get::<String, _>("editor_kind").as_str())
      .unwrap_or(myoxus_domain::entities::DocEditorKind::Standard);
    let primary_mode = row.try_get::<Option<String>, _>("primary_mode").ok().flatten();

    DocModel {
      id: row.get("id"),
      external_id: row.get("external_id"),
      workspace_id: row.get("workspace_id"),
      userspace_owner_id: row.get("userspace_owner_id"),
      title: row.get("title"),
      meta: row.get("meta"),
      blocked: row.get("blocked"),
      is_workspace_root: row.get("is_workspace_root"),
      doc_kind,
      editor_kind,
      primary_mode,
      public_mode: row.get("public_mode"),
      default_role,
      created_by: row.get("created_by"),
      updated_by: row.get("updated_by"),
      created_at: row.get("created_at"),
      updated_at: row.get("updated_at"),
      deleted_at: row.get("deleted_at"),
    }
  }

  pub(crate) async fn load_doc_parts_sql_in_tx(
    tx: &mut sqlx::PgConnection,
    workspace_id: Uuid,
    doc_id: Uuid,
  ) -> sqlx::Result<Vec<Vec<u8>>> {
    let snapshot =
      sqlx::query("SELECT payload, last_sequence FROM doc_snapshots WHERE workspace_id = $1 AND doc_id = $2")
        .bind(workspace_id)
        .bind(doc_id)
        .fetch_optional(&mut *tx)
        .await?;
    let (snapshot_payload, last_sequence) = snapshot
      .map(|row| (row.get::<Vec<u8>, _>("payload"), row.get::<i64, _>("last_sequence")))
      .unwrap_or_else(|| (Vec::new(), -1));
    let tail = sqlx::query_scalar::<_, Vec<u8>>(
      "SELECT payload FROM doc_updates
       WHERE workspace_id = $1 AND doc_id = $2 AND sequence > $3
       ORDER BY sequence ASC",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .bind(last_sequence)
    .fetch_all(&mut *tx)
    .await?;
    let mut updates = Vec::with_capacity(tail.len() + usize::from(!snapshot_payload.is_empty()));
    if !snapshot_payload.is_empty() {
      updates.push(snapshot_payload);
    }
    updates.extend(tail);
    Ok(updates)
  }

  async fn load_doc_parts_in_tx(
    tx: &mut sqlx::PgConnection,
    workspace_id: Uuid,
    doc_id: Uuid,
  ) -> AuthResult<Vec<Vec<u8>>> {
    Self::load_doc_parts_sql_in_tx(tx, workspace_id, doc_id)
      .await
      .map_err(Self::map_db_err)
  }

  pub(crate) fn merge_doc_parts(mut updates: Vec<Vec<u8>>) -> AuthResult<Vec<u8>> {
    match updates.len() {
      0 => Ok(Vec::new()),
      1 => Ok(updates.pop().unwrap_or_default()),
      _ => yjs::merge_updates(updates).map_err(|_| AuthError::Storage("persisted Yjs state is invalid".to_string())),
    }
  }

  /// Read a bounded native body in the caller's repeatable-read snapshot. This
  /// keeps recovery attribution, ledger and content on the same read-only view;
  /// the byte check precedes allocation and never returns a truncated update.
  pub async fn load_full_doc_bounded_in_snapshot(
    connection: &mut sqlx::PgConnection,
    workspace_id: Uuid,
    doc_id: Uuid,
    max_bytes: usize,
  ) -> AuthResult<Vec<u8>> {
    let bytes: i64 = sqlx::query_scalar(
      "SELECT COALESCE((SELECT octet_length(payload)::bigint FROM doc_snapshots WHERE workspace_id=$1 AND doc_id=$2),0)
        + COALESCE((SELECT sum(octet_length(payload))::bigint FROM doc_updates WHERE workspace_id=$1 AND doc_id=$2
          AND sequence>COALESCE((SELECT last_sequence FROM doc_snapshots WHERE workspace_id=$1 AND doc_id=$2),-1)),0)",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .fetch_one(&mut *connection)
    .await
    .map_err(Self::map_db_err)?;
    if bytes < 0 || bytes as u64 > max_bytes as u64 {
      return Err(AuthError::DocSyncPayloadTooLarge { max_bytes });
    }
    Self::merge_doc_parts(Self::load_doc_parts_in_tx(connection, workspace_id, doc_id).await?)
  }

  /// Read the full persisted Yjs state under the same native document lock as
  /// sync/deletion. Review decisions and follow-up creation share this fence.
  pub(crate) async fn review_source_revision_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace: Uuid,
    document: Uuid,
    external: &str,
  ) -> AuthResult<String> {
    Self::lock_page_lifecycle_document_set(tx, workspace, &[document]).await?;
    let present:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM docs WHERE id=$1 AND workspace_id=$2 AND external_id=$3 AND deleted_at IS NULL AND blocked=false AND is_workspace_root=false)").bind(document).bind(workspace).bind(external).fetch_one(&mut **tx).await.map_err(Self::map_db_err)?;
    if !present {
      return Err(AuthError::ActionForbidden);
    }
    canonical_yjs_revision(&Self::load_full_doc_in_tx(tx, workspace, document).await?).map_err(AuthError::Storage)
  }
  pub(crate) async fn load_full_doc_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
  ) -> AuthResult<Vec<u8>> {
    Self::merge_doc_parts(Self::load_doc_parts_in_tx(tx, workspace_id, doc_id).await?)
  }

  /// Bind ownership and all metadata rows to one read snapshot. A Move
  /// committed before this read must not reuse the old authorization scope;
  /// a concurrent Move cannot mix old ownership with new history rows.
  async fn begin_history_metadata_read(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
  ) -> AuthResult<sqlx::Transaction<'_, sqlx::Postgres>> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    let owned: bool =
      sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM docs WHERE id=$1 AND workspace_id=$2 AND deleted_at IS NULL)")
        .bind(doc_id)
        .bind(workspace_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    if !owned {
      return Err(AuthError::NotFound("document history".into()));
    }
    Ok(tx)
  }

  async fn project_history_rows(&self, rows: Vec<PgRow>) -> AuthResult<Vec<DocHistoryEntry>> {
    if rows.is_empty() {
      return Ok(Vec::new());
    }
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    let mut entries = Vec::with_capacity(rows.len());
    for row in rows {
      let mut entry = map_history_row(row)?;
      // The initial lookup may precede a concurrent Move. Read ownership and
      // lineage from one snapshot; never return a new projection under the old
      // workspace's history URL or authorization decision.
      let owner: Option<(Uuid, Uuid)> = sqlx::query_as("SELECT workspace_id, doc_id FROM doc_histories WHERE id=$1")
        .bind(entry.id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
      if owner != Some((entry.workspace_id, entry.doc_id)) {
        return Err(AuthError::NotFound("document history".into()));
      }
      entry.snapshot =
        reference_lineage::project_snapshot_in_tx(&mut tx, entry.id, entry.doc_id, entry.workspace_id, &entry.snapshot)
          .await?;
      entries.push(entry);
    }
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(entries)
  }

  /// Reconciliation compares the persisted stream, not a re-encoded Yjs root:
  /// legacy Any::Map key order is not byte-stable across materializations.
  /// The caller bounds the snapshot/tail before this transaction-local read.
  pub(crate) async fn load_label_reconciliation_root_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
  ) -> AuthResult<(Vec<u8>, String)> {
    Self::load_reference_snapshot_in_tx(tx, workspace_id, workspace_id).await
  }

  /// Exact persisted parts bind typed offsets; equivalent legacy Any-map
  /// materializations need not have the same encoded property order.
  pub(crate) async fn load_reference_snapshot_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
  ) -> AuthResult<(Vec<u8>, String)> {
    let updates = Self::load_doc_parts_in_tx(tx, workspace_id, doc_id).await?;
    let mut revision = Sha256::new();
    for update in &updates {
      revision.update((update.len() as u64).to_be_bytes());
      revision.update(update);
    }
    Ok((Self::merge_doc_parts(updates)?, hex::encode(revision.finalize())))
  }

  pub(crate) async fn append_lifecycle_delta(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    delta: Vec<u8>,
  ) -> Result<PageLifecycleDelta, MutationWriteError> {
    Self::append_lifecycle_delta_inner(tx, workspace_id, doc_id, delta, false).await
  }

  /// Append the initial leaf delta inside `PageLifecycleCommand::Create`, where
  /// a newly inserted `doc_kind = 'guide'` row does not yet have content.
  pub(crate) async fn append_initial_lifecycle_delta(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    delta: Vec<u8>,
  ) -> Result<PageLifecycleDelta, MutationWriteError> {
    Self::append_lifecycle_delta_inner(tx, workspace_id, doc_id, delta, true).await
  }

  async fn append_lifecycle_delta_inner(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    delta: Vec<u8>,
    allow_initial_guide: bool,
  ) -> Result<PageLifecycleDelta, MutationWriteError> {
    // Workspace root documents are `doc_kind = 'system'` and never `guide`;
    // skipping the check avoids redundant SQL round-trips during page
    // registration and title projection under the root advisory lock.
    if doc_id != workspace_id && !allow_initial_guide {
      crate::document_metadata::reject_guide_content_write(tx, doc_id).await?;
    }
    if delta.is_empty() {
      return Err(AuthError::Storage("page lifecycle produced an empty Yjs delta".to_string()).into());
    }
    let sequence = sqlx::query_scalar::<_, i64>(
      "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence)
       VALUES ($1, $2, $3,
         GREATEST(
           COALESCE((SELECT MAX(sequence) FROM doc_updates WHERE workspace_id = $2 AND doc_id = $1), 0),
           COALESCE((SELECT last_sequence FROM doc_snapshots WHERE workspace_id = $2 AND doc_id = $1), 0)
         ) + 1)
       RETURNING sequence",
    )
    .bind(doc_id)
    .bind(workspace_id)
    .bind(&delta)
    .fetch_one(&mut **tx)
    .await?;
    sqlx::query("UPDATE docs SET sync_state_vector_v1 = NULL WHERE id = $1")
      .bind(doc_id)
      .execute(&mut **tx)
      .await?;
    crate::document_metadata::PgDocumentMetadataRepository::mark_named_version_dirty_in_tx(tx, doc_id).await?;
    Ok(PageLifecycleDelta {
      doc_id,
      sequence,
      delta,
    })
  }

  /// Native content publication must be searchable without a later client push.
  /// This intent shares the content transaction; delivery retries may enqueue
  /// the same canonical full-document projection more than once.
  pub(crate) async fn append_doc_updated_outbox(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    doc_id: Uuid,
    workspace_id: Uuid,
  ) -> AuthResult<()> {
    sqlx::query(
      "INSERT INTO outbox_events (id, aggregate_type, aggregate_id, event_type, payload, created_at)
       VALUES (gen_random_uuid(), 'doc', $1::text, 'doc_updated', $2, now())",
    )
    .bind(doc_id)
    .bind(serde_json::json!({
      "docId": doc_id.to_string(),
      "workspaceId": workspace_id.to_string(),
    }))
    .execute(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    Ok(())
  }

  pub(crate) async fn append_workspace_doc_broadcast_outbox(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    aggregate_id: Uuid,
    workspace_id: Uuid,
    actor_user_id: Option<Uuid>,
    lifecycle_operation: &str,
    updates: &[PageLifecycleDelta],
  ) -> Result<(), MutationWriteError> {
    let updates = updates
      .iter()
      .map(|update| {
        serde_json::json!({
          "docId": update.doc_id,
          "sequence": update.sequence,
        })
      })
      .collect::<Vec<_>>();
    sqlx::query(
      "INSERT INTO outbox_events (id, aggregate_type, aggregate_id, event_type, payload, created_at)
       VALUES (gen_random_uuid(), 'doc', $1::text, 'workspace_doc_broadcast', $2, now())",
    )
    .bind(aggregate_id)
    .bind(serde_json::json!({
      "workspaceId": workspace_id,
      "actorUserId": actor_user_id,
      "lifecycleOperation": lifecycle_operation,
      "updates": updates,
      "deliveryAttempts": 0,
    }))
    .execute(&mut **tx)
    .await?;
    Ok(())
  }

  /// Clean retired Tag identifiers from the root-Yjs compatibility projection
  /// inside an existing authoritative transaction.
  ///
  /// The ordinary document sequence allocator and durable broadcast outbox are
  /// reused so sync consumers see exactly the same ordered update contract as
  /// every other server-owned root mutation. No row or outbox entry is emitted
  /// when the compatibility projection is already semantically clean.
  pub(crate) async fn remove_workspace_tags_from_root_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    aggregate_id: Uuid,
    actor_user_id: Uuid,
    retired_tag_ids: &[String],
  ) -> AuthResult<bool> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
      .bind(workspace_document_lock_key(workspace_id, workspace_id))
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
    let root_state = Self::load_full_doc_in_tx(tx, workspace_id, workspace_id).await?;
    let removal = yjs::remove_workspace_tags_from_root_doc(&root_state, retired_tag_ids).map_err(AuthError::Storage)?;
    if removal.update.is_empty() {
      return Ok(false);
    }
    let root = Self::append_lifecycle_delta(tx, workspace_id, workspace_id, removal.update).await?;
    Self::append_workspace_doc_broadcast_outbox(
      tx,
      aggregate_id,
      workspace_id,
      Some(actor_user_id),
      "workspace_tag_delete_permanently",
      std::slice::from_ref(&root),
    )
    .await?;
    Ok(true)
  }

  /// Shares the existing sync/lifecycle lock with bounded label reconciliation.
  pub(crate) async fn lock_workspace_root_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
  ) -> AuthResult<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
      .bind(workspace_document_lock_key(workspace_id, workspace_id))
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
    Ok(())
  }

  /// The caller already holds the root lock and commits its SQL assignment
  /// decisions in this transaction. Reuse the normal sequence/cache/outbox path.
  pub(crate) async fn append_label_reconciliation_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    actor: Uuid,
    delta: Vec<u8>,
  ) -> AuthResult<()> {
    if delta.is_empty() {
      return Ok(());
    }
    let root = Self::append_lifecycle_delta(tx, workspace_id, workspace_id, delta).await?;
    Self::append_workspace_doc_broadcast_outbox(
      tx,
      workspace_id,
      workspace_id,
      Some(actor),
      "workspace_labels_reconcile",
      std::slice::from_ref(&root),
    )
    .await
    .map_err(Into::into)
  }

  pub(crate) async fn lock_page_lifecycle_documents(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
  ) -> AuthResult<()> {
    Self::lock_page_lifecycle_document_set(tx, workspace_id, &[workspace_id, doc_id]).await
  }

  pub(crate) async fn lock_page_lifecycle_document_set(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    document_ids: &[Uuid],
  ) -> AuthResult<()> {
    let document_ids = document_ids.iter().copied().collect::<BTreeSet<_>>();
    for locked_doc_id in document_ids {
      sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
        .bind(workspace_document_lock_key(workspace_id, locked_doc_id))
        .execute(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
    }
    Ok(())
  }

  /// Permanently delete owned `doc_kind = 'database_row'` documents after their
  /// owning rows/database have already been cleared or deleted inside `tx`.
  ///
  /// Acquires canonical ascending document locks (`workspace_root` + sorted
  /// `leaf` IDs), removes their `meta.pages` entries in one batched root delta,
  /// records `'deleted'` registration evidence, and removes leaf payloads and
  /// `docs` rows.
  pub(crate) async fn hard_delete_owned_database_row_docs_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    owned_docs: &[(Uuid, String)],
    actor_user_id: Option<Uuid>,
  ) -> AuthResult<()> {
    if owned_docs.is_empty() {
      return Ok(());
    }
    let mut lock_ids = Vec::with_capacity(owned_docs.len() + 1);
    lock_ids.push(workspace_id);
    lock_ids.extend(owned_docs.iter().map(|(doc_id, _)| *doc_id));
    Self::lock_page_lifecycle_document_set(tx, workspace_id, &lock_ids).await?;

    let mut page_keys = Vec::with_capacity(owned_docs.len());
    let mut doc_ids = Vec::with_capacity(owned_docs.len());
    let mut all_doc_keys = Vec::with_capacity(owned_docs.len() * 2);
    for (doc_id, external_id) in owned_docs {
      doc_ids.push(*doc_id);
      page_keys.push(external_id.clone());
      all_doc_keys.push(doc_id.to_string());
      if external_id != &doc_id.to_string() {
        all_doc_keys.push(external_id.clone());
      }
      if registration::normal_page(workspace_id, external_id) {
        sqlx::query(
          "INSERT INTO page_registration_evidence (workspace_id, external_id, doc_id, state)
           VALUES ($1, $2, $3, 'deleted')
           ON CONFLICT (workspace_id, external_id) DO UPDATE SET state = 'deleted'",
        )
        .bind(workspace_id)
        .bind(external_id)
        .bind(*doc_id)
        .execute(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
      }
    }

    let root = Self::load_full_doc_in_tx(tx, workspace_id, workspace_id).await?;
    if !root.is_empty() {
      let removal = yjs::remove_pages_from_root_doc(&root, &page_keys).map_err(AuthError::Storage)?;
      if removal.removed_entries > 0 {
        let delta = Self::append_lifecycle_delta(tx, workspace_id, workspace_id, removal.update).await?;
        Self::append_workspace_doc_broadcast_outbox(
          tx,
          workspace_id,
          workspace_id,
          actor_user_id,
          "database_row_doc_delete",
          &[delta],
        )
        .await?;
      }
    }

    sqlx::query("DELETE FROM doc_updates WHERE workspace_id = $1 AND doc_id = ANY($2)")
      .bind(workspace_id)
      .bind(&doc_ids)
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
    sqlx::query("DELETE FROM doc_snapshots WHERE workspace_id = $1 AND doc_id = ANY($2)")
      .bind(workspace_id)
      .bind(&doc_ids)
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
    sqlx::query(
      "DELETE FROM copilot_embeddings WHERE workspace_id = $1 AND source_type = 'doc' AND source_id = ANY($2)",
    )
    .bind(workspace_id)
    .bind(&all_doc_keys)
    .execute(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    sqlx::query(
      "DELETE FROM copilot_context_items
       WHERE item_type = 'doc'
         AND item_ref = ANY($1)
         AND context_id IN (SELECT id FROM copilot_contexts WHERE workspace_id = $2)",
    )
    .bind(&all_doc_keys)
    .bind(workspace_id)
    .execute(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    sqlx::query("DELETE FROM docs WHERE workspace_id = $1 AND id = ANY($2) AND doc_kind = 'database_row'")
      .bind(workspace_id)
      .bind(&doc_ids)
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
    Ok(())
  }

  /// Synchronously couple a single-row soft-delete or restore with its owned
  /// `database_row` document (`docs.deleted_at` + `rootYDoc` `meta.pages[].trash`)
  /// inside the caller's transaction following `database -> row -> root -> leaf`.
  pub(crate) async fn sync_database_row_doc_trash_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    external_id: &str,
    is_trashed: bool,
    actor_user_id: Option<Uuid>,
  ) -> AuthResult<()> {
    Self::lock_page_lifecycle_documents(tx, workspace_id, doc_id).await?;
    let committed_at = chrono::Utc::now();
    sqlx::query(
      "UPDATE docs
       SET deleted_at = CASE WHEN $3 THEN COALESCE(deleted_at, $5) ELSE NULL END,
           public_mode = CASE WHEN $3 THEN NULL ELSE public_mode END,
           updated_by = COALESCE($4, updated_by),
           updated_at = $5
       WHERE workspace_id = $1 AND id = $2 AND doc_kind = 'database_row'",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .bind(is_trashed)
    .bind(actor_user_id)
    .bind(committed_at)
    .execute(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;

    let root_state = Self::load_full_doc_in_tx(tx, workspace_id, workspace_id).await?;
    if !root_state.is_empty() {
      let mutation = yjs::update_root_page_metadata(
        &root_state,
        external_id,
        None,
        Some(is_trashed),
        None,
        committed_at.timestamp_millis(),
      )
      .map_err(AuthError::Storage)?;
      if mutation.matched_entries > 0 {
        let delta = Self::append_lifecycle_delta(tx, workspace_id, workspace_id, mutation.update).await?;
        Self::append_workspace_doc_broadcast_outbox(
          tx,
          doc_id,
          workspace_id,
          actor_user_id,
          if is_trashed {
            "database_row_trash"
          } else {
            "database_row_restore"
          },
          &[delta],
        )
        .await?;
      }
    }
    Self::append_doc_updated_outbox(tx, doc_id, workspace_id).await?;
    Ok(())
  }

  /// Enqueue one batched asynchronous `meta.pages[].trash` synchronization
  /// event on the existing `workspace_doc_broadcast` outbox (plus `doc_updated`
  /// search reindex rows) so bulk-row and whole-database trash/restore never
  /// contend on the workspace-root document lock.
  pub(crate) async fn enqueue_root_meta_pages_trash_sync_outbox(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_ids: &[Uuid],
    actor_user_id: Option<Uuid>,
  ) -> AuthResult<()> {
    if doc_ids.is_empty() {
      return Ok(());
    }
    let payload = serde_json::json!({
      "workspaceId": workspace_id,
      "actorUserId": actor_user_id,
      "lifecycleOperation": "database_row_trash_sync",
      "rootMetaPagesTrashSync": {
        "docIds": doc_ids,
      },
    });
    sqlx::query(
      "INSERT INTO outbox_events (id, aggregate_type, aggregate_id, event_type, payload)
       VALUES ($1, 'workspace', $2, 'workspace_doc_broadcast', $3)",
    )
    .bind(Uuid::new_v4())
    .bind(workspace_id.to_string())
    .bind(payload)
    .execute(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;

    for doc_id in doc_ids {
      Self::append_doc_updated_outbox(tx, *doc_id, workspace_id).await?;
    }
    Ok(())
  }

  /// Atomically promote a live `doc_kind = 'database_row'` document to an
  /// ordinary `doc_kind = 'content'` document inside the caller's transaction:
  /// runs `document_metadata_initial_defaults`, clears `meta.pages[].systemDocKind`
  /// in `rootYDoc`, and enqueues broadcast and search-reindex outbox events.
  pub(crate) async fn promote_database_row_doc_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    actor_user_id: Uuid,
  ) -> AuthResult<()> {
    Self::lock_page_lifecycle_documents(tx, workspace_id, doc_id).await?;
    let external_id: Option<String> = sqlx::query_scalar(
      r#"
      WITH current_doc AS (
        SELECT d.*
        FROM docs d
        WHERE d.id = $1 AND d.workspace_id = $2 AND d.doc_kind = 'database_row' AND d.deleted_at IS NULL
        FOR UPDATE
      ),
      candidate AS (
        SELECT (jsonb_populate_record(
          NULL::public.docs,
          to_jsonb(current_doc) || jsonb_build_object(
            'doc_kind', 'content',
            'updated_by', $3::uuid,
            'updated_at', now()
          )
        )) AS doc
        FROM current_doc
      ),
      materialized AS (
        SELECT (document_metadata_initial_defaults(candidate.doc)).*
        FROM candidate
      )
      UPDATE docs d
      SET doc_kind = 'content',
          status_id = m.status_id,
          status_source = m.status_source,
          document_type_id = m.document_type_id,
          document_type_source = m.document_type_source,
          classification_id = m.classification_id,
          classification_source = m.classification_source,
          retention_policy_id = m.retention_policy_id,
          retention_policy_source = m.retention_policy_source,
          language_id = m.language_id,
          language_source = m.language_source,
          responsible_user_id = m.responsible_user_id,
          responsible_source = m.responsible_source,
          metadata_materialized_at = m.metadata_materialized_at,
          metadata_updated_at = m.metadata_updated_at,
          metadata_updated_by = m.metadata_updated_by,
          updated_by = $3,
          updated_at = now()
      FROM materialized m
      WHERE d.id = $1 AND d.workspace_id = $2 AND d.doc_kind = 'database_row' AND d.deleted_at IS NULL
      RETURNING d.external_id
      "#,
    )
    .bind(doc_id)
    .bind(workspace_id)
    .bind(actor_user_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;

    let external_id = external_id.ok_or_else(|| AuthError::NotFound("database row content document".into()))?;
    let root_state = Self::load_full_doc_in_tx(tx, workspace_id, workspace_id).await?;
    if !root_state.is_empty() {
      let delta =
        yjs::reconcile_root_pages_system_doc_kind(&root_state, &[(external_id, None)]).map_err(AuthError::Storage)?;
      if !delta.is_empty() {
        let root = Self::append_lifecycle_delta(tx, workspace_id, workspace_id, delta).await?;
        Self::append_workspace_doc_broadcast_outbox(
          tx,
          doc_id,
          workspace_id,
          Some(actor_user_id),
          "database_row_promote",
          &[root],
        )
        .await?;
      }
    }
    Self::append_doc_updated_outbox(tx, doc_id, workspace_id).await?;
    Ok(())
  }

  /// Register an actual, trusted server create through the native page lifecycle.
  /// The caller holds the native root/leaf locks and commits the
  /// returned root delta's broadcast with the leaf. Retired evidence fails closed.
  #[allow(clippy::too_many_arguments)]
  pub(crate) async fn register_created_page_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    external_id: &str,
    title: &str,
    doc_kind: DocKind,
    created_at: chrono::DateTime<chrono::Utc>,
    root_state: &[u8],
  ) -> AuthResult<PageLifecycleDelta> {
    let delta = Self::create_root_page_delta(root_state, external_id, title, doc_kind, created_at)?;
    let root = Self::append_lifecycle_delta(tx, workspace_id, workspace_id, delta).await?;
    sqlx::query("INSERT INTO page_registration_evidence (workspace_id, external_id, doc_id, state) VALUES ($1,$2,$3,'registered')")
      .bind(workspace_id).bind(external_id).bind(doc_id).execute(&mut **tx).await.map_err(Self::map_db_err)?;
    Ok(root)
  }

  fn create_root_page_delta(
    root_state: &[u8],
    root_page_key: &str,
    title: &str,
    doc_kind: DocKind,
    committed_at: chrono::DateTime<chrono::Utc>,
  ) -> AuthResult<Vec<u8>> {
    let existing = if root_state.is_empty() {
      Vec::new()
    } else {
      vec![root_state.to_vec()]
    };
    let added = yjs::add_pages_to_root_doc_with_kinds(
      &existing,
      &[(
        root_page_key.to_string(),
        title.to_string(),
        doc_kind.root_projection_kind(),
      )],
    )
    .map_err(AuthError::Storage)?;
    let state_with_page = if root_state.is_empty() {
      added.clone()
    } else {
      yjs::merge_updates(vec![root_state.to_vec(), added.clone()]).map_err(AuthError::Storage)?
    };
    let metadata = yjs::update_root_page_metadata(
      &state_with_page,
      root_page_key,
      Some(title),
      Some(false),
      Some(committed_at.timestamp_millis()),
      committed_at.timestamp_millis(),
    )
    .map_err(AuthError::Storage)?;
    if metadata.matched_entries != 1 {
      return Err(AuthError::Storage(
        "workspace root did not contain exactly one newly created page entry".to_string(),
      ));
    }
    yjs::merge_updates(vec![added, metadata.update]).map_err(AuthError::Storage)
  }

  fn update_root_page_delta(
    root_state: &[u8],
    root_page_key: &str,
    title: Option<&str>,
    is_trashed: Option<bool>,
    committed_at: chrono::DateTime<chrono::Utc>,
  ) -> AuthResult<Vec<u8>> {
    let mutation = yjs::update_root_page_metadata(
      root_state,
      root_page_key,
      title,
      is_trashed,
      None,
      committed_at.timestamp_millis(),
    )
    .map_err(AuthError::Storage)?;
    if mutation.matched_entries == 0 {
      return Err(AuthError::NotFound("workspace root page entry".to_string()));
    }
    Ok(mutation.update)
  }

  fn extract_leaf_title(state: &[u8]) -> AuthResult<Option<String>> {
    if state.is_empty() {
      return Ok(None);
    }
    let extracted = yjs::page_registration::extract_page_title(state)
      .map_err(|_| AuthError::Storage("persisted page leaf state is invalid".to_string()))?;
    Ok(extracted)
  }

  /// Read optional structural title evidence without turning an opaque or
  /// legacy leaf into a title command. The normal sync decoder still owns
  /// payload validity; title projection only acts on one recognized page.
  async fn structural_leaf_title_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
  ) -> AuthResult<Option<String>> {
    // Workbooks and WordDocuments own their authoritative title in SQL
    // `docs.title` + workspace root, never via `affine:page` block extraction.
    if let Some(title) = sqlx::query_scalar::<_, String>(
      "SELECT d.title FROM docs d
       WHERE d.workspace_id = $1 AND d.id = $2
         AND (
           EXISTS(SELECT 1 FROM document_workbooks w WHERE w.doc_id = d.id)
           OR EXISTS(SELECT 1 FROM document_word_docs wd WHERE wd.doc_id = d.id)
         )",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(Self::map_db_err)?
    {
      return Ok(Some(title));
    }
    let parts = Self::load_doc_parts_in_tx(tx, workspace_id, doc_id).await?;
    let Ok(state) = Self::merge_doc_parts(parts) else {
      return Ok(None);
    };
    Ok(Self::extract_leaf_title(&state).unwrap_or(None))
  }

  async fn current_doc_revision_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
  ) -> AuthResult<(Option<i64>, Option<i64>)> {
    let row = sqlx::query(
      "SELECT
         (SELECT last_sequence FROM doc_snapshots WHERE workspace_id = $1 AND doc_id = $2) AS snap_seq,
         (SELECT sequence FROM doc_updates WHERE workspace_id = $1 AND doc_id = $2 ORDER BY sequence DESC LIMIT 1) AS max_seq",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    Ok((row.get("snap_seq"), row.get("max_seq")))
  }

  /// Resolve title-projection lock candidates for callers that do not reuse the
  /// intermediate revision or projected root bytes.
  async fn title_projection_lock_candidates_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    payload: &[u8],
  ) -> AuthResult<BTreeSet<Uuid>> {
    Ok(
      Self::title_projection_lock_candidates_with_state_in_tx(tx, workspace_id, doc_id, payload)
        .await?
        .candidates,
    )
  }

  /// Resolve title-projection lock candidates alongside the observed document
  /// revision and parsed Yjs state so the post-lock re-verification can check
  /// fresh SQL rows without reloading or re-merging Yjs when the document's
  /// own revision did not advance while waiting for advisory locks.
  async fn title_projection_lock_candidates_with_state_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    payload: &[u8],
  ) -> AuthResult<TitleLockCandidateResolution> {
    let revision = Self::current_doc_revision_in_tx(tx, workspace_id, doc_id).await?;
    if doc_id != workspace_id
      && (Self::is_workbook_in_tx(tx, doc_id).await? || Self::is_word_doc_in_tx(tx, doc_id).await?)
    {
      return Ok(TitleLockCandidateResolution {
        candidates: BTreeSet::new(),
        revision,
        projected_root: None,
        yjs_summary: None,
      });
    }
    let current = Self::load_full_doc_in_tx(tx, workspace_id, doc_id).await?;
    if doc_id != workspace_id {
      let current_title = Self::extract_leaf_title(&current).unwrap_or(None);
      let projected = if current.is_empty() {
        payload.to_vec()
      } else {
        let Ok(projected) = yjs::merge_updates(vec![current, payload.to_vec()]) else {
          return Ok(TitleLockCandidateResolution {
            candidates: BTreeSet::new(),
            revision,
            projected_root: None,
            yjs_summary: None,
          });
        };
        projected
      };
      let Some(title) = Self::extract_leaf_title(&projected).unwrap_or(None) else {
        return Ok(TitleLockCandidateResolution {
          candidates: BTreeSet::new(),
          revision,
          projected_root: None,
          yjs_summary: None,
        });
      };
      let summary = TitleLockYjsSummary::Leaf {
        current_title,
        projected_title: title,
      };
      let candidates = Self::title_lock_candidates_from_sql_in_tx(tx, workspace_id, doc_id, &summary).await?;
      return Ok(TitleLockCandidateResolution {
        candidates,
        revision,
        projected_root: None,
        yjs_summary: Some(summary),
      });
    }

    let projected = if current.is_empty() {
      payload.to_vec()
    } else {
      yjs::merge_updates(vec![current, payload.to_vec()])
        .map_err(|_| AuthError::Storage("persisted Yjs document state is invalid".to_string()))?
    };
    let pages = yjs::extract_page_trash_state(&projected)
      .map_err(|_| AuthError::Storage("workspace root page metadata is invalid".to_string()))?;
    let summary = TitleLockYjsSummary::Root { pages };
    let candidates = Self::title_lock_candidates_from_sql_in_tx(tx, workspace_id, doc_id, &summary).await?;
    Ok(TitleLockCandidateResolution {
      candidates,
      revision,
      projected_root: Some(projected),
      yjs_summary: Some(summary),
    })
  }

  /// Compare already-parsed Yjs title/trash metadata against fresh SQL rows.
  /// Used both during initial candidate discovery and for fast post-lock
  /// revalidation when the target document's Yjs revision did not advance.
  async fn title_lock_candidates_from_sql_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    summary: &TitleLockYjsSummary,
  ) -> AuthResult<BTreeSet<Uuid>> {
    let mut candidates = BTreeSet::new();
    match summary {
      TitleLockYjsSummary::Leaf {
        current_title,
        projected_title,
      } => {
        let sql_title = sqlx::query_scalar::<_, String>(
          "SELECT title FROM docs WHERE workspace_id = $1 AND id = $2 AND NOT is_workspace_root",
        )
        .bind(workspace_id)
        .bind(doc_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
        if current_title.as_deref() != Some(projected_title.as_str())
          || sql_title.as_deref() != Some(projected_title.as_str())
        {
          candidates.insert(workspace_id);
        }
      }
      TitleLockYjsSummary::Root { pages } => {
        let external_ids = pages.iter().map(|page| page.id.as_str()).collect::<Vec<_>>();
        if external_ids.is_empty() {
          return Ok(candidates);
        }
        let rows = sqlx::query(
          "SELECT id, external_id, title, deleted_at IS NOT NULL AS is_trashed FROM docs
           WHERE workspace_id = $1 AND NOT is_workspace_root AND external_id = ANY($2)",
        )
        .bind(workspace_id)
        .bind(&external_ids)
        .fetch_all(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
        // Index root page entries by external_id once (O(N)) instead of scanning
        // `pages` for every row (O(N^2)) on every workspace root push.
        let mut page_by_id: std::collections::HashMap<&str, (Option<&str>, bool, usize)> =
          std::collections::HashMap::with_capacity(pages.len());
        for page in pages {
          page_by_id
            .entry(page.id.as_str())
            .and_modify(|entry| entry.2 += 1)
            .or_insert((page.title.as_deref(), page.is_trashed, 1));
        }
        for row in rows {
          let external_id: String = row.get("external_id");
          if let Some(&(root_title, root_is_trashed, count)) = page_by_id.get(external_id.as_str())
            && count == 1
            && (root_title != Some(row.get::<String, _>("title").as_str())
              || root_is_trashed != row.get::<bool, _>("is_trashed"))
          {
            candidates.insert(row.get("id"));
          }
        }
      }
    }
    Ok(candidates)
  }

  async fn project_leaf_title_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    committed_at: chrono::DateTime<chrono::Utc>,
    project_root: bool,
  ) -> Result<Option<PageLifecycleDelta>, MutationWriteError> {
    if doc_id != workspace_id
      && (Self::is_workbook_in_tx(tx, doc_id).await? || Self::is_word_doc_in_tx(tx, doc_id).await?)
    {
      return Ok(None);
    }
    let Some(title) = Self::structural_leaf_title_in_tx(tx, workspace_id, doc_id).await? else {
      return Ok(None);
    };
    let row = sqlx::query(
      "SELECT external_id, title FROM docs
       WHERE workspace_id = $1 AND id = $2 AND NOT is_workspace_root FOR UPDATE",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
      return Ok(None);
    };
    let external_id: String = row.get("external_id");
    let sql_title: String = row.get("title");
    if sql_title != title {
      sqlx::query("UPDATE docs SET title = $3, updated_at = $4 WHERE workspace_id = $1 AND id = $2")
        .bind(workspace_id)
        .bind(doc_id)
        .bind(&title)
        .bind(committed_at)
        .execute(&mut **tx)
        .await?;
    }
    if !project_root {
      return Ok(None);
    }
    let root_state = Self::load_full_doc_in_tx(tx, workspace_id, workspace_id).await?;
    let root_entries = yjs::extract_page_trash_state(&root_state)
      .map_err(|_| AuthError::Storage("workspace root page metadata is invalid".to_string()))?
      .into_iter()
      .filter(|entry| entry.id == external_id)
      .collect::<Vec<_>>();
    if root_entries.len() != 1 || root_entries[0].title.as_deref() == Some(title.as_str()) {
      return Ok(None);
    }
    let delta = Self::update_root_page_delta(&root_state, &external_id, Some(&title), None, committed_at)?;
    Self::append_lifecycle_delta(tx, workspace_id, workspace_id, delta)
      .await
      .map(Some)
  }

  async fn project_root_metadata_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    locked_leaf_ids: &BTreeSet<Uuid>,
    committed_at: chrono::DateTime<chrono::Utc>,
    preloaded_root_state: Option<Vec<u8>>,
  ) -> AuthResult<Vec<PageLifecycleDelta>> {
    let mut root_state = match preloaded_root_state {
      Some(state) => state,
      None => Self::load_full_doc_in_tx(tx, workspace_id, workspace_id).await?,
    };
    let projection = yjs::extract_root_metadata_projection(&root_state)
      .map_err(|error| AuthError::Storage(format!("root page metadata is invalid: {error}")))?;
    let entries = projection.pages;
    // Diff trash state, read-only `systemDocKind`, and read-only
    // `rootOverviewDocId` in one decode pass, locking only rows whose trash
    // status actually changed and emitting root deltas only when projections
    // actually drifted or were spoofed. Honest pushes perform zero extra
    // parses and zero extra writes.
    let mut deltas = Vec::new();
    let expected_root_overview =
      crate::workspace_overview::query_live_root_overview_external_id_in_tx(tx, workspace_id).await?;
    if !projection.has_doc_kind_projection_version_v1
      || projection.has_root_overview_doc_id_conflict
      || projection.root_overview_doc_id.as_deref() != expected_root_overview.as_deref()
    {
      let empty_kinds = std::collections::HashMap::new();
      let reconcile_update = yjs::reconcile_root_doc_kind_and_overview_projection(
        &root_state,
        &empty_kinds,
        expected_root_overview.as_deref(),
      )
      .map_err(AuthError::Storage)?;
      if !reconcile_update.is_empty() {
        let delta = Self::append_lifecycle_delta(tx, workspace_id, workspace_id, reconcile_update).await?;
        root_state = yjs::merge_updates(vec![root_state, delta.delta.clone()]).map_err(AuthError::Storage)?;
        deltas.push(delta);
      }
    }
    if !entries.is_empty() {
      let external_ids: Vec<&str> = entries.iter().map(|entry| entry.id.as_str()).collect();
      let current_rows = sqlx::query_as::<_, (String, bool, String)>(
        "SELECT external_id, deleted_at IS NOT NULL, doc_kind
         FROM docs
         WHERE workspace_id = $1 AND NOT is_workspace_root AND external_id = ANY($2)",
      )
      .bind(workspace_id)
      .bind(&external_ids)
      .fetch_all(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
      let current_by_external: std::collections::HashMap<String, (bool, DocKind)> = current_rows
        .into_iter()
        .map(|(ext_id, is_trashed, doc_kind)| (ext_id, (is_trashed, DocKind::from_storage(&doc_kind))))
        .collect();

      let mut kind_drift: Vec<(String, Option<&'static str>)> = Vec::new();
      for entry in &entries {
        if let Some(&(was_trashed, doc_kind)) = current_by_external.get(&entry.id) {
          let expected_kind = match doc_kind {
            DocKind::Content => None,
            other => Some(other.as_str()),
          };
          if entry.has_system_doc_kind_conflict || entry.system_doc_kind.as_deref() != expected_kind {
            kind_drift.push((entry.id.clone(), expected_kind));
          }
          if was_trashed == entry.is_trashed || !doc_kind.allows_user_trash() {
            continue;
          }
        } else {
          continue;
        }
        let target = sqlx::query_as::<_, (Uuid, bool, String)>(
          "SELECT id, deleted_at IS NOT NULL, doc_kind
           FROM docs
           WHERE workspace_id = $1 AND external_id = $2 AND NOT is_workspace_root
           FOR UPDATE",
        )
        .bind(workspace_id)
        .bind(&entry.id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
        let Some((doc_id, was_trashed, doc_kind)) = target else {
          continue;
        };
        if was_trashed == entry.is_trashed || !DocKind::from_storage(&doc_kind).allows_user_trash() {
          continue;
        }
        if entry.is_trashed && !was_trashed {
          crate::template_registry::reject_managed_source_write(tx, workspace_id, doc_id).await?;
        }
        sqlx::query(
          "UPDATE docs SET deleted_at = CASE WHEN $3 THEN COALESCE(deleted_at, $4) ELSE NULL END
           WHERE workspace_id = $1 AND id = $2 AND NOT is_workspace_root
             AND ((deleted_at IS NULL) = $3)",
        )
        .bind(workspace_id)
        .bind(doc_id)
        .bind(entry.is_trashed)
        .bind(committed_at)
        .execute(&mut **tx)
        .await
        .map_err(Self::map_db_err)?;
      }

      if !kind_drift.is_empty() {
        let reconcile_update =
          yjs::reconcile_root_pages_system_doc_kind(&root_state, &kind_drift).map_err(AuthError::Storage)?;
        if !reconcile_update.is_empty() {
          let delta = Self::append_lifecycle_delta(tx, workspace_id, workspace_id, reconcile_update).await?;
          root_state = yjs::merge_updates(vec![root_state, delta.delta.clone()]).map_err(AuthError::Storage)?;
          deltas.push(delta);
        }
      }
    }

    for leaf_id in locked_leaf_ids.iter().copied().filter(|id| *id != workspace_id) {
      let Some(external_id) = sqlx::query_scalar::<_, String>(
        "SELECT external_id FROM docs WHERE workspace_id = $1 AND id = $2 AND NOT is_workspace_root FOR UPDATE",
      )
      .bind(workspace_id)
      .bind(leaf_id)
      .fetch_optional(&mut **tx)
      .await
      .map_err(Self::map_db_err)?
      else {
        continue;
      };
      let Some(title) = Self::structural_leaf_title_in_tx(tx, workspace_id, leaf_id).await? else {
        continue;
      };
      sqlx::query(
        "UPDATE docs SET title = $3, updated_at = $4 WHERE workspace_id = $1 AND id = $2 AND title IS DISTINCT FROM $3",
      )
      .bind(workspace_id)
      .bind(leaf_id)
      .bind(&title)
      .bind(committed_at)
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
      let mutation = yjs::update_root_page_metadata(
        &root_state,
        &external_id,
        Some(&title),
        None,
        None,
        committed_at.timestamp_millis(),
      )
      .map_err(AuthError::Storage)?;
      if mutation.matched_entries == 1 && !mutation.update.is_empty() {
        let delta = Self::append_lifecycle_delta(tx, workspace_id, workspace_id, mutation.update).await?;
        // Advance `root_state` in memory rather than reloading and re-merging
        // the full workspace root snapshot + tail from PostgreSQL.
        root_state = yjs::merge_updates(vec![root_state, delta.delta.clone()]).map_err(AuthError::Storage)?;
        deltas.push(delta);
      }
    }
    Ok(deltas)
  }

  async fn read_page_audit_state_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    doc_id: Uuid,
    expected_external_doc_id: &str,
  ) -> AuthResult<PageLifecycleAuditState> {
    let sql = sqlx::query("SELECT external_id, title, deleted_at IS NOT NULL AS is_trashed FROM docs WHERE workspace_id = $1 AND id = $2 AND NOT is_workspace_root")
      .bind(workspace_id)
      .bind(doc_id)
      .fetch_optional(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
    let root_state = Self::load_full_doc_in_tx(tx, workspace_id, workspace_id).await?;
    let external_doc_id = sql
      .as_ref()
      .map(|row| row.get::<String, _>("external_id"))
      .unwrap_or_else(|| expected_external_doc_id.to_string());
    let root_entries = yjs::extract_workspace_root_metadata(&root_state)
      .map_err(|_| AuthError::Storage("workspace root page metadata is invalid".to_string()))?
      .pages
      .into_iter()
      .filter(|entry| entry.id == external_doc_id)
      .collect::<Vec<_>>();
    let root_entry = (root_entries.len() == 1).then(|| &root_entries[0]);
    let identity_conflict: bool = root_entries.len() > 1
      || (sql.is_none()
        && sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM docs WHERE id = $1)")
          .bind(doc_id)
          .fetch_one(&mut **tx)
          .await
          .map_err(Self::map_db_err)?);
    let leaf_exists = sqlx::query_scalar::<_, bool>(
      "SELECT EXISTS(
         SELECT 1 FROM doc_updates WHERE workspace_id = $1 AND doc_id = $2
         UNION ALL
         SELECT 1 FROM doc_snapshots WHERE workspace_id = $1 AND doc_id = $2
       )",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    let leaf_title = if leaf_exists {
      Self::extract_leaf_title(&Self::load_full_doc_in_tx(tx, workspace_id, doc_id).await?)?
    } else {
      None
    };
    Ok(PageLifecycleAuditState {
      source_id: doc_id.to_string(),
      doc_id: Some(doc_id),
      external_doc_id: Some(external_doc_id),
      identity_conflict,
      sql_title: sql.as_ref().map(|row| row.get("title")),
      sql_trashed: sql.as_ref().map(|row| row.get("is_trashed")),
      root_title: root_entry.as_ref().and_then(|entry| entry.title.clone()),
      root_trashed: root_entry.as_ref().map(|entry| entry.is_trashed),
      leaf_exists,
      leaf_title,
    })
  }

  fn map_delete_candidate_row(row: sqlx::postgres::PgRow) -> DocDeleteCandidate {
    DocDeleteCandidate {
      doc_id: row.get("id"),
      client_doc_id: row.get("client_doc_id"),
      title: row.get("title"),
      workspace_id: row.get("workspace_id"),
      is_workspace_root: row.get("is_workspace_root"),
      doc_kind: DocKind::from_storage(row.get::<String, _>("doc_kind").as_str()),
      deleted_at: row.get("deleted_at"),
    }
  }

  fn map_page_projection_sql_row(row: sqlx::postgres::PgRow) -> myoxus_application::doc::PageProjectionSqlRow {
    myoxus_application::doc::PageProjectionSqlRow {
      doc_id: row.get("id"),
      external_doc_id: row.get("external_id"),
      title: row.get("title"),
      is_trashed: row.get("is_trashed"),
    }
  }

  fn parse_doc_role(role_str: &str) -> DocRole {
    match role_str.to_lowercase().as_str() {
      "owner" => DocRole::Owner,
      "manager" => DocRole::Manager,
      "editor" => DocRole::Editor,
      "commenter" => DocRole::Commenter,
      "reader" => DocRole::Reader,
      "external" => DocRole::External,
      _ => DocRole::None,
    }
  }

  fn doc_role_to_db(role: DocRole) -> &'static str {
    match role {
      DocRole::Owner => "Owner",
      DocRole::Manager => "Manager",
      DocRole::Editor => "Editor",
      DocRole::Commenter => "Commenter",
      DocRole::Reader => "Reader",
      DocRole::External => "External",
      DocRole::None => "None",
    }
  }
}

/// Blanket impl — all methods live in the sub-trait impl modules.
impl DocStore for SqlxDocStore {}
