// SPDX-License-Identifier: AGPL-3.0-or-later
use crate::workspace_database::*;

impl PgDatabaseRepository {
  #[allow(clippy::too_many_arguments)]
  pub(in crate::workspace_database) async fn persist_create_row_with_content_document(
    &self,
    database_id: DatabaseId,
    row_id: DatabaseRowId,
    row_kind: DatabaseRowKind,
    title: String,
    created_by: UserId,
    cells: Vec<DatabaseCellValue>,
    precondition: DatabaseEditPrecondition,
    content_document_id: DocId,
  ) -> RepoResult<DatabaseRowRecord> {
    self
      .insert_row(
        database_id,
        row_id,
        row_kind,
        title,
        created_by,
        None,
        cells,
        precondition,
        None,
        Some(content_document_id),
      )
      .await
  }

  pub(in crate::workspace_database) async fn persist_attach_row_content_document(
    &self,
    row_id: DatabaseRowId,
    content_document_id: Uuid,
    updated_by: UserId,
    precondition: DatabaseEditPrecondition,
  ) -> RepoResult<DatabaseRowRecord> {
    let mut tx = self.begin_write().await?;
    let record = Self::attach_row_content_document_in_tx_inner(
      &mut tx,
      row_id,
      content_document_id,
      updated_by,
      precondition,
      false,
    )
    .await?;
    tx.commit().await.map_err(Self::map_sqlx_error)?;
    Ok(record)
  }

