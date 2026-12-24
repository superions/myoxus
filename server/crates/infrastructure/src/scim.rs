// SPDX-License-Identifier: AGPL-3.0-or-later
//! PostgreSQL implementation of [`ScimStore`] for SCIM 2.0 bearer tokens and
//! external-ID mappings.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};
use tracing::instrument;
use uuid::Uuid;

use myoxus_application::scim::{ScimError, ScimGroupMapping, ScimStore, ScimTokenRecord, ScimUserMapping};
use myoxus_domain::ids::OrganizationUnitId;

#[derive(Clone)]
pub struct SqlxScimStore {
  pool: PgPool,
}

impl SqlxScimStore {
  pub fn new(pool: PgPool) -> Self {
    Self { pool }
  }

  fn map_db_err(err: sqlx::Error) -> ScimError {
    if let sqlx::Error::Database(ref db_err) = err
      && db_err.code().as_deref() == Some("23505")
    {
      return ScimError::Conflict("SCIM uniqueness constraint violated".to_string());
    }
    ScimError::Internal(err.to_string())
  }

  fn map_token_row(row: sqlx::postgres::PgRow) -> ScimTokenRecord {
    ScimTokenRecord {
      id: row.get("id"),
      label: row.get("label"),
      token_prefix: row.get("token_prefix"),
      token_hash: row.get("token_hash"),
      created_by: row.get("created_by"),
      created_at: row.get("created_at"),
      last_used_at: row.get("last_used_at"),
      revoked_at: row.get("revoked_at"),
    }
  }
}

#[async_trait]
impl ScimStore for SqlxScimStore {
  #[instrument(skip_all)]
  async fn create_token(
    &self,
    label: &str,
    token_prefix: &str,
    token_hash: &str,
    created_by: Option<Uuid>,
  ) -> Result<ScimTokenRecord, ScimError> {
    let row = sqlx::query(
      r#"
      INSERT INTO scim_tokens (label, token_prefix, token_hash, created_by)
      VALUES ($1, $2, $3, $4)
      RETURNING id, label, token_prefix, token_hash, created_by, created_at, last_used_at, revoked_at
      "#,
    )
    .bind(label)
    .bind(token_prefix)
    .bind(token_hash)
    .bind(created_by)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(Self::map_token_row(row))
  }

  #[instrument(skip_all)]
  async fn list_tokens(&self) -> Result<Vec<ScimTokenRecord>, ScimError> {
    let rows = sqlx::query(
      r#"
      SELECT id, label, token_prefix, token_hash, created_by, created_at, last_used_at, revoked_at
      FROM scim_tokens
      ORDER BY created_at DESC, id DESC
      "#,
    )
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(rows.into_iter().map(Self::map_token_row).collect())
  }

