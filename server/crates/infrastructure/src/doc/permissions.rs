// SPDX-License-Identifier: AGPL-3.0-or-later
//! [`DocPermissionStore`] implementation for [`SqlxDocStore`].

use async_trait::async_trait;
use sqlx::Row;
use tracing::instrument;
use uuid::Uuid;

use myoxus_application::auth::AuthResult;
use myoxus_application::doc::DocPermissionStore;
use myoxus_domain::entities::DocRole;

use super::SqlxDocStore;

#[async_trait]
impl DocPermissionStore for SqlxDocStore {
  /// Fetch a user's per-document role, returning `None` when no row exists.
  #[instrument(skip(self))]
  async fn get_user_doc_role(&self, user_id: Uuid, doc_id: Uuid) -> AuthResult<Option<DocRole>> {
    let row = sqlx::query("SELECT role FROM doc_user_permissions WHERE user_id = $1 AND doc_id = $2")
      .bind(user_id)
      .bind(doc_id)
      .fetch_optional(&self.pool)
      .await
      .map_err(Self::map_db_err)?;

    Ok(row.map(|r| Self::parse_doc_role(&r.get::<String, _>("role"))))
  }

  /// Insert or update a user's per-document role.
  #[instrument(skip(self))]
  async fn upsert_user_doc_role(&self, user_id: Uuid, doc_id: Uuid, role: DocRole) -> AuthResult<()> {
    self.bulk_upsert_user_doc_roles(&[user_id], doc_id, role, None).await
  }

  /// Remove a user's per-document role grant.
  #[instrument(skip(self))]
  async fn delete_user_doc_role(&self, user_id: Uuid, doc_id: Uuid) -> AuthResult<()> {
    sqlx::query("DELETE FROM doc_user_permissions WHERE user_id = $1 AND doc_id = $2")
      .bind(user_id)
      .bind(doc_id)
      .execute(&self.pool)
      .await
      .map_err(Self::map_db_err)?;
    Ok(())
  }

  /// Persist actual permission transitions and their mail intent in one SQL statement.
  /// Repeating an unchanged grant emits no event; revoked/re-granted access creates
  /// a new event identity, so a later genuine share is not suppressed forever.
  #[instrument(skip_all)]
  async fn bulk_upsert_user_doc_roles(
    &self,
    user_ids: &[Uuid],
    doc_id: Uuid,
    role: DocRole,
    actor: Option<Uuid>,
  ) -> AuthResult<()> {
    if user_ids.is_empty() {
      return Ok(());
    }
    sqlx::query(
      r#"
      WITH changed AS (
        INSERT INTO doc_user_permissions (user_id, doc_id, role)
        SELECT DISTINCT recipient, $2, $3 FROM unnest($1::uuid[]) AS recipient
        ON CONFLICT (user_id, doc_id) DO UPDATE SET role = EXCLUDED.role, updated_at = now()
        WHERE doc_user_permissions.role IS DISTINCT FROM EXCLUDED.role
        RETURNING user_id, doc_id, role
      )
      INSERT INTO outbox_events (id, aggregate_type, aggregate_id, event_type, payload)
      SELECT gen_random_uuid(), 'doc', changed.doc_id::text, 'access_change',
        jsonb_build_object('action', 'document_shared', 'workspaceId', docs.workspace_id,
          'docId', changed.doc_id, 'userId', changed.user_id, 'actorUserId', $4::uuid)
      FROM changed JOIN docs ON docs.id = changed.doc_id
      WHERE docs.workspace_id IS NOT NULL AND docs.deleted_at IS NULL
        AND changed.role IN ('Reader', 'Commenter', 'Editor', 'Manager', 'Owner')
        AND ($4::uuid IS NULL OR changed.user_id <> $4)
    "#,
    )
    .bind(user_ids)
    .bind(doc_id)
    .bind(Self::doc_role_to_db(role))
    .bind(actor)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(())
  }

  /// Batch-revoke roles from multiple users on a single document.
  #[instrument(skip(self))]
  async fn bulk_delete_user_doc_roles(&self, user_ids: &[Uuid], doc_id: Uuid) -> AuthResult<()> {
    if user_ids.is_empty() {
      return Ok(());
    }
    sqlx::query("DELETE FROM doc_user_permissions WHERE user_id = ANY($1) AND doc_id = $2")
      .bind(user_ids)
      .bind(doc_id)
      .execute(&self.pool)
      .await
      .map_err(Self::map_db_err)?;
    Ok(())
  }

  /// List all (user_id, role) pairs that have an explicit permission on a doc.
  #[instrument(skip(self))]
  async fn list_doc_permissions(&self, doc_id: Uuid) -> AuthResult<Vec<(Uuid, DocRole)>> {
    let rows = sqlx::query("SELECT user_id, role FROM doc_user_permissions WHERE doc_id = $1")
      .bind(doc_id)
      .fetch_all(&self.pool)
      .await
      .map_err(Self::map_db_err)?;

    let perms = rows
      .into_iter()
      .map(|r| (r.get("user_id"), Self::parse_doc_role(&r.get::<String, _>("role"))))
      .collect();

    Ok(perms)
  }

  #[instrument(skip(self))]
  async fn list_granted_users(&self, doc_id: Uuid) -> AuthResult<Vec<myoxus_application::doc::DocGrantedUser>> {
    let rows = sqlx::query(
      r#"SELECT dup.role, u.id AS user_id, u.name, u.email, u.avatar_key
         FROM doc_user_permissions dup
         JOIN users u ON u.id = dup.user_id
         WHERE dup.doc_id = $1
         ORDER BY dup.created_at DESC"#,
    )
    .bind(doc_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(
      rows
        .into_iter()
        .map(|row| myoxus_application::doc::DocGrantedUser {
          user_id: row.get("user_id"),
          role: Self::parse_doc_role(&row.get::<String, _>("role")),
          name: row.get("name"),
          email: row.get("email"),
          avatar_key: row.get("avatar_key"),
        })
        .collect(),
    )
  }
}