  /// Attach an exclusively owned `doc_kind = 'database_row'` document created
  /// inside the caller's atomic `PageLifecycleService` transaction.
  pub(crate) async fn attach_owned_row_content_document_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    row_id: DatabaseRowId,
    content_document_id: Uuid,
    updated_by: UserId,
    precondition: DatabaseEditPrecondition,
  ) -> RepoResult<DatabaseRowRecord> {
    Self::attach_row_content_document_in_tx_inner(tx, row_id, content_document_id, updated_by, precondition, true).await
  }

  async fn attach_row_content_document_in_tx_inner(
    tx: &mut Transaction<'_, Postgres>,
    row_id: DatabaseRowId,
    content_document_id: Uuid,
    updated_by: UserId,
    precondition: DatabaseEditPrecondition,
    owns_content_doc: bool,
  ) -> RepoResult<DatabaseRowRecord> {
    let actual_revision =
      Self::lock_entity_edit_revision(tx, "workspace_database_rows", row_id, "database row").await?;
    Self::assert_edit_precondition(actual_revision, precondition, "database row edit revision")?;
    let (current_content_document_id, current_owns_content_doc): (Option<Uuid>, bool) =
      sqlx::query_as("SELECT doc_id, owns_content_doc FROM workspace_database_rows WHERE id = $1")
        .bind(row_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(Self::map_sqlx_error)?;
    if current_owns_content_doc && !owns_content_doc {
      return Err(RepositoryError::Validation(
        "cannot replace an owned database row content document".to_string(),
      ));
    }
    if current_content_document_id.is_some_and(|current| current != content_document_id) {
      return Err(RepositoryError::Validation(
        "database row already has a different content document".to_string(),
      ));
    }
    let row_workspace_id = sqlx::query_scalar::<_, Uuid>(
      r#"
        SELECT d.workspace_id
        FROM workspace_database_rows r
        JOIN workspace_databases d ON d.id = r.database_id
        WHERE r.id = $1 AND r.deleted_at IS NULL AND d.deleted_at IS NULL
      "#,
    )
    .bind(row_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(Self::map_sqlx_error)?
    .ok_or(RepositoryError::NotFound("database row"))?;
    let (doc_workspace_id, doc_kind): (Uuid, String) =
      sqlx::query_as(r#"SELECT workspace_id, doc_kind FROM docs WHERE id = $1 AND deleted_at IS NULL"#)
        .bind(content_document_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(Self::map_sqlx_error)?
        .ok_or(RepositoryError::NotFound("document"))?;
    if doc_workspace_id != row_workspace_id {
      return Err(RepositoryError::Validation(
        "document must live in the same workspace as the database row".to_string(),
      ));
    }
    let expected_doc_kind = if owns_content_doc { "database_row" } else { "content" };
    if doc_kind != expected_doc_kind {
      return Err(RepositoryError::Validation(if owns_content_doc {
        "owned row content requires a database_row document".to_string()
      } else {
        "only ordinary content documents can be attached to a database row".to_string()
      }));
    }
    let row = sqlx::query(
      r#"
        UPDATE workspace_database_rows r
        SET doc_id = $2,
            owns_content_doc = $4,
            updated_by = $3,
            edit_revision = edit_revision + 1,
            updated_at = now()
        WHERE r.id = $1
        RETURNING r.id, r.database_id, r.doc_id, r.owns_content_doc, r.title, r.position,
          r.row_kind, r.created_by, r.updated_by, r.edit_revision, r.created_at, r.updated_at,
          r.deleted_at
      "#,
    )
    .bind(row_id)
    .bind(content_document_id)
    .bind(updated_by)
    .bind(owns_content_doc)
    .fetch_optional(&mut **tx)
    .await
    .map_err(Self::map_sqlx_error)?
    .ok_or(RepositoryError::NotFound("database row"))?;
    let mapped_row = Self::map_row(row)?;
    Self::assert_database_workspace(tx, mapped_row.database_id, precondition).await?;
    Self::replace_document_references(tx, row_workspace_id, mapped_row.database_id, mapped_row.id).await?;
    Ok(DatabaseRowRecord {
      row: mapped_row,
      cells: Vec::new(),
      cell_revisions: Vec::new(),
    })
  }

  pub(in crate::workspace_database) async fn persist_detach_row_content_document(
    &self,
    row_id: DatabaseRowId,
    updated_by: UserId,
    precondition: DatabaseEditPrecondition,
  ) -> RepoResult<DatabaseRowRecord> {
    let mut tx = self.begin_write().await?;
    let actual_revision =
      Self::lock_entity_edit_revision(&mut tx, "workspace_database_rows", row_id, "database row").await?;
    Self::assert_edit_precondition(actual_revision, precondition, "database row edit revision")?;
    let owns_content_doc: bool =
      sqlx::query_scalar("SELECT owns_content_doc FROM workspace_database_rows WHERE id = $1")
        .bind(row_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(Self::map_sqlx_error)?;
    if owns_content_doc {
      return Err(RepositoryError::Validation(
        "owned database row content document cannot be detached; delete or promote it instead".to_string(),
      ));
    }
    let row = sqlx::query(
      r#"
        UPDATE workspace_database_rows r
        SET doc_id = NULL,
            owns_content_doc = FALSE,
            updated_by = $2,
            edit_revision = edit_revision + 1,
            updated_at = now()
        WHERE r.id = $1
        RETURNING r.id, r.database_id, r.doc_id, r.owns_content_doc, r.title, r.position,
          r.row_kind, r.created_by, r.updated_by, r.edit_revision, r.created_at, r.updated_at,
          r.deleted_at
      "#,
    )
    .bind(row_id)
    .bind(updated_by)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_sqlx_error)?
    .ok_or(RepositoryError::NotFound("database row"))?;
    let mapped_row = Self::map_row(row)?;
    Self::assert_database_workspace(&mut tx, mapped_row.database_id, precondition).await?;
    let workspace_id: WorkspaceId = sqlx::query_scalar("SELECT workspace_id FROM workspace_databases WHERE id = $1")
      .bind(mapped_row.database_id)
      .fetch_one(&mut *tx)
      .await
      .map_err(Self::map_sqlx_error)?;
    Self::replace_document_references(&mut tx, workspace_id, mapped_row.database_id, mapped_row.id).await?;
    tx.commit().await.map_err(Self::map_sqlx_error)?;
    Ok(DatabaseRowRecord {
      row: mapped_row,
      cells: Vec::new(),
      cell_revisions: Vec::new(),
    })
  }

  pub(in crate::workspace_database) async fn persist_delete_row_content_document(
    &self,
    row_id: DatabaseRowId,
    updated_by: UserId,
    precondition: DatabaseEditPrecondition,
  ) -> RepoResult<DatabaseRowRecord> {
    let mut tx = self.begin_write().await?;
    let (database_id, workspace_id): (DatabaseId, WorkspaceId) = sqlx::query_as(
      r#"
        SELECT r.database_id, d.workspace_id
        FROM workspace_database_rows r
        JOIN workspace_databases d ON d.id = r.database_id
        WHERE r.id = $1 AND d.deleted_at IS NULL
        FOR SHARE OF d
      "#,
    )
    .bind(row_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_sqlx_error)?
    .ok_or(RepositoryError::NotFound("database row"))?;
    Self::lock_managed_admission(&mut tx, database_id).await?;
    let actual_revision =
      Self::lock_entity_edit_revision(&mut tx, "workspace_database_rows", row_id, "database row").await?;
    Self::assert_edit_precondition(actual_revision, precondition, "database row edit revision")?;
    let (doc_id, owns_content_doc): (Option<Uuid>, bool) =
      sqlx::query_as("SELECT doc_id, owns_content_doc FROM workspace_database_rows WHERE id = $1")
        .bind(row_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(Self::map_sqlx_error)?;
    let Some(doc_id) = doc_id.filter(|_| owns_content_doc) else {
      return Err(RepositoryError::Validation(
        "only an owned database row content document can be deleted from the row".to_string(),
      ));
    };
    let external_id: Option<String> = sqlx::query_scalar(
      "SELECT external_id FROM docs WHERE id = $1 AND workspace_id = $2 AND doc_kind = 'database_row'",
    )
    .bind(doc_id)
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_sqlx_error)?;

    // Clear the row binding first so deferred FKs and `myoxus_database_content_guard`
    // are satisfied before removing the `docs` row.
    let row = sqlx::query(
      r#"
        UPDATE workspace_database_rows r
        SET doc_id = NULL,
            owns_content_doc = FALSE,
            updated_by = $2,
            edit_revision = edit_revision + 1,
            updated_at = now()
        WHERE r.id = $1
        RETURNING r.id, r.database_id, r.doc_id, r.owns_content_doc, r.title, r.position,
          r.row_kind, r.created_by, r.updated_by, r.edit_revision, r.created_at, r.updated_at,
          r.deleted_at
      "#,
    )
    .bind(row_id)
    .bind(updated_by)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_sqlx_error)?
    .ok_or(RepositoryError::NotFound("database row"))?;
    let mapped_row = Self::map_row(row)?;
    Self::assert_database_workspace(&mut tx, mapped_row.database_id, precondition).await?;
    Self::replace_document_references(&mut tx, workspace_id, mapped_row.database_id, mapped_row.id).await?;

    if let Some(external_id) = external_id {
      crate::doc::SqlxDocStore::hard_delete_owned_database_row_docs_in_tx(
        &mut tx,
        workspace_id,
        &[(doc_id, external_id)],
        Some(updated_by),
      )
      .await
      .map_err(|error| RepositoryError::Storage(error.to_string()))?;
    }
    tx.commit().await.map_err(Self::map_sqlx_error)?;
    Ok(DatabaseRowRecord {
      row: mapped_row,
      cells: Vec::new(),
      cell_revisions: Vec::new(),
    })
  }

  pub(in crate::workspace_database) async fn persist_promote_row_content_document(
    &self,
    row_id: DatabaseRowId,
    updated_by: UserId,
    precondition: DatabaseEditPrecondition,
  ) -> RepoResult<DatabaseRowRecord> {
    let mut tx = self.begin_write().await?;
    let (database_id, workspace_id): (DatabaseId, WorkspaceId) = sqlx::query_as(
      r#"
        SELECT r.database_id, d.workspace_id
        FROM workspace_database_rows r
        JOIN workspace_databases d ON d.id = r.database_id
        WHERE r.id = $1 AND r.deleted_at IS NULL AND d.deleted_at IS NULL
        FOR SHARE OF d
      "#,
    )
    .bind(row_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_sqlx_error)?
    .ok_or(RepositoryError::NotFound("database row"))?;
    Self::lock_managed_admission(&mut tx, database_id).await?;
    let actual_revision =
      Self::lock_entity_edit_revision(&mut tx, "workspace_database_rows", row_id, "database row").await?;
    Self::assert_edit_precondition(actual_revision, precondition, "database row edit revision")?;
    let (doc_id, owns_content_doc): (Option<Uuid>, bool) =
      sqlx::query_as("SELECT doc_id, owns_content_doc FROM workspace_database_rows WHERE id = $1")
        .bind(row_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(Self::map_sqlx_error)?;
    let Some(doc_id) = doc_id.filter(|_| owns_content_doc) else {
      return Err(RepositoryError::Validation(
        "only an owned database row content document can be promoted to standalone".to_string(),
      ));
    };

    // Release exclusive ownership on the row first so the owned-document
    // foreign key permits transitioning `docs.doc_kind` from `'database_row'` to `'content'`.
    let row = sqlx::query(
      r#"
        UPDATE workspace_database_rows r
        SET owns_content_doc = FALSE,
            updated_by = $2,
            edit_revision = edit_revision + 1,
            updated_at = now()
        WHERE r.id = $1
        RETURNING r.id, r.database_id, r.doc_id, r.owns_content_doc, r.title, r.position,
          r.row_kind, r.created_by, r.updated_by, r.edit_revision, r.created_at, r.updated_at,
          r.deleted_at
      "#,
    )
    .bind(row_id)
    .bind(updated_by)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_sqlx_error)?
    .ok_or(RepositoryError::NotFound("database row"))?;
    let mapped_row = Self::map_row(row)?;
    Self::assert_database_workspace(&mut tx, mapped_row.database_id, precondition).await?;

    crate::doc::SqlxDocStore::promote_database_row_doc_in_tx(&mut tx, workspace_id, doc_id, updated_by)
      .await
      .map_err(|error| match error {
        myoxus_application::auth::AuthError::NotFound(_) => RepositoryError::NotFound("database row content document"),
        other => RepositoryError::Storage(other.to_string()),
      })?;
    tx.commit().await.map_err(Self::map_sqlx_error)?;
    Ok(DatabaseRowRecord {
      row: mapped_row,
      cells: Vec::new(),
      cell_revisions: Vec::new(),
    })
  }
}
