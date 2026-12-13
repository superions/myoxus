// SPDX-License-Identifier: AGPL-3.0-or-later
//! Encrypted credential stewardship, dependent locking, and SSH host-key
//! persistence for [`SqlxGitSyncStore`].

use sqlx::{PgConnection, Row};
use tracing::{debug, instrument, trace};
use uuid::Uuid;

use myoxus_domain::git_sync::{AuthMethod, GitCredentialRef};

use super::super::ssh_host_keys::{GitSyncSshHostKey, ObservedSshHostKey};
use super::SqlxGitSyncStore;
use super::types::{GitSyncResult, GitSyncStoreError, parse_auth_method};

/// Lock the selected profile and every consumer of its active credential in
/// stable order before a replacement takes any profile-row lock. A concurrent
/// pointer change invalidates this inventory and must be retried by the caller.
pub(super) async fn lock_credential_dependents(tx: &mut PgConnection, profile_id: Uuid) -> Result<bool, sqlx::Error> {
  let original: Option<Uuid> = sqlx::query_scalar("SELECT credential_id FROM git_sync_profiles WHERE id = $1")
    .bind(profile_id)
    .fetch_optional(&mut *tx)
    .await?
    .flatten();
  sqlx::query(
    "SELECT id FROM git_sync_profiles
     WHERE id = $1 OR credential_id = $2
       OR credential_id IN (SELECT id FROM git_sync_credentials WHERE profile_id = $1)
       OR id = (SELECT profile_id FROM git_sync_credentials WHERE id = $2)
     ORDER BY id FOR UPDATE",
  )
  .bind(profile_id)
  .bind(original)
  .fetch_all(&mut *tx)
  .await?;
  let locked: Option<Uuid> = sqlx::query_scalar("SELECT credential_id FROM git_sync_profiles WHERE id = $1")
    .bind(profile_id)
    .fetch_optional(&mut *tx)
    .await?
    .flatten();
  if original != locked {
    return Ok(false);
  }
  // Metadata completion has no normal run marker. Its repository session guard
  // still excludes credential replacement/rotation during actual native I/O.
  let scopes = sqlx::query(
    "SELECT DISTINCT repo_url,branch FROM git_sync_profiles WHERE id=$1 OR credential_id=$2 ORDER BY repo_url,branch",
  )
  .bind(profile_id)
  .bind(locked)
  .fetch_all(&mut *tx)
  .await?;
  for scope in scopes {
    let scope = myoxus_application::git_sync::GitSyncRepositoryScope::new(scope.get("repo_url"), scope.get("branch"))
      .map_err(|_| sqlx::Error::Protocol("invalid Git-Sync repository coordination scope".into()))?;
    let owned: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtextextended($1::text,0))")
      .bind(scope.advisory_key())
      .fetch_one(&mut *tx)
      .await?;
    if !owned {
      return Ok(false);
    }
  }
  Ok(true)
}

/// Move credential stewardship before deleting profiles (including a Workspace
/// cascade). The caller holds the deletion transaction; no secret bytes leave SQL.
/// Lock all affected profiles in UUID order before changing either FK owner.
pub(crate) async fn rehome_credentials_before_profile_deletion(
  tx: &mut PgConnection,
  profile_ids: &[Uuid],
) -> Result<(), sqlx::Error> {
  if profile_ids.is_empty() {
    return Ok(());
  }
  let owned = sqlx::query("SELECT id, profile_id FROM git_sync_credentials WHERE profile_id = ANY($1) ORDER BY id")
    .bind(profile_ids)
    .fetch_all(&mut *tx)
    .await?;
  let credential_ids: Vec<Uuid> = owned.iter().map(|row| row.get("id")).collect();
  let profiles = sqlx::query(
    "SELECT id, credential_id FROM git_sync_profiles
     WHERE id = ANY($1) OR credential_id = ANY($2)
     ORDER BY id FOR UPDATE",
  )
  .bind(profile_ids)
  .bind(&credential_ids)
  .fetch_all(&mut *tx)
  .await?;
  for row in owned {
    let credential_id: Uuid = row.get("id");
    let old_owner: Uuid = row.get("profile_id");
    let next_owner = profiles
      .iter()
      .filter(|profile| {
        let id: Uuid = profile.get("id");
        !profile_ids.contains(&id) && profile.get::<Option<Uuid>, _>("credential_id") == Some(credential_id)
      })
      .map(|profile| profile.get::<Uuid, _>("id"))
      .min();
    if let Some(next_owner) = next_owner {
      let rotation_belongs_to_credential = profiles.iter().any(|profile| {
        profile.get::<Uuid, _>("id") == old_owner
          && profile.get::<Option<Uuid>, _>("credential_id") == Some(credential_id)
      });
      if rotation_belongs_to_credential {
        // An admitted renewal must be reconciled before its steward can move.
        let rotating: bool = sqlx::query_scalar(
          "SELECT EXISTS(SELECT 1 FROM git_token_rotation WHERE profile_id = $1 AND state = 'Rotating')",
        )
        .bind(old_owner)
        .fetch_one(&mut *tx)
        .await?;
        if rotating {
          return Err(sqlx::Error::Protocol(
            "Git-Sync credential rotation is in progress".into(),
          ));
        }
        sqlx::query("UPDATE git_token_rotation SET profile_id = $2, updated_at = now() WHERE profile_id = $1")
          .bind(old_owner)
          .bind(next_owner)
          .execute(&mut *tx)
          .await?;
      }
      sqlx::query("UPDATE git_sync_credentials SET profile_id = $2 WHERE id = $1 AND profile_id = $3")
        .bind(credential_id)
        .bind(next_owner)
        .bind(old_owner)
        .execute(&mut *tx)
        .await?;
    }
  }
  Ok(())
}