  #[instrument(skip_all)]
  async fn get_token_by_id(&self, id: Uuid) -> Result<Option<ScimTokenRecord>, ScimError> {
    let row = sqlx::query(
      r#"
      SELECT id, label, token_prefix, token_hash, created_by, created_at, last_used_at, revoked_at
      FROM scim_tokens
      WHERE id = $1
      "#,
    )
    .bind(id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(row.map(Self::map_token_row))
  }

  #[instrument(skip_all)]
  async fn get_token_by_hash(&self, token_hash: &str) -> Result<Option<ScimTokenRecord>, ScimError> {
    let row = sqlx::query(
      r#"
      SELECT id, label, token_prefix, token_hash, created_by, created_at, last_used_at, revoked_at
      FROM scim_tokens
      WHERE token_hash = $1
      "#,
    )
    .bind(token_hash)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(row.map(Self::map_token_row))
  }

  #[instrument(skip_all)]
  async fn touch_token_last_used(&self, id: Uuid, at: DateTime<Utc>) -> Result<(), ScimError> {
    sqlx::query("UPDATE scim_tokens SET last_used_at = $2 WHERE id = $1")
      .bind(id)
      .bind(at)
      .execute(&self.pool)
      .await
      .map_err(Self::map_db_err)?;
    Ok(())
  }

  #[instrument(skip_all)]
  async fn revoke_token(&self, id: Uuid, at: DateTime<Utc>) -> Result<Option<ScimTokenRecord>, ScimError> {
    let row = sqlx::query(
      r#"
      UPDATE scim_tokens
      SET revoked_at = COALESCE(revoked_at, $2)
      WHERE id = $1
      RETURNING id, label, token_prefix, token_hash, created_by, created_at, last_used_at, revoked_at
      "#,
    )
    .bind(id)
    .bind(at)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(row.map(Self::map_token_row))
  }

  #[instrument(skip_all)]
  async fn get_user_mapping_by_external_id(&self, external_id: &str) -> Result<Option<ScimUserMapping>, ScimError> {
    let row = sqlx::query(
      "SELECT id, external_id, user_id, created_at, updated_at FROM scim_user_mappings WHERE external_id = $1",
    )
    .bind(external_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(row.map(|r| ScimUserMapping {
      id: r.get("id"),
      external_id: r.get("external_id"),
      user_id: r.get("user_id"),
      created_at: r.get("created_at"),
      updated_at: r.get("updated_at"),
    }))
  }

  #[instrument(skip_all)]
  async fn get_user_mapping_by_user_id(&self, user_id: Uuid) -> Result<Option<ScimUserMapping>, ScimError> {
    let row =
      sqlx::query("SELECT id, external_id, user_id, created_at, updated_at FROM scim_user_mappings WHERE user_id = $1")
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(Self::map_db_err)?;
    Ok(row.map(|r| ScimUserMapping {
      id: r.get("id"),
      external_id: r.get("external_id"),
      user_id: r.get("user_id"),
      created_at: r.get("created_at"),
      updated_at: r.get("updated_at"),
    }))
  }

  #[instrument(skip_all)]
  async fn upsert_user_mapping(&self, user_id: Uuid, external_id: &str) -> Result<ScimUserMapping, ScimError> {
    let row = sqlx::query(
      r#"
      INSERT INTO scim_user_mappings (user_id, external_id)
      VALUES ($1, $2)
      ON CONFLICT (user_id) DO UPDATE
        SET external_id = EXCLUDED.external_id,
            updated_at = now()
      RETURNING id, external_id, user_id, created_at, updated_at
      "#,
    )
    .bind(user_id)
    .bind(external_id)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(ScimUserMapping {
      id: row.get("id"),
      external_id: row.get("external_id"),
      user_id: row.get("user_id"),
      created_at: row.get("created_at"),
      updated_at: row.get("updated_at"),
    })
  }

  #[instrument(skip_all)]
  async fn list_user_mappings_by_user_ids(&self, user_ids: &[Uuid]) -> Result<Vec<ScimUserMapping>, ScimError> {
    if user_ids.is_empty() {
      return Ok(Vec::new());
    }
    let rows = sqlx::query(
      "SELECT id, external_id, user_id, created_at, updated_at FROM scim_user_mappings WHERE user_id = ANY($1)",
    )
    .bind(user_ids)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(
      rows
        .into_iter()
        .map(|r| ScimUserMapping {
          id: r.get("id"),
          external_id: r.get("external_id"),
          user_id: r.get("user_id"),
          created_at: r.get("created_at"),
          updated_at: r.get("updated_at"),
        })
        .collect(),
    )
  }

  #[instrument(skip_all)]
  async fn get_group_mapping_by_external_id(&self, external_id: &str) -> Result<Option<ScimGroupMapping>, ScimError> {
    let row = sqlx::query(
      "SELECT id, external_id, organization_unit_id, created_at, updated_at FROM scim_group_mappings WHERE external_id = $1",
    )
    .bind(external_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(row.map(|r| ScimGroupMapping {
      id: r.get("id"),
      external_id: r.get("external_id"),
      organization_unit_id: r.get("organization_unit_id"),
      created_at: r.get("created_at"),
      updated_at: r.get("updated_at"),
    }))
  }

  #[instrument(skip_all)]
  async fn get_group_mapping_by_unit_id(
    &self,
    unit_id: OrganizationUnitId,
  ) -> Result<Option<ScimGroupMapping>, ScimError> {
    let row = sqlx::query(
      "SELECT id, external_id, organization_unit_id, created_at, updated_at FROM scim_group_mappings WHERE organization_unit_id = $1",
    )
    .bind(unit_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(row.map(|r| ScimGroupMapping {
      id: r.get("id"),
      external_id: r.get("external_id"),
      organization_unit_id: r.get("organization_unit_id"),
      created_at: r.get("created_at"),
      updated_at: r.get("updated_at"),
    }))
  }

  #[instrument(skip_all)]
  async fn upsert_group_mapping(
    &self,
    unit_id: OrganizationUnitId,
    external_id: Option<&str>,
  ) -> Result<ScimGroupMapping, ScimError> {
    let row = sqlx::query(
      r#"
      INSERT INTO scim_group_mappings (organization_unit_id, external_id)
      VALUES ($1, $2)
      ON CONFLICT (organization_unit_id) DO UPDATE
        SET external_id = COALESCE(EXCLUDED.external_id, scim_group_mappings.external_id),
            updated_at = now()
      RETURNING id, external_id, organization_unit_id, created_at, updated_at
      "#,
    )
    .bind(unit_id)
    .bind(external_id)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(ScimGroupMapping {
      id: row.get("id"),
      external_id: row.get("external_id"),
      organization_unit_id: row.get("organization_unit_id"),
      created_at: row.get("created_at"),
      updated_at: row.get("updated_at"),
    })
  }

  #[instrument(skip_all)]
  async fn delete_group_mapping_by_unit_id(&self, unit_id: OrganizationUnitId) -> Result<(), ScimError> {
    sqlx::query("DELETE FROM scim_group_mappings WHERE organization_unit_id = $1")
      .bind(unit_id)
      .execute(&self.pool)
      .await
      .map_err(Self::map_db_err)?;
    Ok(())
  }

  #[instrument(skip_all)]
  async fn list_group_mappings_by_unit_ids(
    &self,
    unit_ids: &[OrganizationUnitId],
  ) -> Result<Vec<ScimGroupMapping>, ScimError> {
    if unit_ids.is_empty() {
      return Ok(Vec::new());
    }
    let rows = sqlx::query(
      "SELECT id, external_id, organization_unit_id, created_at, updated_at FROM scim_group_mappings WHERE organization_unit_id = ANY($1)",
    )
    .bind(unit_ids)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(
      rows
        .into_iter()
        .map(|r| ScimGroupMapping {
          id: r.get("id"),
          external_id: r.get("external_id"),
          organization_unit_id: r.get("organization_unit_id"),
          created_at: r.get("created_at"),
          updated_at: r.get("updated_at"),
        })
        .collect(),
    )
  }
}
