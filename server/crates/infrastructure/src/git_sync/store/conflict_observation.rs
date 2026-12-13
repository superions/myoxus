// SPDX-License-Identifier: AGPL-3.0-or-later
//! One insert/reuse rule for normal finalization and direct observations.

use sqlx::Row;
use uuid::Uuid;

use myoxus_domain::git_sync::{ConflictResolution, GitSyncConflict, GitSyncFileConflict};

use super::SqlxGitSyncStore;
use super::types::{GitSyncResult, GitSyncStoreError};

use sqlx::{Postgres, Transaction};

async fn lock_profile(tx: &mut Transaction<'_, Postgres>, id: Uuid) -> GitSyncResult<()> {
  sqlx::query_scalar::<_, Uuid>("SELECT id FROM git_sync_profiles WHERE id=$1 FOR UPDATE")
    .bind(id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(SqlxGitSyncStore::map_db_err)?
    .ok_or(GitSyncStoreError::NotFound)?;
  Ok(())
}

pub(super) async fn document(
  tx: &mut Transaction<'_, Postgres>,
  conflict: &GitSyncConflict,
) -> GitSyncResult<(GitSyncConflict, bool)> {
  // The profile row also serializes the empty-identity case. A unique index
  // alone cannot serialize the compare/dismiss/insert sequence for absent rows.
  lock_profile(tx, conflict.profile_id).await?;
  let mut insert_id = conflict.id;
  if conflict.resolution == ConflictResolution::Open {
    let existing = sqlx::query(
      "SELECT c.*,
              COALESCE((SELECT b.source_format FROM git_sync_document_bindings b WHERE b.id = c.binding_id), 'markdown') AS source_format,
              ROW(c.binding_id,c.repo_path,c.conflict_type,c.base_content,c.myoxus_content,c.git_content,
                  c.myoxus_repo_path,c.git_repo_path,c.baseline_repo_path,c.myoxus_hash,c.git_hash)
              IS NOT DISTINCT FROM
              ROW($3::uuid,$4::text,$5::text,$6::text,$7::text,$8::text,$9::text,$10::text,$11::text,$12::text,$13::text) AS identical
       FROM git_sync_conflicts c
       WHERE c.profile_id=$1 AND c.doc_id=$2 AND c.resolution='Open'
       FOR UPDATE OF c",
    )
    .bind(conflict.profile_id)
    .bind(conflict.doc_id)
    .bind(conflict.binding_id)
    .bind(&conflict.repo_path)
    .bind(conflict.conflict_type.to_string())
    .bind(&conflict.base_content)
    .bind(&conflict.myoxus_content)
    .bind(&conflict.git_content)
    .bind(&conflict.myoxus_repo_path)
    .bind(&conflict.git_repo_path)
    .bind(&conflict.baseline_repo_path)
    .bind(&conflict.myoxus_hash)
    .bind(&conflict.git_hash)
    .fetch_optional(&mut **tx)
    .await
    .map_err(SqlxGitSyncStore::map_db_err)?;
    if let Some(row) = existing {
      if row.get::<bool, _>("identical") {
        return Ok((SqlxGitSyncStore::map_conflict_row(row)?, false));
      }
      insert_id = Uuid::new_v4();
      sqlx::query("UPDATE git_sync_conflicts SET resolution='Dismissed',resolved_at=now(),resolved_by=NULL WHERE id=$1 AND resolution='Open'")
        .bind(row.get::<Uuid,_>("id")).execute(&mut **tx).await.map_err(SqlxGitSyncStore::map_db_err)?;
    }
  }
  let row = sqlx::query(
    "INSERT INTO git_sync_conflicts
     (id,profile_id,binding_id,doc_id,repo_path,conflict_type,resolution,
      base_content,myoxus_content,git_content,
      myoxus_repo_path,git_repo_path,baseline_repo_path,myoxus_hash,git_hash)
     VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)
     RETURNING *,
               COALESCE((SELECT b.source_format FROM git_sync_document_bindings b WHERE b.id = git_sync_conflicts.binding_id), 'markdown') AS source_format",
  )
  .bind(insert_id)
  .bind(conflict.profile_id)
  .bind(conflict.binding_id)
  .bind(conflict.doc_id)
  .bind(&conflict.repo_path)
  .bind(conflict.conflict_type.to_string())
  .bind(conflict.resolution.to_string())
  .bind(&conflict.base_content)
  .bind(&conflict.myoxus_content)
  .bind(&conflict.git_content)
  .bind(&conflict.myoxus_repo_path)
  .bind(&conflict.git_repo_path)
  .bind(&conflict.baseline_repo_path)
  .bind(&conflict.myoxus_hash)
  .bind(&conflict.git_hash)
  .fetch_one(&mut **tx)
  .await
  .map_err(SqlxGitSyncStore::map_db_err)?;
  Ok((SqlxGitSyncStore::map_conflict_row(row)?, true))
}