impl SqlxGitSyncStore {
  pub async fn credential_rotation_in_progress(&self, credential_id: Uuid) -> GitSyncResult<bool> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM git_sync_credentials c JOIN git_token_rotation r ON r.profile_id=c.profile_id WHERE c.id=$1 AND r.state='Rotating')")
      .bind(credential_id).fetch_one(&self.pool).await.map_err(Self::map_db_err)
  }

  /// Store encrypted credential material and return the reference.
  #[instrument(skip_all, fields(profile_id = %profile_id, auth_method = ?auth_method))]
  pub async fn create_credential(
    &self,
    profile_id: Uuid,
    auth_method: AuthMethod,
    label: &str,
    encrypted_data: &[u8],
  ) -> GitSyncResult<GitCredentialRef> {
    self
      .create_credential_with_expiry(profile_id, auth_method, label, encrypted_data, None)
      .await
  }

  /// Store encrypted credential material with an optional expiry timestamp.
  #[instrument(skip_all, fields(profile_id = %profile_id, auth_method = ?auth_method))]
  pub async fn create_credential_with_expiry(
    &self,
    profile_id: Uuid,
    auth_method: AuthMethod,
    label: &str,
    encrypted_data: &[u8],
    expires_at: Option<chrono::DateTime<chrono::Utc>>,
  ) -> GitSyncResult<GitCredentialRef> {
    let row = sqlx::query(
      r#"
            INSERT INTO git_sync_credentials
                (profile_id, auth_method, label, encrypted_data, expires_at)
            VALUES ($1, $2, $3, $4, $5)
            RETURNING id, profile_id, auth_method, label, created_at, expires_at
            "#,
    )
    .bind(profile_id)
    .bind(auth_method.to_string())
    .bind(label)
    .bind(encrypted_data)
    .bind(expires_at)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    let cred = GitCredentialRef {
      id: row.get("id"),
      profile_id: row.get("profile_id"),
      auth_method: parse_auth_method(&row.get::<String, _>("auth_method"))?,
      label: row.get("label"),
      created_at: row.get("created_at"),
      expires_at: row.get("expires_at"),
    };
    debug!(credential_id = %cred.id, expires_at = ?cred.expires_at, "credential created");
    Ok(cred)
  }

  /// Fetch a credential reference (without the encrypted data).
  #[instrument(skip(self))]
  pub async fn get_credential(&self, credential_id: Uuid) -> GitSyncResult<GitCredentialRef> {
    let row = sqlx::query(
      r#"
            SELECT id, profile_id, auth_method, label, created_at, expires_at
            FROM git_sync_credentials
            WHERE id = $1
            "#,
    )
    .bind(credential_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?
    .ok_or(GitSyncStoreError::NotFound)?;

    let cred = GitCredentialRef {
      id: row.get("id"),
      profile_id: row.get("profile_id"),
      auth_method: parse_auth_method(&row.get::<String, _>("auth_method"))?,
      label: row.get("label"),
      created_at: row.get("created_at"),
      expires_at: row.get("expires_at"),
    };
    trace!(credential_id = %cred.id, "credential fetched");
    Ok(cred)
  }

  /// Fetch the raw encrypted credential data for decryption.
  #[instrument(skip_all, fields(credential_id = %credential_id))]
  pub async fn get_credential_encrypted_data(&self, credential_id: Uuid) -> GitSyncResult<Vec<u8>> {
    let row = sqlx::query("SELECT encrypted_data FROM git_sync_credentials WHERE id = $1")
      .bind(credential_id)
      .fetch_optional(&self.pool)
      .await
      .map_err(Self::map_db_err)?
      .ok_or(GitSyncStoreError::NotFound)?;

    let data: Vec<u8> = row.get("encrypted_data");
    trace!(data_len = data.len(), "encrypted credential data fetched");
    Ok(data)
  }

  /// Delete a credential.
  #[instrument(skip(self))]
  pub async fn delete_credential(&self, credential_id: Uuid) -> GitSyncResult<()> {
    let result = sqlx::query("DELETE FROM git_sync_credentials WHERE id = $1")
      .bind(credential_id)
      .execute(&self.pool)
      .await
      .map_err(Self::map_db_err)?;

    if result.rows_affected() == 0 {
      return Err(GitSyncStoreError::NotFound);
    }
    debug!("credential deleted");
    Ok(())
  }

  /// Load enabled SSH host-key pins for one endpoint.
  #[instrument(skip(self), fields(host = %host, port = port))]
  pub async fn list_enabled_ssh_host_keys_for_endpoint(
    &self,
    host: &str,
    port: i32,
  ) -> GitSyncResult<Vec<GitSyncSshHostKey>> {
    let rows = sqlx::query(
      r#"
      SELECT host, port, key_type, fingerprint_sha256, first_seen_at, last_seen_at,
             source, created_by, enabled
      FROM git_sync_ssh_host_keys
      WHERE host = $1 AND port = $2 AND enabled = TRUE
      ORDER BY key_type
      "#,
    )
    .bind(host)
    .bind(port)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    Ok(rows.into_iter().map(Self::map_ssh_host_key_row).collect())
  }

  #[instrument(skip(self))]
  pub async fn list_ssh_host_keys(&self) -> GitSyncResult<Vec<GitSyncSshHostKey>> {
    let rows = sqlx::query(
      r#"
      SELECT host, port, key_type, fingerprint_sha256, first_seen_at, last_seen_at,
             source, created_by, enabled
      FROM git_sync_ssh_host_keys
      ORDER BY host, port, key_type
      "#,
    )
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(rows.into_iter().map(Self::map_ssh_host_key_row).collect())
  }

  /// Persist a newly accepted SSH host key or refresh the last-seen timestamp.
  ///
  /// The upsert intentionally refuses to overwrite an existing fingerprint.
  /// Fingerprint changes must be handled by an explicit disable/delete and a
  /// new first-contact, otherwise `accept_new` would silently become
  /// accept-changed.
  #[instrument(skip(self, key), fields(host = %key.host, port = key.port, key_type = %key.key_type))]
  pub async fn record_ssh_host_key_seen(&self, key: &ObservedSshHostKey) -> GitSyncResult<()> {
    let result = sqlx::query(
      r#"
      INSERT INTO git_sync_ssh_host_keys
        (host, port, key_type, fingerprint_sha256, source, created_by, enabled)
      VALUES ($1, $2, $3, $4, $5, $6, TRUE)
      ON CONFLICT (host, port, key_type)
      DO UPDATE SET last_seen_at = now()
      WHERE git_sync_ssh_host_keys.fingerprint_sha256 = EXCLUDED.fingerprint_sha256
        AND git_sync_ssh_host_keys.enabled = TRUE
      "#,
    )
    .bind(&key.host)
    .bind(key.port)
    .bind(&key.key_type)
    .bind(&key.fingerprint_sha256)
    .bind(&key.source)
    .bind(key.created_by)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    if result.rows_affected() == 0 {
      return Err(GitSyncStoreError::SshHostKeyConflict(format!(
        "fingerprint mismatch or disabled pin for {}:{} {}",
        key.host, key.port, key.key_type
      )));
    }
    Ok(())
  }

  #[instrument(skip(self), fields(host = %host, port = port, key_type = %key_type))]
  pub async fn disable_ssh_host_key(&self, host: &str, port: i32, key_type: &str) -> GitSyncResult<bool> {
    let result = sqlx::query(
      r#"
      UPDATE git_sync_ssh_host_keys
      SET enabled = FALSE, last_seen_at = now()
      WHERE host = $1 AND port = $2 AND key_type = $3 AND enabled = TRUE
      "#,
    )
    .bind(host)
    .bind(port)
    .bind(key_type)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(result.rows_affected() > 0)
  }

  #[instrument(skip(self), fields(host = %host, port = port, key_type = %key_type))]
  pub async fn delete_ssh_host_key(&self, host: &str, port: i32, key_type: &str) -> GitSyncResult<bool> {
    let result = sqlx::query(
      r#"
      DELETE FROM git_sync_ssh_host_keys
      WHERE host = $1 AND port = $2 AND key_type = $3
      "#,
    )
    .bind(host)
    .bind(port)
    .bind(key_type)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(result.rows_affected() > 0)
  }
}
