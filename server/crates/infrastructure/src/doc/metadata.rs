// SPDX-License-Identifier: AGPL-3.0-or-later
//! [`DocMetadataStore`] implementation for [`SqlxDocStore`].

use std::collections::{HashMap, HashSet};

use async_trait::async_trait;
use sqlx::Row;
use tracing::instrument;
use uuid::Uuid;

use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::doc::{
  DocDeleteCandidate, DocMetadataStore, DocTitleBackfillCandidate, PageLifecycleCommand, PageLifecycleCommit,
  PageLifecycleRepairCommand, PageLifecycleRepairCommit, SourceRetirementOwnership,
};
use myoxus_domain::document_key::DocumentKey;
use myoxus_domain::entities::{Doc as DocModel, DocEditorKind, DocKind, DocListFilter, DocumentInventoryScope};

use super::{SqlxDocStore, inventory, registration};

#[async_trait]
impl DocMetadataStore for SqlxDocStore {
  #[instrument(skip(self, key), fields(%workspace_id))]
  async fn is_page_moved(&self, workspace_id: Uuid, key: &DocumentKey) -> AuthResult<bool> {
    sqlx::query_scalar(
      "SELECT EXISTS(SELECT 1 FROM workspace_content_operation_redirects r
       WHERE r.source_workspace_id = $1 AND r.source_kind = 'document' AND r.source_id = $2
       AND NOT EXISTS(SELECT 1 FROM docs d WHERE d.workspace_id = $1
         AND (d.external_id = $2 OR d.id::text = $2)))",
    )
    .bind(workspace_id)
    .bind(key.as_str())
    .fetch_one(&self.pool)
    .await
    .map_err(Self::map_db_err)
  }
  #[instrument(skip(self), fields(%workspace_id, %doc_id))]
  async fn has_committed_transfer_from(&self, doc_id: Uuid, workspace_id: Uuid) -> AuthResult<bool> {
    sqlx::query_scalar(
      "SELECT EXISTS(SELECT 1 FROM workspace_content_move_revision_manifests m
       JOIN workspace_content_operations o ON o.id = m.operation_id
       WHERE o.source_workspace_id = $1 AND (m.manifest->'documents') @> $2::jsonb
         AND EXISTS(SELECT 1 FROM workspace_content_publications p WHERE p.kind IN ('move','extract_folder') AND p.operation_id=m.operation_id AND p.manifest_hash=o.manifest_hash))",
    )
    .bind(workspace_id)
    .bind(serde_json::json!([{ "doc_id": doc_id }]))
    .fetch_one(&self.pool)
    .await
    .map_err(Self::map_db_err)
  }

  #[instrument(skip(self, key), fields(%workspace_id))]
  async fn is_page_permanently_deleted(&self, workspace_id: Uuid, key: &DocumentKey) -> AuthResult<bool> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM page_registration_evidence WHERE workspace_id = $1 AND external_id = $2 AND state = 'deleted')")
      .bind(workspace_id).bind(key.as_str()).fetch_one(&self.pool).await.map_err(Self::map_db_err)
  }

  async fn page_registration_state(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
  ) -> AuthResult<Option<myoxus_application::doc::PageRegistrationState>> {
    let state = sqlx::query_scalar::<_, String>("SELECT COALESCE(e.state, 'legacy') FROM docs d LEFT JOIN page_registration_evidence e ON e.workspace_id = d.workspace_id AND e.doc_id = d.id WHERE d.workspace_id = $1 AND d.id = $2 AND d.id <> $1 AND NOT d.is_workspace_root AND d.external_id NOT LIKE 'db$%' AND d.external_id NOT LIKE 'userdata$%'")
      .bind(workspace_id).bind(doc_id).fetch_optional(&self.pool).await.map_err(Self::map_db_err)?;
    state.map(|state| registration::parse_state(&state)).transpose()
  }
  #[instrument(skip(self), fields(%workspace_id, %doc_id))]
  async fn preview_source_identity(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
  ) -> AuthResult<Option<myoxus_application::doc::DocPreviewSourceIdentity>> {
    let row = sqlx::query(
      r#"
      SELECT d.title,
             COALESCE(d.public_mode, 'page') AS public_mode,
             d.deleted_at IS NOT NULL AS deleted,
             (EXTRACT(EPOCH FROM d.updated_at) * 1000000)::BIGINT AS metadata_revision,
             GREATEST(
               COALESCE(s.last_sequence, 0),
               COALESCE((SELECT MAX(u.sequence)
                         FROM doc_updates u
                         WHERE u.workspace_id = d.workspace_id AND u.doc_id = d.id), 0)
             ) AS revision
      FROM docs d
      LEFT JOIN doc_snapshots s
        ON s.workspace_id = d.workspace_id AND s.doc_id = d.id
      WHERE d.workspace_id = $1 AND d.id = $2
      "#,
    )
    .bind(workspace_id)
    .bind(doc_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(row.map(|row| myoxus_application::doc::DocPreviewSourceIdentity {
      revision: row.get("revision"),
      metadata_revision: row.get("metadata_revision"),
      title: row.get::<Option<String>, _>("title").unwrap_or_default(),
      public_mode: row.get("public_mode"),
      deleted: row.get("deleted"),
    }))
  }

  #[instrument(skip_all)]
  async fn preview_source_identities(
    &self,
    workspace_id: Uuid,
    doc_ids: &[Uuid],
  ) -> AuthResult<HashMap<Uuid, myoxus_application::doc::DocPreviewSourceIdentity>> {
    if doc_ids.is_empty() {
      return Ok(HashMap::new());
    }
    let rows = sqlx::query(
      r#"
      SELECT d.id, d.title, COALESCE(d.public_mode, 'page') AS public_mode,
             d.deleted_at IS NOT NULL AS deleted,
             (EXTRACT(EPOCH FROM d.updated_at) * 1000000)::BIGINT AS metadata_revision,
             GREATEST(COALESCE(s.last_sequence, 0),
               COALESCE((SELECT MAX(u.sequence) FROM doc_updates u
                         WHERE u.workspace_id=d.workspace_id AND u.doc_id=d.id), 0)) AS revision
      FROM docs d LEFT JOIN doc_snapshots s ON s.workspace_id=d.workspace_id AND s.doc_id=d.id
      WHERE d.workspace_id=$1 AND d.id=ANY($2) AND NOT d.blocked
    "#,
    )
    .bind(workspace_id)
    .bind(doc_ids)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(
      rows
        .into_iter()
        .map(|row| {
          (
            row.get("id"),
            myoxus_application::doc::DocPreviewSourceIdentity {
              revision: row.get("revision"),
              metadata_revision: row.get("metadata_revision"),
              title: row.get::<Option<String>, _>("title").unwrap_or_default(),
              public_mode: row.get("public_mode"),
              deleted: row.get("deleted"),
            },
          )
        })
        .collect(),
    )
  }

  #[instrument(skip_all)]
  async fn preview_source_identities_with_excerpts(
    &self,
    workspace_id: Uuid,
    doc_ids: &[Uuid],
  ) -> AuthResult<HashMap<Uuid, myoxus_application::doc::DocPreviewSourceWithExcerpt>> {
    if doc_ids.is_empty() {
      return Ok(HashMap::new());
    }
    let rows = sqlx::query(
      r#"
      SELECT d.id,
             d.title,
             COALESCE(d.public_mode, 'page') AS public_mode,
             d.deleted_at IS NOT NULL AS deleted,
             (EXTRACT(EPOCH FROM d.updated_at) * 1000000)::BIGINT AS metadata_revision,
             GREATEST(
               COALESCE(s.last_sequence, 0),
               COALESCE(u.max_sequence, 0)
             ) AS revision,
             p.revision AS cached_revision,
             p.metadata_revision AS cached_metadata_revision,
             p.title AS cached_title,
             p.public_mode AS cached_public_mode,
             p.excerpt_version AS cached_excerpt_version,
             p.policy_revision AS cached_policy_revision,
             p.payload AS cached_payload,
             p.asset_revisions AS cached_asset_revisions,
             p.empty AS cached_empty
      FROM docs d
      LEFT JOIN doc_snapshots s
        ON s.workspace_id = d.workspace_id AND s.doc_id = d.id
      LEFT JOIN (
        SELECT doc_id, MAX(sequence) AS max_sequence
        FROM doc_updates
        WHERE workspace_id = $1 AND doc_id = ANY($2)
        GROUP BY doc_id
      ) u
        ON u.doc_id = d.id
      LEFT JOIN doc_preview_excerpts p
        ON p.workspace_id = d.workspace_id AND p.doc_id = d.id
      WHERE d.workspace_id = $1 AND d.id = ANY($2) AND NOT d.blocked
      "#,
    )
    .bind(workspace_id)
    .bind(doc_ids)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    let mut out = HashMap::with_capacity(rows.len());
    for row in rows {
      let doc_id: Uuid = row.get("id");
      let identity = myoxus_application::doc::DocPreviewSourceIdentity {
        revision: row.get("revision"),
        metadata_revision: row.get("metadata_revision"),
        title: row.get::<Option<String>, _>("title").unwrap_or_default(),
        public_mode: row.get("public_mode"),
        deleted: row.get("deleted"),
      };
      let persisted = match (
        row.get::<Option<i64>, _>("cached_revision"),
        row.get::<Option<i64>, _>("cached_metadata_revision"),
        row.get::<Option<String>, _>("cached_title"),
        row.get::<Option<String>, _>("cached_public_mode"),
        row.get::<Option<String>, _>("cached_excerpt_version"),
        row.get::<Option<String>, _>("cached_policy_revision"),
        row.get::<Option<serde_json::Value>, _>("cached_payload"),
        row.get::<Option<serde_json::Value>, _>("cached_asset_revisions"),
        row.get::<Option<bool>, _>("cached_empty"),
      ) {
        (
          Some(revision),
          Some(metadata_revision),
          Some(title),
          Some(public_mode),
          Some(excerpt_version),
          Some(policy_revision),
          Some(payload),
          Some(asset_revisions_json),
          Some(empty),
        ) => serde_json::from_value::<Vec<(String, Option<String>)>>(asset_revisions_json)
          .ok()
          .map(|asset_revisions| myoxus_application::doc::PersistedPreviewExcerpt {
            workspace_id,
            doc_id,
            revision,
            metadata_revision,
            title,
            public_mode,
            excerpt_version,
            policy_revision,
            payload,
            asset_revisions,
            empty,
          }),
        _ => None,
      };
      out.insert(
        doc_id,
        myoxus_application::doc::DocPreviewSourceWithExcerpt { identity, persisted },
      );
    }
    Ok(out)
  }

  #[instrument(skip_all)]
  async fn upsert_persisted_preview_excerpt(
    &self,
    record: &myoxus_application::doc::PersistedPreviewExcerpt,
  ) -> AuthResult<()> {
    let asset_revisions =
      serde_json::to_value(&record.asset_revisions).map_err(|e| AuthError::Storage(e.to_string()))?;
    sqlx::query(
      r#"
      INSERT INTO doc_preview_excerpts (
        workspace_id, doc_id, revision, metadata_revision, title, public_mode,
        excerpt_version, policy_revision, payload, asset_revisions, empty, updated_at
      )
      VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, now())
      ON CONFLICT (workspace_id, doc_id) DO UPDATE SET
        revision = EXCLUDED.revision,
        metadata_revision = EXCLUDED.metadata_revision,
        title = EXCLUDED.title,
        public_mode = EXCLUDED.public_mode,
        excerpt_version = EXCLUDED.excerpt_version,
        policy_revision = EXCLUDED.policy_revision,
        payload = EXCLUDED.payload,
        asset_revisions = EXCLUDED.asset_revisions,
        empty = EXCLUDED.empty,
        updated_at = now()
      WHERE doc_preview_excerpts.revision <= EXCLUDED.revision
      "#,
    )
    .bind(record.workspace_id)
    .bind(record.doc_id)
    .bind(record.revision)
    .bind(record.metadata_revision)
    .bind(&record.title)
    .bind(&record.public_mode)
    .bind(&record.excerpt_version)
    .bind(&record.policy_revision)
    .bind(&record.payload)
    .bind(&asset_revisions)
    .bind(record.empty)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(())
  }

  #[instrument(skip_all)]
  async fn metadata_by_external_keys(
    &self,
    workspace_id: Uuid,
    keys: &[String],
  ) -> AuthResult<HashMap<String, myoxus_domain::entities::Doc>> {
    if keys.is_empty() {
      return Ok(HashMap::new());
    }
    let rows = sqlx::query(
      "SELECT d.id, d.external_id, d.workspace_id, d.userspace_owner_id, d.title, d.meta, d.blocked,
              d.is_workspace_root, d.doc_kind, d.public_mode, d.default_role, d.created_by, d.updated_by,
              d.created_at, d.updated_at, d.deleted_at,
              CASE
                WHEN w.doc_id IS NOT NULL THEN 'workbook'
                WHEN wd.doc_id IS NOT NULL THEN 'word_document'
                ELSE 'standard'
              END AS editor_kind,
              p.primary_mode
       FROM docs d
       LEFT JOIN document_workbooks w ON w.doc_id = d.id
       LEFT JOIN document_word_docs wd ON wd.doc_id = d.id
       LEFT JOIN document_presentation_state p ON p.doc_id = d.id
       WHERE d.workspace_id=$1 AND d.external_id=ANY($2) AND d.deleted_at IS NULL",
    )
    .bind(workspace_id)
    .bind(keys)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(
      rows
        .into_iter()
        .map(|row| {
          let doc = self.map_doc_row(row);
          (doc.external_id.clone(), doc)
        })
        .collect(),
    )
  }

  async fn commit_page_lifecycle(
    &self,
    command: PageLifecycleCommand,
  ) -> AuthResult<myoxus_application::doc::PageLifecycleResult> {
    self.commit_lifecycle_with_native_ack(command, None, None).await
  }
  async fn commit_automation_page_lifecycle(
    &self,
    command: PageLifecycleCommand,
    fence: myoxus_domain::workspace_automation::AutomationEffectFence,
  ) -> AuthResult<myoxus_application::doc::PageLifecycleResult> {
    self.commit_lifecycle_with_native_ack(command, None, Some(fence)).await
  }
  async fn commit_project_page_lifecycle(
    &self,
    command: PageLifecycleCommand,
    ack: myoxus_application::workspace::ProjectDocumentAck,
  ) -> AuthResult<PageLifecycleCommit> {
    self
      .commit_lifecycle_with_native_ack(command, Some(ack), None)
      .await?
      .into_commit()
  }

  async fn page_projection_root_sequence(&self, workspace_id: Uuid) -> AuthResult<i64> {
    sqlx::query_scalar(
      "SELECT GREATEST(
         COALESCE((SELECT MAX(sequence) FROM doc_updates WHERE workspace_id = $1 AND doc_id = $1), 0),
         COALESCE((SELECT last_sequence FROM doc_snapshots WHERE workspace_id = $1 AND doc_id = $1), 0)
       )
       FROM docs
       WHERE id = $1 AND workspace_id = $1 AND is_workspace_root",
    )
    .bind(workspace_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(|| AuthError::NotFound("workspace root document".to_string()))
  }

  async fn scan_page_projection_sql(
    &self,
    workspace_id: Uuid,
    after_external_doc_id: Option<&str>,
    limit: usize,
  ) -> AuthResult<Vec<myoxus_application::doc::PageProjectionSqlRow>> {
    let kind_filter = inventory::doc_kind_predicate(DocumentInventoryScope::PageProjection);
    sqlx::query(sqlx::AssertSqlSafe(format!(
      "SELECT id, external_id, title, deleted_at IS NOT NULL AS is_trashed
       FROM docs
       WHERE workspace_id = $1
         AND {kind_filter}
         AND ($2::text IS NULL OR external_id > $2)
       ORDER BY external_id, id
       LIMIT $3"
    )))
    .bind(workspace_id)
    .bind(after_external_doc_id)
    .bind(i64::try_from(limit).map_err(|_| AuthError::InvalidInput("page projection limit is invalid".to_string()))?)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)
    .map(|rows| rows.into_iter().map(Self::map_page_projection_sql_row).collect())
  }

  async fn scan_page_projection_leaf_ids(
    &self,
    workspace_id: Uuid,
    after_doc_id: Option<Uuid>,
    limit: usize,
  ) -> AuthResult<Vec<Uuid>> {
    sqlx::query_scalar(
      "SELECT leaves.doc_id FROM (
         SELECT doc_id FROM doc_updates WHERE workspace_id = $1 AND doc_id <> $1
         UNION
         SELECT doc_id FROM doc_snapshots WHERE workspace_id = $1 AND doc_id <> $1
       ) leaves
       WHERE ($2::uuid IS NULL OR leaves.doc_id > $2)
         AND NOT EXISTS (
           SELECT 1 FROM docs d
           WHERE d.workspace_id = $1 AND d.id = leaves.doc_id AND d.doc_kind = 'system'
         )
       ORDER BY leaves.doc_id
       LIMIT $3",
    )
    .bind(workspace_id)
    .bind(after_doc_id)
    .bind(i64::try_from(limit).map_err(|_| AuthError::InvalidInput("page projection limit is invalid".to_string()))?)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)
  }

  async fn page_projection_sql_by_external_ids(
    &self,
    workspace_id: Uuid,
    external_doc_ids: &[String],
  ) -> AuthResult<Vec<myoxus_application::doc::PageProjectionSqlRow>> {
    if external_doc_ids.is_empty() {
      return Ok(Vec::new());
    }
    let kind_filter = inventory::doc_kind_predicate(DocumentInventoryScope::PageProjection);
    sqlx::query(sqlx::AssertSqlSafe(format!(
      "SELECT id, external_id, title, deleted_at IS NOT NULL AS is_trashed
       FROM docs
       WHERE workspace_id = $1 AND {kind_filter} AND external_id = ANY($2)
       ORDER BY external_id, id"
    )))
    .bind(workspace_id)
    .bind(external_doc_ids)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)
    .map(|rows| rows.into_iter().map(Self::map_page_projection_sql_row).collect())
  }

  async fn page_projection_sql_by_doc_ids(
    &self,
    workspace_id: Uuid,
    doc_ids: &[Uuid],
  ) -> AuthResult<Vec<myoxus_application::doc::PageProjectionSqlRow>> {
    if doc_ids.is_empty() {
      return Ok(Vec::new());
    }
    let kind_filter = inventory::doc_kind_predicate(DocumentInventoryScope::PageProjection);
    sqlx::query(sqlx::AssertSqlSafe(format!(
      "SELECT id, external_id, title, deleted_at IS NOT NULL AS is_trashed
       FROM docs
       WHERE workspace_id = $1 AND {kind_filter} AND id = ANY($2)
       ORDER BY id"
    )))
    .bind(workspace_id)
    .bind(doc_ids)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)
    .map(|rows| rows.into_iter().map(Self::map_page_projection_sql_row).collect())
  }

  async fn page_projection_existing_doc_ids(&self, doc_ids: &[Uuid]) -> AuthResult<Vec<Uuid>> {
    if doc_ids.is_empty() {
      return Ok(Vec::new());
    }
    sqlx::query_scalar("SELECT id FROM docs WHERE id = ANY($1) ORDER BY id")
      .bind(doc_ids)
      .fetch_all(&self.pool)
      .await
      .map_err(Self::map_db_err)
  }

  async fn page_projection_leaf_presence(&self, workspace_id: Uuid, doc_ids: &[Uuid]) -> AuthResult<Vec<Uuid>> {
    if doc_ids.is_empty() {
      return Ok(Vec::new());
    }
    sqlx::query_scalar(
      "SELECT doc_id FROM (
         SELECT doc_id FROM doc_updates WHERE workspace_id = $1 AND doc_id = ANY($2)
         UNION
         SELECT doc_id FROM doc_snapshots WHERE workspace_id = $1 AND doc_id = ANY($2)
       ) leaves
       ORDER BY doc_id",
    )
    .bind(workspace_id)
    .bind(doc_ids)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)
  }

  #[instrument(skip(self, command), fields(workspace_id = %command.workspace_id, doc_id = %command.doc_id))]
  async fn commit_page_lifecycle_repair(
    &self,
    command: PageLifecycleRepairCommand,
  ) -> AuthResult<PageLifecycleRepairCommit> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    Self::lock_page_lifecycle_documents(&mut tx, command.workspace_id, command.doc_id).await?;
    Self::require_standard_page_in_tx(&mut tx, command.doc_id).await?;
    let current =
      Self::read_page_audit_state_in_tx(&mut tx, command.workspace_id, command.doc_id, &command.external_doc_id)
        .await?;
    Self::registration_request(
      &mut tx,
      command.workspace_id,
      &command.external_doc_id,
      Some(command.doc_id),
    )
    .await?;
    if current.sql_title.is_none() {
      let moved: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM workspace_content_operation_redirects
         WHERE source_workspace_id=$1 AND source_kind='document' AND source_id=$2)",
      )
      .bind(command.workspace_id)
      .bind(&command.external_doc_id)
      .fetch_one(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if moved {
        return Err(AuthError::NotFound("document".into()));
      }
    }
    let already_consistent = current.external_doc_id.as_deref() == Some(command.external_doc_id.as_str())
      && !current.identity_conflict
      && current.sql_title.as_deref() == Some(command.title.as_str())
      && current.sql_trashed == Some(command.is_trashed)
      && current.root_title.as_deref() == Some(command.title.as_str())
      && current.root_trashed == Some(command.is_trashed)
      && current.leaf_exists
      && current.leaf_title.as_deref() == Some(command.title.as_str());
    if already_consistent {
      tx.rollback().await.map_err(Self::map_db_err)?;
      return Ok(PageLifecycleRepairCommit {
        changed: false,
        leaf_sequence: None,
        root_sequence: None,
      });
    }
    if current != command.expected_state {
      return Err(AuthError::InvalidInput("MIX_PAGE_REPAIR_TARGET_CHANGED".to_string()));
    }

    let root_exists: bool =
      sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM docs WHERE id = $1 AND workspace_id = $1 AND is_workspace_root)")
        .bind(command.workspace_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    if !root_exists {
      return Err(AuthError::NotFound("workspace root document".to_string()));
    }
    let committed_at = chrono::Utc::now();
    if command.ensure_sql_metadata {
      sqlx::query(
        "WITH requested_language AS (
           SELECT COALESCE(
             NULLIF(values->>'defaultDocumentLanguage', ''),
             NULLIF(values->>'locale', '')
           ) AS key
           FROM user_preferences
           WHERE user_id = $4
             AND NOT EXISTS (
               SELECT 1 FROM document_workspace_settings settings
               WHERE settings.workspace_id = $2
                 AND settings.default_language_id IS NOT NULL
                 AND settings.updated_by IS NOT NULL
             )
             AND NOT EXISTS (
               SELECT 1 FROM organization_document_settings settings
               WHERE settings.organization_id = document_metadata_effective_organization_id($2)
                 AND settings.default_language_id IS NOT NULL
                 AND settings.updated_by IS NOT NULL
             )
         ), preferred_language AS (
           SELECT language.id
           FROM requested_language requested
           JOIN language_definition language
             ON language.is_active
            AND (
              lower(language.key) = lower(requested.key)
              OR lower(language.key) = lower(split_part(requested.key, '-', 1))
            )
           ORDER BY (lower(language.key) = lower(requested.key)) DESC,
                    language.sort_order,
                    language.key
           LIMIT 1
         )
         INSERT INTO docs (
           id, external_id, workspace_id, title, is_workspace_root,
           created_by, updated_by, language_id, created_at, updated_at, deleted_at
         ) VALUES ($1, $7, $2, $3, false, $4, $4,
                   (SELECT id FROM preferred_language), $5, $5,
                   CASE WHEN $6 THEN $5 ELSE NULL END)",
      )
      .bind(command.doc_id)
      .bind(command.workspace_id)
      .bind(&command.title)
      .bind(command.actor_user_id)
      .bind(committed_at)
      .bind(command.is_trashed)
      .bind(&command.external_doc_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    }

    let effective_is_trashed = if !command.ensure_sql_metadata
      && (current.sql_title.as_deref() != Some(command.title.as_str())
        || current.sql_trashed != Some(command.is_trashed))
    {
      // Never resurrect a folder-deleted `overview` document via generic page
      // lifecycle repair while its `workspace_overview_documents.folder_deleted_at`
      // binding is still soft-deleted (OverviewReconcilerService owns its lifecycle).
      sqlx::query_scalar::<_, bool>(
        "UPDATE docs
         SET title = $3,
             deleted_at = CASE
               WHEN $4 THEN COALESCE(deleted_at, $6)
               WHEN doc_kind = 'overview' AND EXISTS (
                 SELECT 1 FROM workspace_overview_documents wod
                  WHERE wod.workspace_id = docs.workspace_id
                    AND wod.doc_id = docs.id
                    AND wod.folder_deleted_at IS NOT NULL
               ) THEN deleted_at
               ELSE NULL
             END,
             updated_by = $5, updated_at = $6
         WHERE workspace_id = $1 AND id = $2 AND NOT is_workspace_root
         RETURNING deleted_at IS NOT NULL",
      )
      .bind(command.workspace_id)
      .bind(command.doc_id)
      .bind(&command.title)
      .bind(command.is_trashed)
      .bind(command.actor_user_id)
      .bind(committed_at)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::map_db_err)?
      .unwrap_or(command.is_trashed)
    } else {
      command.is_trashed
    };

    let leaf_needs_update = command.ensure_leaf || current.leaf_title.as_deref() != Some(command.title.as_str());
    let leaf = if leaf_needs_update {
      let delta = if command.ensure_leaf {
        myoxus_application::markdown::empty_page_to_yjs(&command.title)
      } else {
        let leaf_state = Self::load_full_doc_in_tx(&mut tx, command.workspace_id, command.doc_id).await?;
        yjs::update_document_title(&leaf_state, &command.title).map_err(AuthError::Storage)?
      };
      Some(Self::append_lifecycle_delta(&mut tx, command.workspace_id, command.doc_id, delta).await?)
    } else {
      None
    };

    let root_state = Self::load_full_doc_in_tx(&mut tx, command.workspace_id, command.workspace_id).await?;
    let root_delta = if command.ensure_root_entry {
      let repaired_doc_kind =
        sqlx::query_scalar::<_, String>("SELECT doc_kind FROM docs WHERE workspace_id = $1 AND id = $2")
          .bind(command.workspace_id)
          .bind(command.doc_id)
          .fetch_optional(&mut *tx)
          .await
          .map_err(Self::map_db_err)?
          .map(|value| DocKind::from_storage(&value))
          .unwrap_or(DocKind::Content);
      let create = Self::create_root_page_delta(
        &root_state,
        &command.external_doc_id,
        &command.title,
        repaired_doc_kind,
        committed_at,
      )?;
      if effective_is_trashed {
        let merged = if root_state.is_empty() {
          create.clone()
        } else {
          yjs::merge_updates(vec![root_state, create.clone()]).map_err(AuthError::Storage)?
        };
        let trash = Self::update_root_page_delta(
          &merged,
          &command.external_doc_id,
          Some(&command.title),
          Some(true),
          committed_at,
        )?;
        yjs::merge_updates(vec![create, trash]).map_err(AuthError::Storage)?
      } else {
        create
      }
    } else {
      Self::update_root_page_delta(
        &root_state,
        &command.external_doc_id,
        Some(&command.title),
        Some(effective_is_trashed),
        committed_at,
      )?
    };
    let root = Self::append_lifecycle_delta(&mut tx, command.workspace_id, command.workspace_id, root_delta).await?;

    // Exact-target repair is explicit registration authority. Reuse completion
    // so retained creation intent also marks the repaired root for late delivery.
    Self::finish_page_registration(
      &mut tx,
      command.workspace_id,
      command.doc_id,
      &command.external_doc_id,
      Some(command.actor_user_id),
      Some(myoxus_application::doc::PageRegistrationState::Legacy),
      yjs::page_registration::PageRegistrationProjection {
        title: Some(command.title.clone()),
        ..Default::default()
      },
      true,
    )
    .await?;

    let mut updates = Vec::with_capacity(2);
    if let Some(leaf) = &leaf {
      updates.push(serde_json::json!({ "docId": leaf.doc_id, "sequence": leaf.sequence }));
    }
    updates.push(serde_json::json!({ "docId": root.doc_id, "sequence": root.sequence }));
    sqlx::query(
      "INSERT INTO outbox_events (id, aggregate_type, aggregate_id, event_type, payload, created_at)
       VALUES (gen_random_uuid(), 'doc', $1::text, 'workspace_doc_broadcast', $2, now())",
    )
    .bind(command.doc_id)
    .bind(serde_json::json!({
      "workspaceId": command.workspace_id,
      "actorUserId": command.actor_user_id,
      "lifecycleOperation": "repair",
      "updates": updates,
      "deliveryAttempts": 0,
    }))
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(PageLifecycleRepairCommit {
      changed: true,
      leaf_sequence: leaf.map(|delta| delta.sequence),
      root_sequence: Some(root.sequence),
    })
  }

  #[instrument(skip(self), fields(external_id))]
  async fn resolve_external_doc_id(
    &self,
    space_id: Uuid,
    space_kind: myoxus_application::doc::DocSpaceKind,
    external_id: &str,
  ) -> AuthResult<Option<Uuid>> {
    let row = match space_kind {
      myoxus_application::doc::DocSpaceKind::Workspace => {
        sqlx::query_scalar("SELECT id FROM docs WHERE workspace_id = $1 AND external_id = $2")
          .bind(space_id)
          .bind(external_id)
          .fetch_optional(&self.pool)
          .await
      }
      myoxus_application::doc::DocSpaceKind::Userspace => {
        sqlx::query_scalar("SELECT id FROM docs WHERE userspace_owner_id = $1 AND external_id = $2")
          .bind(space_id)
          .bind(external_id)
          .fetch_optional(&self.pool)
          .await
      }
    }
    .map_err(Self::map_db_err)?;
    Ok(row)
  }

  /// Insert a new document metadata row associated with a workspace.
  #[instrument(skip(self))]
  async fn create_doc_metadata(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    title: String,
    is_root: bool,
    created_by: Uuid,
  ) -> AuthResult<DocModel> {
    // Note: For workspace docs, userspace_owner_id remains NULL.
    // For userspace docs, workspace_id will be NULL (not yet fully implemented in this method signature)
    let row = sqlx::query(
            r#"
            WITH requested_language AS (
              SELECT COALESCE(
                NULLIF(values->>'defaultDocumentLanguage', ''),
                NULLIF(values->>'locale', '')
              ) AS key
              FROM user_preferences
              WHERE user_id = $5
                AND NOT EXISTS (
                  SELECT 1
                  FROM document_workspace_settings settings
                  WHERE settings.workspace_id = $2
                    AND settings.default_language_id IS NOT NULL
                    AND settings.updated_by IS NOT NULL
                )
                AND NOT EXISTS (
                  SELECT 1
                  FROM organization_document_settings settings
                  WHERE settings.organization_id = document_metadata_effective_organization_id($2)
                    AND settings.default_language_id IS NOT NULL
                    AND settings.updated_by IS NOT NULL
                )
            ), preferred_language AS (
              SELECT language.id
              FROM requested_language requested
              JOIN language_definition language
                ON language.is_active
               AND (
                 lower(language.key) = lower(requested.key)
                 OR lower(language.key) = lower(split_part(requested.key, '-', 1))
               )
              ORDER BY (lower(language.key) = lower(requested.key)) DESC,
                       language.sort_order,
                       language.key
              LIMIT 1
            )
            INSERT INTO docs (
              id, external_id, workspace_id, title, is_workspace_root,
              created_by, updated_by, language_id
            )
            VALUES ($1, $1::text, $2, $3, $4, $5, $5, (SELECT id FROM preferred_language))
            RETURNING id, external_id, workspace_id, userspace_owner_id, title, meta, blocked, is_workspace_root, doc_kind, public_mode, default_role, created_by, updated_by, created_at, updated_at, deleted_at, 'standard'::text AS editor_kind, NULL::text AS primary_mode
            "#
        )
        .bind(doc_id)
        .bind(workspace_id)
        .bind(title)
        .bind(is_root)
        .bind(created_by)
        .fetch_one(&self.pool)
        .await
        .map_err(Self::map_db_err)?;

    Ok(self.map_doc_row(row))
  }

  #[instrument(skip(self), fields(%workspace_id, %doc_id, %created_by, doc_kind = doc_kind.as_str()))]
  async fn create_imported_doc_metadata_with_kind(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    title: String,
    created_by: Uuid,
    doc_kind: myoxus_domain::entities::DocKind,
  ) -> AuthResult<DocModel> {
    let row = sqlx::query(
      r#"
      INSERT INTO docs (
        id, external_id, workspace_id, title, is_workspace_root, doc_kind,
        created_by, updated_by
      )
      SELECT $1, $1::text, $2, $3, false, $5, $4, $4
      FROM workspaces
      WHERE id = $2 AND lifecycle_state = 'importing' AND deleted_at IS NULL
      ON CONFLICT (id) DO UPDATE SET title = EXCLUDED.title, updated_by = EXCLUDED.updated_by
      WHERE docs.workspace_id = EXCLUDED.workspace_id
        AND docs.is_workspace_root = false
        AND EXISTS (
          SELECT 1 FROM workspaces
          WHERE id = EXCLUDED.workspace_id
            AND lifecycle_state = 'importing'
            AND deleted_at IS NULL
        )
      RETURNING id, external_id, workspace_id, userspace_owner_id, title, meta,
                blocked, is_workspace_root, doc_kind, public_mode, default_role,
                created_by, updated_by, created_at, updated_at, deleted_at,
                'standard'::text AS editor_kind, NULL::text AS primary_mode
      "#,
    )
    .bind(doc_id)
    .bind(workspace_id)
    .bind(title)
    .bind(created_by)
    .bind(doc_kind.as_str())
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(|| AuthError::InvalidInput("workspace import document identity conflicts".to_string()))?;
    Ok(self.map_doc_row(row))
  }

  #[instrument(skip(self, meta), fields(%workspace_id, %doc_id, is_trashed))]
  async fn apply_imported_doc_metadata(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    title: String,
    meta: serde_json::Value,
    source_timestamp_ms: Option<i64>,
    is_trashed: bool,
  ) -> AuthResult<()> {
    let result = sqlx::query(
      r#"
      UPDATE docs SET
        title = $3,
        meta = $4,
        deleted_at = CASE WHEN $5 THEN COALESCE(deleted_at, now()) ELSE NULL END,
        created_at = COALESCE(to_timestamp($6::double precision / 1000.0), created_at),
        updated_at = COALESCE(to_timestamp($6::double precision / 1000.0), now())
      WHERE workspace_id = $1 AND id = $2
      "#,
    )
    .bind(workspace_id)
    .bind(doc_id)
    .bind(title)
    .bind(meta)
    .bind(is_trashed)
    .bind(source_timestamp_ms)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    if result.rows_affected() != 1 {
      return Err(AuthError::NotFound("imported document".to_string()));
    }
    Ok(())
  }

  /// Insert a personal (userspace) document metadata row.
  #[instrument(skip(self))]
  async fn create_userspace_doc_metadata(&self, owner_id: Uuid, doc_id: Uuid, title: String) -> AuthResult<DocModel> {
    let row = sqlx::query(
            r#"
            WITH requested_language AS (
              SELECT COALESCE(
                NULLIF(values->>'defaultDocumentLanguage', ''),
                NULLIF(values->>'locale', '')
              ) AS key
              FROM user_preferences
              WHERE user_id = $2
            ), preferred_language AS (
              SELECT language.id
              FROM requested_language requested
              JOIN language_definition language
                ON language.is_active
               AND (
                 lower(language.key) = lower(requested.key)
                 OR lower(language.key) = lower(split_part(requested.key, '-', 1))
               )
              ORDER BY (lower(language.key) = lower(requested.key)) DESC,
                       language.sort_order,
                       language.key
              LIMIT 1
            )
            INSERT INTO docs (
              id, external_id, userspace_owner_id, title, is_workspace_root,
              created_by, updated_by, language_id
            )
            VALUES ($1, $1::text, $2, $3, false, $2, $2, (SELECT id FROM preferred_language))
            RETURNING id, external_id, workspace_id, userspace_owner_id, title, meta, blocked, is_workspace_root, doc_kind, public_mode, default_role, created_by, updated_by, created_at, updated_at, deleted_at, 'standard'::text AS editor_kind, NULL::text AS primary_mode
            "#
        )
        .bind(doc_id)
        .bind(owner_id)
        .bind(title)
        .fetch_one(&self.pool)
        .await
        .map_err(Self::map_db_err)?;

    Ok(self.map_doc_row(row))
  }

  /// Fetch document metadata by ID.
  #[instrument(skip(self))]
  async fn get_doc_metadata(&self, doc_id: Uuid) -> AuthResult<Option<DocModel>> {
    let row = sqlx::query(
      r#"
            SELECT d.id, d.external_id, d.workspace_id, d.userspace_owner_id, d.title, d.meta, d.blocked,
                   d.is_workspace_root, d.doc_kind, d.public_mode, d.default_role, d.created_by, d.updated_by,
                   d.created_at, d.updated_at, d.deleted_at,
                   CASE
                     WHEN w.doc_id IS NOT NULL THEN 'workbook'
                     WHEN wd.doc_id IS NOT NULL THEN 'word_document'
                     ELSE 'standard'
                   END AS editor_kind,
                   p.primary_mode
            FROM docs d
            LEFT JOIN document_workbooks w ON w.doc_id = d.id
            LEFT JOIN document_word_docs wd ON wd.doc_id = d.id
            LEFT JOIN document_presentation_state p ON p.doc_id = d.id
            WHERE d.id = $1 AND d.deleted_at IS NULL
            "#,
    )
    .bind(doc_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    Ok(row.map(|r| self.map_doc_row(r)))
  }

  #[instrument(skip_all)]
  async fn get_doc_metadata_batch(&self, doc_ids: &[Uuid]) -> AuthResult<HashMap<Uuid, DocModel>> {
    if doc_ids.is_empty() {
      return Ok(HashMap::new());
    }
    let rows = sqlx::query(
      "SELECT d.id, d.external_id, d.workspace_id, d.userspace_owner_id, d.title, d.meta, d.blocked,
              d.is_workspace_root, d.doc_kind, d.public_mode, d.default_role, d.created_by, d.updated_by,
              d.created_at, d.updated_at, d.deleted_at,
              CASE
                WHEN w.doc_id IS NOT NULL THEN 'workbook'
                WHEN wd.doc_id IS NOT NULL THEN 'word_document'
                ELSE 'standard'
              END AS editor_kind,
              p.primary_mode
       FROM docs d
       LEFT JOIN document_workbooks w ON w.doc_id = d.id
       LEFT JOIN document_word_docs wd ON wd.doc_id = d.id
       LEFT JOIN document_presentation_state p ON p.doc_id = d.id
       WHERE d.id = ANY($1) AND d.deleted_at IS NULL",
    )
    .bind(doc_ids)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(
      rows
        .into_iter()
        .map(|row| {
          let doc = self.map_doc_row(row);
          (doc.id, doc)
        })
        .collect(),
    )
  }

  #[instrument(skip(self))]
  async fn get_doc_attribution(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
  ) -> AuthResult<Option<myoxus_application::doc::DocAttribution>> {
    let row = sqlx::query(
      r#"SELECT d.created_at, d.updated_at,
                cu.name AS created_by_name, cu.avatar_key AS created_by_avatar,
                uu.name AS updated_by_name, uu.avatar_key AS updated_by_avatar
         FROM docs d
         LEFT JOIN users cu ON cu.id = d.created_by
         LEFT JOIN users uu ON uu.id = d.updated_by
         WHERE d.id = $1 AND d.workspace_id = $2 AND d.deleted_at IS NULL"#,
    )
    .bind(doc_id)
    .bind(workspace_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(row.map(|row| myoxus_application::doc::DocAttribution {
      created_at: row.get("created_at"),
      updated_at: row.get("updated_at"),
      created_by_name: row.get("created_by_name"),
      created_by_avatar_key: row.get("created_by_avatar"),
      updated_by_name: row.get("updated_by_name"),
      updated_by_avatar_key: row.get("updated_by_avatar"),
    }))
  }

  #[instrument(skip(self, doc_ids))]
  async fn resolve_external_doc_ids(&self, workspace_id: Uuid, doc_ids: &[Uuid]) -> AuthResult<HashMap<Uuid, String>> {
    if doc_ids.is_empty() {
      return Ok(HashMap::new());
    }
    let rows =
      sqlx::query("SELECT id, external_id FROM docs WHERE workspace_id = $1 AND id = ANY($2) AND deleted_at IS NULL")
        .bind(workspace_id)
        .bind(doc_ids)
        .fetch_all(&self.pool)
        .await
        .map_err(Self::map_db_err)?;
    Ok(
      rows
        .into_iter()
        .map(|row| (row.get("id"), row.get("external_id")))
        .collect(),
    )
  }

  #[instrument(skip(self, doc_ids), fields(%workspace_id, ?scope))]
  async fn resolve_external_doc_ids_in_scope(
    &self,
    workspace_id: Uuid,
    doc_ids: &[Uuid],
    scope: DocumentInventoryScope,
  ) -> AuthResult<HashMap<Uuid, String>> {
    if doc_ids.is_empty() {
      return Ok(HashMap::new());
    }
    let predicate = inventory::doc_scope_predicate(scope);
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
      "SELECT id, external_id FROM docs WHERE workspace_id = $1 AND id = ANY($2) AND {predicate}"
    )))
    .bind(workspace_id)
    .bind(doc_ids)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(
      rows
        .into_iter()
        .map(|row| (row.get("id"), row.get("external_id")))
        .collect(),
    )
  }

  #[instrument(skip(self, external_ids), fields(%workspace_id, count = external_ids.len()))]
  async fn list_existing_external_ids(
    &self,
    workspace_id: Uuid,
    external_ids: &[String],
  ) -> AuthResult<HashSet<String>> {
    if external_ids.is_empty() {
      return Ok(HashSet::new());
    }
    let rows =
      sqlx::query_scalar::<_, String>("SELECT external_id FROM docs WHERE workspace_id = $1 AND external_id = ANY($2)")
        .bind(workspace_id)
        .bind(external_ids)
        .fetch_all(&self.pool)
        .await
        .map_err(Self::map_db_err)?;
    Ok(rows.into_iter().collect())
  }

  #[instrument(skip(self))]
  async fn list_public_docs(&self, workspace_id: Uuid) -> AuthResult<Vec<DocModel>> {
    let rows = sqlx::query(
      r#"SELECT d.id, d.external_id, d.workspace_id, d.userspace_owner_id, d.title, d.meta, d.blocked,
                d.is_workspace_root, d.doc_kind, d.public_mode, d.default_role,
                d.created_by, d.updated_by, d.created_at, d.updated_at, d.deleted_at,
                CASE
                  WHEN w.doc_id IS NOT NULL THEN 'workbook'
                  WHEN wd.doc_id IS NOT NULL THEN 'word_document'
                  ELSE 'standard'
                END AS editor_kind,
                p.primary_mode
         FROM docs d
         LEFT JOIN document_workbooks w ON w.doc_id = d.id
         LEFT JOIN document_word_docs wd ON wd.doc_id = d.id
         LEFT JOIN document_presentation_state p ON p.doc_id = d.id
         WHERE d.workspace_id = $1 AND d.public_mode IS NOT NULL
           AND d.deleted_at IS NULL AND d.blocked = FALSE
           AND d.doc_kind = 'content'
         ORDER BY d.updated_at DESC"#,
    )
    .bind(workspace_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(rows.into_iter().map(|row| self.map_doc_row(row)).collect())
  }

  /// Lifecycle authorization needs the row even after it entered the trash.
  /// Keep this separate from `get_doc_metadata`, whose `deleted_at IS NULL`
  /// contract protects ordinary read paths from exposing deleted documents.
  #[instrument(skip(self))]
  async fn get_doc_metadata_including_deleted(&self, doc_id: Uuid) -> AuthResult<Option<DocModel>> {
    let row = sqlx::query(
      r#"
            SELECT d.id, d.external_id, d.workspace_id, d.userspace_owner_id, d.title, d.meta, d.blocked,
                   d.is_workspace_root, d.doc_kind, d.public_mode, d.default_role, d.created_by, d.updated_by,
                   d.created_at, d.updated_at, d.deleted_at,
                   CASE
                     WHEN w.doc_id IS NOT NULL THEN 'workbook'
                     WHEN wd.doc_id IS NOT NULL THEN 'word_document'
                     ELSE 'standard'
                   END AS editor_kind,
                   p.primary_mode
            FROM docs d
            LEFT JOIN document_workbooks w ON w.doc_id = d.id
            LEFT JOIN document_word_docs wd ON wd.doc_id = d.id
            LEFT JOIN document_presentation_state p ON p.doc_id = d.id
            WHERE d.id = $1
            "#,
    )
    .bind(doc_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    Ok(row.map(|r| self.map_doc_row(r)))
  }

  #[instrument(skip(self))]
  async fn update_doc_default_role(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    role: myoxus_domain::entities::DocDefaultRole,
    actor_id: Uuid,
  ) -> AuthResult<Option<DocModel>> {
    let role = match role {
      myoxus_domain::entities::DocDefaultRole::Editor => "editor",
      myoxus_domain::entities::DocDefaultRole::Viewer => "viewer",
    };
    let row = sqlx::query(
      r#"WITH updated AS (
           UPDATE docs
           SET default_role = $1, updated_by = $2, updated_at = now()
           WHERE id = $3 AND workspace_id = $4 AND deleted_at IS NULL
           RETURNING id, external_id, workspace_id, userspace_owner_id, title, meta,
                     blocked, is_workspace_root, doc_kind, public_mode, default_role,
                     created_by, updated_by, created_at, updated_at, deleted_at
         )
         SELECT u.*,
                CASE
                  WHEN w.doc_id IS NOT NULL THEN 'workbook'
                  WHEN wd.doc_id IS NOT NULL THEN 'word_document'
                  ELSE 'standard'
                END AS editor_kind,
                p.primary_mode
         FROM updated u
         LEFT JOIN document_workbooks w ON w.doc_id = u.id
         LEFT JOIN document_word_docs wd ON wd.doc_id = u.id
         LEFT JOIN document_presentation_state p ON p.doc_id = u.id"#,
    )
    .bind(role)
    .bind(actor_id)
    .bind(doc_id)
    .bind(workspace_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(row.map(|row| self.map_doc_row(row)))
  }

  #[instrument(skip(self))]
  async fn update_doc_public_mode(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    public_mode: Option<String>,
    actor_id: Uuid,
  ) -> AuthResult<Option<DocModel>> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    if public_mode.is_some() {
      // The row lock serializes this decision with workspace deactivation.
      // Revocation deliberately bypasses the eligibility check.
      let eligible = sqlx::query_scalar::<_, bool>(
        r#"SELECT public AND enable_sharing AND deleted_at IS NULL AND lifecycle_state = 'active'
           FROM workspaces
           WHERE id = $1
           FOR SHARE"#,
      )
      .bind(workspace_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::map_db_err)?
      .unwrap_or(false);
      if !eligible {
        return Err(AuthError::InvalidInput(
          "workspace must be public with sharing enabled before publishing documents".to_string(),
        ));
      }
    }
    let target_kind = sqlx::query_scalar::<_, String>(
      "SELECT doc_kind FROM docs WHERE id = $1 AND workspace_id = $2 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(doc_id)
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let Some(target_kind) = target_kind else {
      return Ok(None);
    };
    let target_kind = DocKind::from_storage(&target_kind);
    if target_kind == DocKind::System {
      return Ok(None);
    }
    if public_mode.is_some() && !target_kind.allows_direct_publish() {
      return Err(AuthError::ActionForbidden);
    }
    let row = sqlx::query(
      r#"WITH updated AS (
           UPDATE docs
           SET public_mode = $1, updated_by = $2, updated_at = now()
           WHERE id = $3 AND workspace_id = $4 AND deleted_at IS NULL
           RETURNING id, external_id, workspace_id, userspace_owner_id, title, meta,
                     blocked, is_workspace_root, doc_kind, public_mode, default_role,
                     created_by, updated_by, created_at, updated_at, deleted_at
         )
         SELECT u.*,
                CASE
                  WHEN w.doc_id IS NOT NULL THEN 'workbook'
                  WHEN wd.doc_id IS NOT NULL THEN 'word_document'
                  ELSE 'standard'
                END AS editor_kind,
                p.primary_mode
         FROM updated u
         LEFT JOIN document_workbooks w ON w.doc_id = u.id
         LEFT JOIN document_word_docs wd ON wd.doc_id = u.id
         LEFT JOIN document_presentation_state p ON p.doc_id = u.id"#,
    )
    .bind(public_mode)
    .bind(actor_id)
    .bind(doc_id)
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(row.map(|row| self.map_doc_row(row)))
  }

  /// Soft-delete a document by setting `deleted_at` and recording a durable
  /// `doc_updated` outbox event so the search index removes any stale entry.
  #[instrument(skip(self))]
  async fn soft_delete_doc(&self, doc_id: Uuid) -> AuthResult<()> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let workspace_id: Option<Uuid> =
      sqlx::query_scalar("UPDATE docs SET deleted_at = now() WHERE id = $1 RETURNING workspace_id")
        .bind(doc_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::map_db_err)?
        .flatten();
    if let Some(workspace_id) = workspace_id {
      Self::append_doc_updated_outbox(&mut tx, doc_id, workspace_id).await?;
    }
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(())
  }

  /// Return the latest persisted clock for each document in a workspace.
  ///
  /// This combines `doc_snapshots.updated_at` with each document's maximum
  /// `doc_updates.server_timestamp`. `after` is an exclusive millisecond lower
  /// bound. External keys are preserved so the response round-trips to the
  /// client's local document identity.
  ///
  /// If a positive filtered query is empty, the unfiltered fallback repairs
  /// clients whose retained clock is newer than all current server state (for
  /// example after a development database reset).
  #[instrument(skip(self))]
  async fn get_space_doc_timestamps(
    &self,
    workspace_id: Uuid,
    after: Option<i64>,
  ) -> AuthResult<std::collections::HashMap<String, i64>> {
    let mut result = std::collections::HashMap::new();

    // Source 1: compacted snapshot clocks. Preserve external IDs so system
    // documents such as `db$...$folders` match their IndexedDB identity.
    // Convert the exclusive millisecond lower bound for PostgreSQL timestamps.
    // Soft-deleted documents are excluded.
    // d.deleted_at IS NULL covers both:
    // - Regular docs where deleted_at is not set (not trashed)
    // - System docs without a docs row (LEFT JOIN → d.id IS NULL → d.deleted_at IS NULL)
    let snapshot_rows = sqlx::query(
      r#"
      SELECT COALESCE(d.external_id, ds.doc_id::text) AS doc_key,
             ds.updated_at
      FROM doc_snapshots ds
      LEFT JOIN docs d ON d.id = ds.doc_id
      WHERE ((ds.workspace_id = $1 AND d.userspace_owner_id IS NULL) OR d.userspace_owner_id = $1)
        AND ($2::BIGINT IS NULL OR ds.updated_at > to_timestamp($2::DOUBLE PRECISION / 1000.0))
        AND d.deleted_at IS NULL
      "#,
    )
    .bind(workspace_id)
    .bind(after)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    for row in snapshot_rows {
      let doc_key: String = row.get("doc_key");
      let updated_at: chrono::DateTime<chrono::Utc> = row.get("updated_at");
      let ts = updated_at.timestamp_millis();
      result.insert(doc_key, ts);
    }

    // Source 2: updates not yet represented by a snapshot. Aggregate before
    // applying the lower bound, then retain the newer of update and snapshot.
    // Apply the same lifecycle filter as the snapshot query.
    // d.deleted_at IS NULL also covers system docs (d.id IS NULL from LEFT JOIN).
    let update_rows = sqlx::query(
      r#"
      SELECT COALESCE(d.external_id, du.doc_id::text) AS doc_key,
             MAX(du.server_timestamp) AS max_ts
      FROM doc_updates du
      LEFT JOIN docs d ON d.id = du.doc_id
      WHERE ((du.workspace_id = $1 AND d.userspace_owner_id IS NULL) OR d.userspace_owner_id = $1)
        AND d.deleted_at IS NULL
      GROUP BY doc_key
      "#,
    )
    .bind(workspace_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    for row in update_rows {
      let doc_key: String = row.get("doc_key");
      let max_ts: chrono::DateTime<chrono::Utc> = row.get("max_ts");
      let ts = max_ts.timestamp_millis();
      // Apply the exclusive lower bound and choose the latest source clock.
      if after.is_none_or(|a| ts > a) {
        let current = result.get(&doc_key).copied().unwrap_or(0);
        if ts > current {
          result.insert(doc_key, ts);
        }
      }
    }

    // A retained client clock can be newer than all current server clocks. An
    // unfiltered retry prevents that stale clock from suppressing every doc.
    if result.is_empty() && after.is_some_and(|a| a > 0) {
      tracing::debug!(
        %workspace_id,
        client_after = after.unwrap_or(0),
        "load-doc-timestamps returned empty with after>0 — falling back to unfiltered query (Option C safety net)"
      );
      // One bounded retry without a lower bound returns the complete clock map.
      return self.get_space_doc_timestamps(workspace_id, None).await;
    }

    Ok(result)
  }

  /// Permanently delete a document and all owned data.
  ///
  /// `hard_delete_doc_scoped` enforces workspace isolation. Foreign-key
  /// cascades remove relational `docs(id)` dependents; denormalized text-keyed
  /// search and Copilot records are removed explicitly in the same transaction.
  #[instrument(skip(self))]
  async fn hard_delete_doc(&self, workspace_id: Uuid, doc_id: Uuid) -> AuthResult<()> {
    self.hard_delete_doc_scoped(workspace_id, doc_id).await?;
    Ok(())
  }

  #[instrument(skip(self, external_ids), fields(doc_count = external_ids.len()))]
  async fn list_delete_candidates(
    &self,
    workspace_id: Uuid,
    external_ids: &[String],
  ) -> AuthResult<Vec<DocDeleteCandidate>> {
    if external_ids.is_empty() {
      return Ok(Vec::new());
    }

    let rows = sqlx::query(
      r#"
      SELECT id,
             external_id AS client_doc_id,
             title,
             workspace_id,
             is_workspace_root,
             doc_kind,
             deleted_at
      FROM docs
      WHERE workspace_id = $1
        AND external_id = ANY($2)
      "#,
    )
    .bind(workspace_id)
    .bind(external_ids)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    Ok(rows.into_iter().map(Self::map_delete_candidate_row).collect())
  }

  #[instrument(skip(self))]
  async fn list_trashed_delete_candidates(
    &self,
    workspace_id: Uuid,
    limit: i64,
  ) -> AuthResult<Vec<DocDeleteCandidate>> {
    let predicate = inventory::doc_scope_predicate(DocumentInventoryScope::UserTrash);
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
      r#"
      SELECT id,
             external_id AS client_doc_id,
             title,
             workspace_id,
             is_workspace_root,
             doc_kind,
             deleted_at
      FROM docs
      WHERE workspace_id = $1
        AND {predicate}
      ORDER BY deleted_at ASC, id ASC
      LIMIT $2
      "#
    )))
    .bind(workspace_id)
    .bind(limit.max(0))
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    Ok(rows.into_iter().map(Self::map_delete_candidate_row).collect())
  }

  #[instrument(skip(self))]
  async fn hard_delete_doc_scoped(&self, workspace_id: Uuid, doc_id: Uuid) -> AuthResult<bool> {
    self.hard_delete_doc_scoped_inner(workspace_id, doc_id, None).await
  }

  async fn hard_delete_doc_scoped_at_revision(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    revision: i64,
    ownership: SourceRetirementOwnership,
  ) -> AuthResult<bool> {
    self
      .hard_delete_doc_scoped_inner(workspace_id, doc_id, Some((revision, ownership)))
      .await
  }

  /// Return document IDs that need the title backfill job.
  ///
  /// Both `NULL` and empty titles qualify. `limit` bounds the batch; ordering is
  /// intentionally unspecified.
  #[instrument(skip(self))]
  async fn find_docs_without_title(&self, workspace_id: Uuid, limit: i64) -> AuthResult<Vec<Uuid>> {
    // Soft-deleted documents may also receive a harmless title backfill.
    let rows = sqlx::query("SELECT id FROM docs WHERE workspace_id = $1 AND (title IS NULL OR title = '') LIMIT $2")
      .bind(workspace_id)
      .bind(limit)
      .fetch_all(&self.pool)
      .await
      .map_err(Self::map_db_err)?;
    Ok(rows.into_iter().map(|r| r.get("id")).collect())
  }

  #[instrument(skip(self))]
  async fn find_title_backfill_candidates(&self, limit: i64) -> AuthResult<Vec<DocTitleBackfillCandidate>> {
    let rows = sqlx::query(
      r#"
      SELECT d.workspace_id, d.id
      FROM docs AS d
      WHERE (d.title IS NULL OR d.title = '')
        AND d.deleted_at IS NULL
        AND d.workspace_id IS NOT NULL
        AND d.id <> d.workspace_id
        AND COALESCE(d.external_id, '') <> 'db$docProperties'
        AND COALESCE(d.external_id, '') NOT LIKE 'db$%$docProperties'
        AND EXISTS (
          SELECT 1
          FROM doc_updates AS u
          WHERE u.doc_id = d.id
        )
      ORDER BY d.updated_at ASC, d.id ASC
      LIMIT $1
      "#,
    )
    .bind(limit)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    Ok(
      rows
        .into_iter()
        .map(|row| DocTitleBackfillCandidate {
          workspace_id: row.get("workspace_id"),
          doc_id: row.get("id"),
        })
        .collect(),
    )
  }

  /// List active ordinary content workspace documents using offset pagination.
  ///
  /// Uses [`DocumentInventoryScope::OrdinaryContent`] plus persisted payload
  /// materialization, ordered newest creation first. Batch-projects `editor_kind`
  /// and `primary_mode` in the same SQL query without N+1 lookups.
  #[instrument(skip(self))]
  async fn list_docs_in_workspace(
    &self,
    workspace_id: Uuid,
    limit: i64,
    offset: i64,
  ) -> AuthResult<Vec<myoxus_domain::entities::Doc>> {
    self
      .list_docs_in_workspace_filtered(workspace_id, &DocListFilter::default(), limit, offset)
      .await
  }

  /// List active materialized workspace documents matching an optional
  /// multi-format discovery filter (`doc_kind`, `editor_kind`, `primary_mode`).
  #[instrument(skip(self))]
  async fn list_docs_in_workspace_filtered(
    &self,
    workspace_id: Uuid,
    filter: &DocListFilter,
    limit: i64,
    offset: i64,
  ) -> AuthResult<Vec<myoxus_domain::entities::Doc>> {
    let kind_predicate = match filter.doc_kind.unwrap_or(DocKind::Content) {
      DocKind::Content => inventory::doc_scope_predicate_aliased(DocumentInventoryScope::OrdinaryContent),
      DocKind::Overview => inventory::doc_scope_predicate_aliased(DocumentInventoryScope::OverviewIntro),
      DocKind::DatabaseRow => "d.deleted_at IS NULL AND NOT d.blocked AND d.doc_kind = 'database_row'",
      DocKind::Template => inventory::doc_scope_predicate_aliased(DocumentInventoryScope::TemplateCatalog),
      DocKind::Guide => inventory::doc_scope_predicate_aliased(DocumentInventoryScope::GuideCatalog),
      DocKind::System | DocKind::Internal => {
        return Err(AuthError::InvalidInput("unsupported doc_kind filter".into()));
      }
    };
    let editor_predicate = match filter.editor_kind {
      None => "",
      Some(DocEditorKind::Workbook) => "AND w.doc_id IS NOT NULL",
      Some(DocEditorKind::WordDocument) => "AND wd.doc_id IS NOT NULL",
      Some(DocEditorKind::Standard) => "AND w.doc_id IS NULL AND wd.doc_id IS NULL",
    };
    let primary_mode_predicate = match filter.primary_mode.as_deref() {
      Some("page") => "AND w.doc_id IS NULL AND wd.doc_id IS NULL AND (p.primary_mode IS NULL OR p.primary_mode = $4)",
      Some(_) => "AND p.primary_mode = $4",
      None => "",
    };
    let materialized = inventory::MATERIALIZED_PAYLOAD_PREDICATE_ALIASED;
    let query = sqlx::query(sqlx::AssertSqlSafe(format!(
      r#"
      SELECT d.id, d.external_id, d.workspace_id, d.userspace_owner_id, d.title, d.meta, d.blocked,
             d.is_workspace_root, d.doc_kind, d.public_mode, d.default_role,
             d.created_by, d.updated_by, d.created_at, d.updated_at, d.deleted_at,
             CASE
               WHEN w.doc_id IS NOT NULL THEN 'workbook'
               WHEN wd.doc_id IS NOT NULL THEN 'word_document'
               ELSE 'standard'
             END AS editor_kind,
             p.primary_mode
      FROM docs d
      LEFT JOIN document_workbooks w ON w.doc_id = d.id
      LEFT JOIN document_word_docs wd ON wd.doc_id = d.id
      LEFT JOIN document_presentation_state p ON p.doc_id = d.id
      WHERE d.workspace_id = $1
        AND {kind_predicate}
        AND {materialized}
        {editor_predicate}
        {primary_mode_predicate}
      ORDER BY d.created_at DESC, d.id ASC
      LIMIT $2 OFFSET $3
      "#
    )))
    .bind(workspace_id)
    .bind(limit)
    .bind(offset);
    let rows = match filter.primary_mode.as_deref() {
      Some(mode) => query.bind(mode).fetch_all(&self.pool).await,
      None => query.fetch_all(&self.pool).await,
    }
    .map_err(Self::map_db_err)?;

    Ok(rows.into_iter().map(|r| self.map_doc_row(r)).collect())
  }

  /// List all live materialized documents across all `doc_kind` values (including
  /// the workspace root and system documents) for sync-timestamp ACL filtering
  /// and legacy pre-cutover consumers.
  #[instrument(skip(self))]
  async fn list_sync_workspace_docs(&self, workspace_id: Uuid) -> AuthResult<Vec<myoxus_domain::entities::Doc>> {
    let materialized_aliased = inventory::MATERIALIZED_PAYLOAD_PREDICATE_ALIASED;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
      r#"
      SELECT d.id, d.external_id, d.workspace_id, d.userspace_owner_id, d.title, d.meta, d.blocked,
             d.is_workspace_root, d.doc_kind, d.public_mode, d.default_role,
             d.created_by, d.updated_by, d.created_at, d.updated_at, d.deleted_at,
             CASE
               WHEN w.doc_id IS NOT NULL THEN 'workbook'
               WHEN wd.doc_id IS NOT NULL THEN 'word_document'
               ELSE 'standard'
             END AS editor_kind,
             p.primary_mode
      FROM docs d
      LEFT JOIN document_workbooks w ON w.doc_id = d.id
      LEFT JOIN document_word_docs wd ON wd.doc_id = d.id
      LEFT JOIN document_presentation_state p ON p.doc_id = d.id
      WHERE d.workspace_id = $1 AND d.deleted_at IS NULL
        AND (d.is_workspace_root = TRUE OR {materialized_aliased})
      ORDER BY d.created_at DESC, d.id ASC
      "#
    )))
    .bind(workspace_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(rows.into_iter().map(|r| self.map_doc_row(r)).collect())
  }

  /// Lightweight ID-only projection for bulk ACL checks on `documentMetadataIndex`.
  ///
  /// Uses [`DocumentInventoryScope::MetadataIndex`] intentionally without any
  /// `EXISTS(doc_snapshots/doc_updates)` check to avoid metadata-index cache poisoning.
  #[instrument(skip(self))]
  async fn list_active_workspace_doc_ids(&self, workspace_id: Uuid) -> AuthResult<Vec<Uuid>> {
    let predicate = inventory::doc_scope_predicate(DocumentInventoryScope::MetadataIndex);
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
      r#"
      SELECT id
      FROM docs
      WHERE workspace_id = $1
        AND {predicate}
      "#
    )))
    .bind(workspace_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)
  }

  #[instrument(skip(self))]
  async fn list_content_docs_in_workspace(
    &self,
    workspace_id: Uuid,
    limit: i64,
  ) -> AuthResult<Vec<myoxus_domain::entities::Doc>> {
    let predicate = inventory::doc_scope_predicate_aliased(DocumentInventoryScope::OrdinaryContent);
    let materialized = inventory::MATERIALIZED_PAYLOAD_PREDICATE_ALIASED;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
      r#"SELECT d.id, d.external_id, d.workspace_id, d.userspace_owner_id, d.title, d.meta, d.blocked,
                d.is_workspace_root, d.doc_kind, d.public_mode, d.default_role,
                d.created_by, d.updated_by, d.created_at, d.updated_at, d.deleted_at,
                CASE
                  WHEN w.doc_id IS NOT NULL THEN 'workbook'
                  WHEN wd.doc_id IS NOT NULL THEN 'word_document'
                  ELSE 'standard'
                END AS editor_kind,
                p.primary_mode
         FROM docs d
         LEFT JOIN document_workbooks w ON w.doc_id = d.id
         LEFT JOIN document_word_docs wd ON wd.doc_id = d.id
         LEFT JOIN document_presentation_state p ON p.doc_id = d.id
         WHERE d.workspace_id = $1
           AND {predicate}
           AND {materialized}
         ORDER BY d.updated_at DESC
         LIMIT $2"#
    )))
    .bind(workspace_id)
    .bind(limit)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(rows.into_iter().map(|row| self.map_doc_row(row)).collect())
  }

  #[instrument(skip(self))]
  async fn count_workspace_documents(&self, workspace_id: Uuid) -> AuthResult<i64> {
    let predicate = inventory::doc_scope_predicate(DocumentInventoryScope::OrdinaryContent);
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
      "SELECT COUNT(*)::BIGINT FROM docs WHERE workspace_id = $1 AND {predicate}"
    )))
    .bind(workspace_id)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::map_db_err)
  }

  #[instrument(skip(self, aliases, properties), fields(%workspace_id, %doc_id))]
  async fn update_doc_custom_properties(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    aliases: &[String],
    properties: &[myoxus_application::doc::DocumentCustomProperty],
  ) -> AuthResult<(String, chrono::DateTime<chrono::Utc>)> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let row = sqlx::query(
      r#"
      SELECT COALESCE(external_id, id::text) AS external_id, meta, doc_kind
      FROM docs
      WHERE workspace_id = $1
        AND id = $2
        AND deleted_at IS NULL
        AND NOT blocked
        AND NOT is_workspace_root
      FOR UPDATE
      "#,
    )
    .bind(workspace_id)
    .bind(doc_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(|| AuthError::NotFound("document".to_string()))?;

    let doc_kind = DocKind::from_storage(row.get::<String, _>("doc_kind").as_str());
    if doc_kind == DocKind::System {
      return Err(AuthError::NotFound("document".to_string()));
    }
    if !doc_kind.allows_business_metadata_patch() {
      return Err(AuthError::ActionForbidden);
    }

    let external_id: String = row.get("external_id");
    let existing_meta: serde_json::Value = row.get("meta");
    let updated_meta = myoxus_application::doc::apply_custom_properties_to_meta(&existing_meta, aliases, properties);

    let updated_at: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
      r#"
      UPDATE docs
      SET meta = $3, updated_at = now()
      WHERE workspace_id = $1 AND id = $2
      RETURNING updated_at
      "#,
    )
    .bind(workspace_id)
    .bind(doc_id)
    .bind(updated_meta)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    tx.commit().await.map_err(Self::map_db_err)?;
    Ok((external_id, updated_at))
  }

  #[instrument(skip(self), fields(%workspace_id))]
  async fn list_workspace_doc_aliases(
    &self,
    workspace_id: Uuid,
  ) -> AuthResult<Vec<myoxus_application::doc::WorkspaceDocumentAliasesEntry>> {
    let predicate = inventory::doc_scope_predicate(DocumentInventoryScope::SearchableContent);
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
      r#"
      SELECT id, COALESCE(external_id, id::text) AS external_id, COALESCE(title, '') AS title, meta
      FROM docs
      WHERE workspace_id = $1
        AND {predicate}
        AND (meta ? 'aliases' OR (meta->'obsidian') ? 'aliases')
      ORDER BY updated_at DESC
      LIMIT 500
      "#
    )))
    .bind(workspace_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    let mut entries = Vec::new();
    for row in rows {
      let meta: serde_json::Value = row.get("meta");
      let aliases = myoxus_application::doc::extract_aliases_from_meta(&meta);
      if aliases.is_empty() {
        continue;
      }
      entries.push(myoxus_application::doc::WorkspaceDocumentAliasesEntry {
        doc_id: row.get("id"),
        external_id: row.get("external_id"),
        title: row.get("title"),
        aliases,
      });
    }
    Ok(entries)
  }
}