pub(super) async fn file(
  tx: &mut Transaction<'_, Postgres>,
  conflict: &GitSyncFileConflict,
) -> GitSyncResult<(GitSyncFileConflict, bool)> {
  lock_profile(tx, conflict.profile_id).await?;
  let mut insert_id = conflict.id;
  if conflict.resolution == ConflictResolution::Open {
    // run_id is provenance, not input: recurring observations in later runs
    // keep the original decision and its still-live provenance reference.
    let existing = sqlx::query(
      "SELECT *,ROW(binding_id,blob_key,conflict_type,git_hash,myoxus_hash,baseline_hash)
      IS NOT DISTINCT FROM ROW($3::uuid,$4::text,$5::text,$6::text,$7::text,$8::text) AS identical
      FROM git_sync_file_conflicts WHERE profile_id=$1 AND repo_path=$2 AND resolution='Open' FOR UPDATE",
    )
    .bind(conflict.profile_id)
    .bind(&conflict.repo_path)
    .bind(conflict.binding_id)
    .bind(&conflict.blob_key)
    .bind(conflict.conflict_type.to_string())
    .bind(&conflict.git_hash)
    .bind(&conflict.myoxus_hash)
    .bind(&conflict.baseline_hash)
    .fetch_optional(&mut **tx)
    .await
    .map_err(SqlxGitSyncStore::map_db_err)?;
    if let Some(row) = existing {
      if row.get::<bool, _>("identical") {
        return Ok((SqlxGitSyncStore::map_file_conflict_row(row)?, false));
      }
      insert_id = Uuid::new_v4();
      sqlx::query("UPDATE git_sync_file_conflicts SET resolution='Dismissed',resolved_at=now(),resolved_by=NULL WHERE id=$1 AND resolution='Open'")
        .bind(row.get::<Uuid,_>("id")).execute(&mut **tx).await.map_err(SqlxGitSyncStore::map_db_err)?;
    }
  }
  let row = sqlx::query(
    "INSERT INTO git_sync_file_conflicts
    (id,profile_id,run_id,repo_path,conflict_type,resolution,git_hash,myoxus_hash,baseline_hash,binding_id,blob_key)
    VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11) RETURNING *",
  )
  .bind(insert_id)
  .bind(conflict.profile_id)
  .bind(conflict.run_id)
  .bind(&conflict.repo_path)
  .bind(conflict.conflict_type.to_string())
  .bind(conflict.resolution.to_string())
  .bind(&conflict.git_hash)
  .bind(&conflict.myoxus_hash)
  .bind(&conflict.baseline_hash)
  .bind(conflict.binding_id)
  .bind(&conflict.blob_key)
  .fetch_one(&mut **tx)
  .await
  .map_err(SqlxGitSyncStore::map_db_err)?;
  Ok((SqlxGitSyncStore::map_file_conflict_row(row)?, true))
}
