// SPDX-License-Identifier: AGPL-3.0-or-later
//! Profile, scope, binding, baseline, credential, and SSH host-key persistence.

use sqlx::{PgConnection, Row};
use tracing::{debug, instrument, trace};
use uuid::Uuid;

use myoxus_application::git_sync::export::GitSyncWriterScope;
use myoxus_domain::git_sync::{
  AuthMethod, GitCredentialRef, GitSyncBaseline, GitSyncBinding, GitSyncFileBaseline, GitSyncFileBinding,
  GitSyncProfile, GitSyncScopeExclusion, RepoPath,
};

use super::super::ssh_host_keys::{GitSyncSshHostKey, ObservedSshHostKey};
use super::SqlxGitSyncStore;
use super::types::{
  GitSyncDocumentProjection, GitSyncProfileCleanupState, GitSyncResult, GitSyncStoreError, PROFILE_SELECT,
  parse_auth_method,
};

/// A grandchild has permission to run only when every intermediate configured
/// profile still owns the next exact subtree. A missing intermediate leaves
/// its source fence intact but cannot grant an unproven new writer access.
fn has_delegation_chain(
  ancestor: &GitSyncProfile,
  descendant: &GitSyncProfile,
  peers: &[(GitSyncProfile, GitSyncWriterScope)],
) -> GitSyncResult<bool> {
  let mut pending = vec![ancestor.id];
  let mut visited = std::collections::HashSet::new();
  while let Some(parent_id) = pending.pop() {
    if !visited.insert(parent_id) {
      continue;
    }
    let Some((parent, scope)) = peers.iter().find(|(profile, _)| profile.id == parent_id) else {
      continue;
    };
    for (candidate, _) in peers {
      if scope
        .delegates_to(parent, candidate)
        .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?
      {
        if candidate.id == descendant.id {
          return Ok(true);
        }
        pending.push(candidate.id);
      }
    }
  }
  Ok(false)
}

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
  /// Return every persisted profile id for conservative local mirror cleanup.
  /// Scheduler enablement is intentionally unrelated to filesystem ownership.
  pub async fn list_profile_ids(&self) -> GitSyncResult<Vec<Uuid>> {
    sqlx::query_scalar("SELECT id FROM git_sync_profiles")
      .fetch_all(&self.pool)
      .await
      .map_err(Self::map_db_err)
  }

  /// Recheck durable profile ownership and unfinished run state while cleanup
  /// already holds the profile's distributed and physical guards.
  pub async fn profile_cleanup_state(&self, profile_id: Uuid) -> GitSyncResult<GitSyncProfileCleanupState> {
    let row = sqlx::query(
      "SELECT
         EXISTS(SELECT 1 FROM git_sync_profiles WHERE id = $1) AS profile_exists,
         EXISTS(
           SELECT 1 FROM git_sync_runs
           WHERE profile_id = $1 AND status IN ('Pending', 'Running')
         ) AS unfinished_run",
    )
    .bind(profile_id)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(GitSyncProfileCleanupState {
      exists: row.get("profile_exists"),
      has_unfinished_run: row.get("unfinished_run"),
    })
  }

  /// Load active document metadata and the uncompacted-update watermark used
  /// by Git-Sync reconciliation.
  pub async fn list_document_projections(&self, workspace_id: Uuid) -> GitSyncResult<Vec<GitSyncDocumentProjection>> {
    let rows = sqlx::query(
      "SELECT d.id, d.title, d.external_id,
              GREATEST(
                d.updated_at,
                COALESCE(s.updated_at, d.updated_at),
                COALESCE(u.updated_at, d.updated_at)
              ) AS effective_updated_at
       FROM docs d
       LEFT JOIN doc_snapshots s ON s.doc_id = d.id
       LEFT JOIN (
         SELECT doc_id, MAX(server_timestamp) AS updated_at
         FROM doc_updates
         GROUP BY doc_id
       ) u ON u.doc_id = d.id
       WHERE d.workspace_id = $1
         AND d.deleted_at IS NULL
         AND d.is_workspace_root = false
         AND d.blocked = false
       ORDER BY d.created_at ASC",
    )
    .bind(workspace_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(
      rows
        .into_iter()
        .map(|row| GitSyncDocumentProjection {
          id: row.get("id"),
          title: row.get("title"),
          external_id: row.get("external_id"),
          effective_updated_at: row.get("effective_updated_at"),
        })
        .collect(),
    )
  }

  /// Return every `docs.id` belonging to `workspace_id` across all `doc_kind`,
  /// `deleted_at`, and `blocked` states so R2 planner checks never confuse an
  /// existing non-exported document with a missing one.
  pub async fn list_all_workspace_doc_ids(&self, workspace_id: Uuid) -> GitSyncResult<std::collections::HashSet<Uuid>> {
    let ids = sqlx::query_scalar::<_, Uuid>("SELECT id FROM docs WHERE workspace_id = $1")
      .bind(workspace_id)
      .fetch_all(&self.pool)
      .await
      .map_err(Self::map_db_err)?;
    Ok(ids.into_iter().collect())
  }

  /// Return document ids deleted at or after the supplied reconciliation
  /// watermark. Database failures are surfaced instead of silently dropping
  /// delete propagation.
  pub async fn list_deleted_document_ids_since(
    &self,
    workspace_id: Uuid,
    cutoff: chrono::DateTime<chrono::Utc>,
  ) -> GitSyncResult<Vec<Uuid>> {
    sqlx::query_scalar(
      "SELECT id FROM docs
       WHERE workspace_id = $1
         AND deleted_at IS NOT NULL
         AND deleted_at >= $2
         AND is_workspace_root = false",
    )
    .bind(workspace_id)
    .bind(cutoff)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)
  }

  /// Atomically replace the current document snapshot selected by Git conflict
  /// resolution while preserving workspace ownership and editor attribution.
  pub async fn apply_resolved_document_snapshot(
    &self,
    workspace_id: Uuid,
    doc_id: Uuid,
    title: &str,
    actor_id: Uuid,
    payload: &[u8],
  ) -> GitSyncResult<()> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    crate::document_metadata::reject_guide_content_write(&mut tx, doc_id)
      .await
      .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
    let updated = sqlx::query(
      "UPDATE docs
       SET title = $3, updated_by = $4, updated_at = now(), deleted_at = NULL
       WHERE id = $1 AND workspace_id = $2",
    )
    .bind(doc_id)
    .bind(workspace_id)
    .bind(title)
    .bind(actor_id)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if updated.rows_affected() == 0 {
      return Err(GitSyncStoreError::NotFound);
    }
    sqlx::query(
      "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at)
       VALUES ($1, $2, $3, 1, now())
       ON CONFLICT (doc_id) DO UPDATE SET
         workspace_id = EXCLUDED.workspace_id,
         payload = EXCLUDED.payload,
         last_sequence = EXCLUDED.last_sequence,
         updated_at = now()",
    )
    .bind(doc_id)
    .bind(workspace_id)
    .bind(payload)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    tx.commit().await.map_err(Self::map_db_err)
  }

  /// Check the concrete active-workspace membership required before a Git-Sync
  /// run may mutate document state.
  pub async fn owner_has_active_workspace_access(&self, owner_id: Uuid, workspace_id: Uuid) -> GitSyncResult<bool> {
    sqlx::query_scalar(
      "SELECT EXISTS(
         SELECT 1
           FROM workspace_effective_roles membership
           JOIN workspaces workspace ON workspace.id = membership.workspace_id
            AND workspace.lifecycle_state = 'active'
            AND workspace.deleted_at IS NULL
          WHERE membership.user_id = $1
            AND membership.workspace_id = $2
       )",
    )
    .bind(owner_id)
    .bind(workspace_id)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::map_db_err)
  }

  // ── Profile Operations ───────────────────────────────────────────────

  pub async fn credential_rotation_in_progress(&self, credential_id: Uuid) -> GitSyncResult<bool> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM git_sync_credentials c JOIN git_token_rotation r ON r.profile_id=c.profile_id WHERE c.id=$1 AND r.state='Rotating')")
      .bind(credential_id).fetch_one(&self.pool).await.map_err(Self::map_db_err)
  }

  pub async fn verified_extract_capture(
    &self,
    profile: &GitSyncProfile,
  ) -> GitSyncResult<Option<myoxus_application::workspace_content_operation::WorkspaceContentGitSyncCapture>> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Capture {
      updated_at: chrono::DateTime<chrono::Utc>,
      scope_revision: i64,
      capture: myoxus_application::workspace_content_operation::WorkspaceContentGitSyncCapture,
    }
    let value: Option<serde_json::Value> =
      sqlx::query_scalar("SELECT extract_verified_capture FROM git_sync_profiles WHERE id=$1")
        .bind(profile.id)
        .fetch_one(&self.pool)
        .await
        .map_err(Self::map_db_err)?;
    let Some(value) = value else {
      return Ok(None);
    };
    let mut capture: Capture = serde_json::from_value(value)
      .map_err(|_| GitSyncStoreError::Validation("invalid verified Extract inventory".into()))?;
    capture.capture.remote_verified = false;
    Ok(
      (capture.updated_at == profile.updated_at && capture.scope_revision == profile.scope_revision)
        .then_some(capture.capture),
    )
  }

  pub async fn save_verified_extract_capture(
    &self,
    profile: &GitSyncProfile,
    capture: &myoxus_application::workspace_content_operation::WorkspaceContentGitSyncCapture,
  ) -> GitSyncResult<()> {
    sqlx::query(
      "UPDATE git_sync_profiles SET extract_verified_capture=$2 WHERE id=$1 AND updated_at=$3 AND scope_revision=$4",
    )
    .bind(profile.id)
    .bind(serde_json::json!({"updatedAt":profile.updated_at,"scopeRevision":profile.scope_revision,"capture":capture}))
    .bind(profile.updated_at)
    .bind(profile.scope_revision)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(())
  }

  /// Serialize scope admission for every profile mutation on a configured
  /// remote/branch. A surviving, disabled profile still reserves its paths.
  pub(super) async fn admit_profile_scope(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    profile: &GitSyncProfile,
  ) -> GitSyncResult<()> {
    let export = &profile.manifest_path;
    if export != myoxus_application::git_sync::export::GIT_SYNC_MANIFEST_PATH
      && !myoxus_application::git_sync::export::extracted_manifest_path(&profile.root_path)
        .is_ok_and(|path| path == *export)
    {
      return Err(GitSyncStoreError::Validation(
        "Git-Sync profile has an invalid manifest address".into(),
      ));
    }
    myoxus_application::git_sync::export::profile_scope_conflict(
      &profile.root_path,
      export,
      &profile.root_path,
      export,
    )
    .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 4))")
      .bind(format!("{}\n{}", profile.repo_url, profile.branch))
      .execute(&mut **tx)
      .await
      .map_err(Self::map_db_err)?;
    let guarded_scope = sqlx::query_scalar::<_, bool>(
      "SELECT EXISTS(
         SELECT 1 FROM git_sync_profiles p
         JOIN git_sync_scope_exclusions e ON e.profile_id = p.id
         WHERE p.id = $1 AND (p.repo_url <> $2 OR p.branch <> $3 OR p.root_path <> $4)
       )",
    )
    .bind(profile.id)
    .bind(&profile.repo_url)
    .bind(&profile.branch)
    .bind(&profile.root_path)
    .fetch_one(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    if guarded_scope {
      return Err(GitSyncStoreError::Validation(
        "Git-Sync profile with delegated paths cannot change its repository scope".into(),
      ));
    }
    let shared_scope_change: bool = sqlx::query_scalar(
      "SELECT EXISTS(
        SELECT 1 FROM git_sync_profiles p
        WHERE p.id = $1 AND (p.repo_url <> $2 OR p.branch <> $3)
          AND (EXISTS(SELECT 1 FROM git_sync_profiles dependent
                      WHERE dependent.credential_id = p.credential_id AND dependent.id <> p.id)
               OR EXISTS(SELECT 1 FROM git_sync_credentials c
                         WHERE c.id = p.credential_id AND c.profile_id <> p.id))
      )",
    )
    .bind(profile.id)
    .bind(&profile.repo_url)
    .bind(&profile.branch)
    .fetch_one(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    if shared_scope_change {
      return Err(GitSyncStoreError::Validation(
        "shared credential cannot change repository scope".into(),
      ));
    }
    let others = sqlx::query(
      "SELECT id, root_path, manifest_path FROM git_sync_profiles
       WHERE repo_url = $1 AND branch = $2 AND id <> $3",
    )
    .bind(&profile.repo_url)
    .bind(&profile.branch)
    .bind(profile.id)
    .fetch_all(&mut **tx)
    .await
    .map_err(Self::map_db_err)?;
    for other in others {
      if myoxus_application::git_sync::export::profile_scope_conflict(
        &profile.root_path,
        export,
        &other.get::<String, _>("root_path"),
        &other.get::<String, _>("manifest_path"),
      )
      .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?
      {
        return Err(GitSyncStoreError::Validation(format!(
          "Git-Sync scope conflicts with configured profile {}",
          other.get::<Uuid, _>("id")
        )));
      }
    }
    Ok(())
  }

  /// Refuse competing writers on the same branch, including disabled profiles.
  /// A nested root is safe only through explicit parent-to-child fences;
  /// detached fences keep the source runnable but cannot admit a new child.
  pub async fn assert_profile_scope_unambiguous(&self, profile: &GitSyncProfile) -> GitSyncResult<()> {
    // Direct CLI bootstrap/reconciliation have no normal run admission. They
    // must honor the target pause too, while the parent continues scoped sync.
    let pending: bool = sqlx::query_scalar(
      "SELECT EXISTS(SELECT 1 FROM workspace_content_extract_targets
      WHERE target_workspace_id = $1 AND git_sync_pending)",
    )
    .bind(profile.workspace_id)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    if pending {
      return Err(GitSyncStoreError::Validation("XWS_GIT_SYNC_HANDOFF_UNAVAILABLE".into()));
    }
    let valid_manifest = profile.manifest_path == myoxus_application::git_sync::export::GIT_SYNC_MANIFEST_PATH
      || myoxus_application::git_sync::export::extracted_manifest_path(&profile.root_path)
        .is_ok_and(|path| path == profile.manifest_path);
    if !valid_manifest {
      return Err(GitSyncStoreError::Validation(
        "Git-Sync profile has an invalid manifest address".into(),
      ));
    }
    myoxus_application::git_sync::export::profile_scope_conflict(
      &profile.root_path,
      &profile.manifest_path,
      &profile.root_path,
      &profile.manifest_path,
    )
    .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
    let scope = self.writer_scope(profile).await?;
    let others = sqlx::query(
      "SELECT id FROM git_sync_profiles
       WHERE repo_url = $1 AND branch = $2 AND id <> $3",
    )
    .bind(&profile.repo_url)
    .bind(&profile.branch)
    .bind(profile.id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    let mut peers = vec![(profile.clone(), scope.clone())];
    for other in others {
      let other_id: Uuid = other.get("id");
      let other_profile = self.get_profile(other_id).await?;
      let other_scope = self.writer_scope(&other_profile).await?;
      peers.push((other_profile, other_scope));
    }
    for (other_profile, other_scope) in peers.iter().skip(1) {
      let conflict = scope
        .conflicts_with(profile, &other_profile, &other_scope)
        .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
      if !conflict {
        continue;
      }
      if !profile.manifest_path.eq_ignore_ascii_case(&other_profile.manifest_path)
        && (has_delegation_chain(profile, other_profile, &peers)?
          || has_delegation_chain(other_profile, profile, &peers)?)
      {
        continue;
      }
      return Err(GitSyncStoreError::Validation(format!(
        "Git-Sync scope conflicts with configured profile {}; this writer cannot mutate the branch until ownership is resolved",
        other_profile.id
      )));
    }
    Ok(())
  }

  /// Read persistent ownership fences, including detached destinations. A
  /// destination's removal never makes its source paths eligible for adoption.
  pub async fn scope_exclusions(&self, profile_id: Uuid) -> GitSyncResult<Vec<GitSyncScopeExclusion>> {
    let rows = sqlx::query(
      "SELECT id, profile_id, repo_path, is_directory, destination_profile_id,
              originating_operation_id, scope_revision
       FROM git_sync_scope_exclusions WHERE profile_id = $1 ORDER BY scope_revision",
    )
    .bind(profile_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    rows
      .into_iter()
      .map(|row| {
        Ok(GitSyncScopeExclusion {
          id: row.get("id"),
          profile_id: row.get("profile_id"),
          repo_path: RepoPath::new(row.get::<String, _>("repo_path"))
            .map_err(|reason| GitSyncStoreError::Validation(reason.into()))?,
          is_directory: row.get("is_directory"),
          destination_profile_id: row.get("destination_profile_id"),
          originating_operation_id: row.get("originating_operation_id"),
          scope_revision: row.get("scope_revision"),
        })
      })
      .collect()
  }

  /// Validate Extract's newly published scopes in the same transaction as its
  /// parent fence. Ordinary profile-create cannot admit an unfenced child.
  pub(crate) async fn validate_extract_scopes(
    tx: &mut PgConnection,
    repository: &str,
    branch: &str,
    profile_ids: &[Uuid],
  ) -> GitSyncResult<()> {
    use myoxus_application::git_sync::export::GitSyncWriterScope;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1::text, 4))")
      .bind(format!("{repository}\n{branch}"))
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    let profiles = sqlx::query(sqlx::AssertSqlSafe(format!(
      "{PROFILE_SELECT} WHERE p.repo_url=$1 AND p.branch=$2"
    )))
    .bind(repository)
    .bind(branch)
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let mut peers = Vec::new();
    for row in profiles {
      let profile = Self::map_profile_row(row)?;
      let exclusions = sqlx::query("SELECT * FROM git_sync_scope_exclusions WHERE profile_id = $1")
        .bind(profile.id)
        .fetch_all(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
      let exclusions = exclusions
        .into_iter()
        .map(|row| {
          Ok(GitSyncScopeExclusion {
            id: row.get("id"),
            profile_id: row.get("profile_id"),
            repo_path: RepoPath::new(row.get::<String, _>("repo_path"))
              .map_err(|reason| GitSyncStoreError::Validation(reason.into()))?,
            is_directory: row.get("is_directory"),
            destination_profile_id: row.get("destination_profile_id"),
            originating_operation_id: row.get("originating_operation_id"),
            scope_revision: row.get("scope_revision"),
          })
        })
        .collect::<GitSyncResult<Vec<_>>>()?;
      peers.push((profile, GitSyncWriterScope::new(exclusions)));
    }
    for (profile, scope) in peers.iter().filter(|(profile, _)| profile_ids.contains(&profile.id)) {
      for (other, other_scope) in peers.iter().filter(|(other, _)| other.id != profile.id) {
        if scope
          .conflicts_with(profile, other, other_scope)
          .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?
          && (profile.manifest_path.eq_ignore_ascii_case(&other.manifest_path)
            || !(has_delegation_chain(profile, other, &peers)? || has_delegation_chain(other, profile, &peers)?))
        {
          return Err(GitSyncStoreError::Validation(
            "Extract Git scope ownership changed; repeat preflight".into(),
          ));
        }
      }
    }
    Ok(())
  }

  /// Read fences against the profile revision held by the writer; a later
  /// Extract cannot be silently treated as an empty or stale inventory.
  pub async fn writer_scope(
    &self,
    profile: &GitSyncProfile,
  ) -> GitSyncResult<myoxus_application::git_sync::export::GitSyncWriterScope> {
    let exclusions = self.scope_exclusions(profile.id).await?;
    let revision: Option<i64> = sqlx::query_scalar("SELECT scope_revision FROM git_sync_profiles WHERE id = $1")
      .bind(profile.id)
      .fetch_optional(&self.pool)
      .await
      .map_err(Self::map_db_err)?;
    if revision != Some(profile.scope_revision)
      || exclusions
        .iter()
        .any(|fence| fence.scope_revision > profile.scope_revision)
    {
      return Err(GitSyncStoreError::Validation(
        "Git-Sync scope changed while reading exclusions; retry with a current profile".into(),
      ));
    }
    let scope = myoxus_application::git_sync::export::GitSyncWriterScope::new(exclusions);
    if scope
      .excludes(&profile.manifest_path)
      .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?
    {
      return Err(GitSyncStoreError::Validation(
        "Git-Sync profile manifest is inside its own excluded subtree".into(),
      ));
    }
    Ok(scope)
  }

  /// An Extract can move a document while leaving a stale source binding.
  /// Absence from the source document inventory must not turn that binding
  /// into a Git deletion; real deletion inside the source remains admissible.
  pub async fn assert_bound_documents_in_workspace(&self, profile: &GitSyncProfile) -> GitSyncResult<()> {
    let rows = sqlx::query(
      "SELECT binding.id AS binding_id,
              binding.doc_id,
              binding.workspace_id AS binding_workspace_id,
              document.workspace_id AS document_workspace_id
       FROM git_sync_document_bindings binding
       LEFT JOIN docs document ON document.id = binding.doc_id
       WHERE binding.profile_id = $1 AND NOT binding.tombstone
         AND (binding.workspace_id <> $2 OR (document.id IS NOT NULL AND document.workspace_id <> $2))
       ORDER BY binding.id ASC",
    )
    .bind(profile.id)
    .bind(profile.workspace_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    if !rows.is_empty() {
      let binding_ids = rows
        .iter()
        .map(|row| row.get::<Uuid, _>("binding_id"))
        .collect::<Vec<_>>();
      let doc_ids = rows.iter().map(|row| row.get::<Uuid, _>("doc_id")).collect::<Vec<_>>();
      let binding_workspace_ids = rows
        .iter()
        .map(|row| row.get::<Uuid, _>("binding_workspace_id"))
        .collect::<Vec<_>>();
      let document_workspace_ids = rows
        .iter()
        .map(|row| row.get::<Option<Uuid>, _>("document_workspace_id"))
        .collect::<Vec<_>>();
      tracing::warn!(
        profile_id = %profile.id,
        workspace_id = %profile.workspace_id,
        ?binding_ids,
        ?doc_ids,
        ?binding_workspace_ids,
        ?document_workspace_ids,
        "git_sync.scope_preflight.bound_document_workspace_mismatch"
      );
      return Err(GitSyncStoreError::Validation(
        "a bound document moved to another Workspace without a Git-Sync scope handoff".into(),
      ));
    }
    Ok(())
  }

  /// Blob ownership is Workspace-scoped even when a Git path stays the same.
  /// Reject a partial file handoff before an import or outbound delete can
  /// mistake another Workspace's bytes for missing source content.
  pub async fn assert_bound_files_in_workspace(&self, profile: &GitSyncProfile) -> GitSyncResult<()> {
    let rows = sqlx::query(
      "SELECT id AS binding_id, blob_key, workspace_id AS binding_workspace_id
       FROM git_sync_file_bindings
       WHERE profile_id = $1 AND NOT tombstoned AND workspace_id <> $2
       ORDER BY id ASC",
    )
    .bind(profile.id)
    .bind(profile.workspace_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    if !rows.is_empty() {
      let binding_ids = rows
        .iter()
        .map(|row| row.get::<Uuid, _>("binding_id"))
        .collect::<Vec<_>>();
      let blob_keys = rows
        .iter()
        .map(|row| row.get::<String, _>("blob_key"))
        .collect::<Vec<_>>();
      let binding_workspace_ids = rows
        .iter()
        .map(|row| row.get::<Uuid, _>("binding_workspace_id"))
        .collect::<Vec<_>>();
      tracing::warn!(
        profile_id = %profile.id,
        workspace_id = %profile.workspace_id,
        ?binding_ids,
        ?blob_keys,
        ?binding_workspace_ids,
        "git_sync.scope_preflight.bound_file_workspace_mismatch"
      );
      return Err(GitSyncStoreError::Validation(
        "a bound file moved to another Workspace without a Git-Sync scope handoff".into(),
      ));
    }
    Ok(())
  }

  /// Publish one scope fence only against the revision observed by Extract.
  /// The SQL transaction advances the profile and the fence together so a
  /// stale Undo cannot remove ownership created by later work.
  #[allow(clippy::too_many_arguments)]
  pub async fn add_scope_exclusion(
    &self,
    profile_id: Uuid,
    repo_path: &str,
    is_directory: bool,
    destination_profile_id: Option<Uuid>,
    originating_operation_id: Uuid,
    expected_scope_revision: i64,
  ) -> GitSyncResult<GitSyncScopeExclusion> {
    let path = RepoPath::new(repo_path).map_err(|reason| GitSyncStoreError::Validation(reason.into()))?;
    if destination_profile_id == Some(profile_id) {
      return Err(GitSyncStoreError::Validation(
        "a Git-Sync scope cannot delegate to itself".into(),
      ));
    }
    if path.as_str().ends_with('/')
      || path
        .as_str()
        .split('/')
        .any(|segment| segment.is_empty() || segment == ".")
    {
      return Err(GitSyncStoreError::Validation("scope path is not normalized".into()));
    }
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let (revision, root, manifest): (i64, String, String) = sqlx::query_as(
      "UPDATE git_sync_profiles SET scope_revision = scope_revision + 1, updated_at = now()
       WHERE id = $1 AND scope_revision = $2 RETURNING scope_revision, root_path, manifest_path",
    )
    .bind(profile_id)
    .bind(expected_scope_revision)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(|| GitSyncStoreError::Validation("Git-Sync scope changed; repeat preflight".into()))?;
    if path.as_str() == manifest
      || myoxus_application::git_sync::export::is_git_sync_control_path(path.as_str())
      || !myoxus_application::git_sync::export::is_nested_scope_path(&root, &path)
        .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?
    {
      return Err(GitSyncStoreError::Validation(
        "scope fence must be inside its source root and outside Git-Sync metadata".into(),
      ));
    }
    let existing = sqlx::query("SELECT repo_path, is_directory FROM git_sync_scope_exclusions WHERE profile_id = $1")
      .bind(profile_id)
      .fetch_all(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    let overlaps = |parent: &str, child: &str| child.strip_prefix(parent).is_some_and(|tail| tail.starts_with('/'));
    let folded_path = path.as_str().to_lowercase();
    for fence in existing {
      let current: String = fence.get("repo_path");
      let folded_current = current.to_lowercase();
      if folded_current == folded_path
        || (is_directory && overlaps(&folded_path, &folded_current))
        || (fence.get::<bool, _>("is_directory") && overlaps(&folded_current, &folded_path))
      {
        return Err(GitSyncStoreError::Validation(format!(
          "Git-Sync scope overlaps an existing source fence at {current}"
        )));
      }
    }
    let row = sqlx::query(
      "INSERT INTO git_sync_scope_exclusions
         (profile_id, repo_path, is_directory, destination_profile_id, originating_operation_id, scope_revision)
       VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
    )
    .bind(profile_id)
    .bind(path.as_str())
    .bind(is_directory)
    .bind(destination_profile_id)
    .bind(originating_operation_id)
    .bind(revision)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(GitSyncScopeExclusion {
      id: row.get("id"),
      profile_id,
      repo_path: path,
      is_directory,
      destination_profile_id,
      originating_operation_id,
      scope_revision: revision,
    })
  }

  /// Undo only fences still owned by the recorded operation and observed
  /// revision. A changed profile or an absent fence cannot silently release a
  /// newer descendant's exclusion.
  pub async fn revoke_scope_exclusions(
    &self,
    profile_id: Uuid,
    originating_operation_id: Uuid,
    expected_scope_revision: i64,
  ) -> GitSyncResult<Vec<GitSyncScopeExclusion>> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let current = sqlx::query_scalar::<_, i64>("SELECT scope_revision FROM git_sync_profiles WHERE id = $1 FOR UPDATE")
      .bind(profile_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::map_db_err)?
      .ok_or(GitSyncStoreError::NotFound)?;
    if current != expected_scope_revision {
      return Err(GitSyncStoreError::Validation(
        "Git-Sync scope changed; Undo requires fresh preflight".into(),
      ));
    }
    let rows = sqlx::query(
      "DELETE FROM git_sync_scope_exclusions
       WHERE profile_id = $1 AND originating_operation_id = $2
       RETURNING id, repo_path, is_directory, destination_profile_id, scope_revision",
    )
    .bind(profile_id)
    .bind(originating_operation_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if rows.is_empty() {
      return Err(GitSyncStoreError::Validation(
        "no unchanged Git-Sync fences belong to this Extract".into(),
      ));
    }
    sqlx::query("UPDATE git_sync_profiles SET scope_revision = scope_revision + 1, updated_at = now() WHERE id = $1")
      .bind(profile_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    tx.commit().await.map_err(Self::map_db_err)?;
    rows
      .into_iter()
      .map(|row| {
        Ok(GitSyncScopeExclusion {
          id: row.get("id"),
          profile_id,
          repo_path: RepoPath::new(row.get::<String, _>("repo_path"))
            .map_err(|reason| GitSyncStoreError::Validation(reason.into()))?,
          is_directory: row.get("is_directory"),
          destination_profile_id: row.get("destination_profile_id"),
          originating_operation_id,
          scope_revision: row.get("scope_revision"),
        })
      })
      .collect()
  }

  /// Insert a new Git sync profile.
  #[instrument(skip(self), fields(profile_id = %profile.id, workspace_id = %profile.workspace_id))]
  pub async fn create_profile(&self, profile: &GitSyncProfile) -> GitSyncResult<GitSyncProfile> {
    if profile.credential_id.is_some() {
      return Err(GitSyncStoreError::Validation(
        "profile creation cannot attach an existing Git-Sync credential".into(),
      ));
    }
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    Self::admit_profile_scope(&mut tx, profile).await?;
    sqlx::query(
      r#"
            INSERT INTO git_sync_profiles
                (id, workspace_id, owner_id, repo_url, branch, root_path,
                 sync_direction, trigger_mode, polling_interval_secs,
                 cron_expression, cron_timezone, cron_misfire_policy,
                 auth_method, credential_id, enabled, max_mirror_storage_mb, manifest_path)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17)
            "#,
    )
    .bind(profile.id)
    .bind(profile.workspace_id)
    .bind(profile.owner_id)
    .bind(&profile.repo_url)
    .bind(&profile.branch)
    .bind(&profile.root_path)
    .bind(profile.sync_direction.to_string())
    .bind(profile.trigger_mode.to_string())
    .bind(profile.polling_interval_secs)
    .bind(&profile.cron_expression)
    .bind(&profile.cron_timezone)
    .bind(profile.cron_misfire_policy.map(|value| value.to_string()))
    .bind(profile.auth_method.to_string())
    .bind(profile.credential_id)
    .bind(profile.enabled)
    .bind(profile.max_mirror_storage_mb)
    .bind(&profile.manifest_path)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    Self::write_schedules_in(&mut tx, None, profile).await?;
    let result = Self::profile_in(&mut tx, profile.id).await?;
    tx.commit().await.map_err(Self::map_db_err)?;
    debug!(profile_id = %result.id, "git sync profile created");
    Ok(result)
  }

  /// Create or update the latest workspace profile and atomically rotate credentials.
  ///
  /// The operation is transactional:
  /// 1. lock latest profile row for the workspace (if present),
  /// 2. insert/update profile metadata,
  /// 3. insert new credential,
  /// 4. update `credential_id`,
  /// 5. transfer stewardship if shared; otherwise delete the old credential.
  #[instrument(skip(self, profile, encrypted_data), fields(workspace_id = %profile.workspace_id))]
  pub async fn upsert_profile_with_credential(
    &self,
    profile: &GitSyncProfile,
    credential_label: &str,
    encrypted_data: &[u8],
  ) -> GitSyncResult<GitSyncProfile> {
    self
      .upsert_profile_with_credential_expiry(profile, credential_label, encrypted_data, None)
      .await
  }

  /// Create or update the latest workspace profile and atomically rotate credentials,
  /// with an optional credential expiry timestamp.
  #[instrument(skip(self, profile, encrypted_data), fields(workspace_id = %profile.workspace_id))]
  pub async fn upsert_profile_with_credential_expiry(
    &self,
    profile: &GitSyncProfile,
    credential_label: &str,
    encrypted_data: &[u8],
    credential_expires_at: Option<chrono::DateTime<chrono::Utc>>,
  ) -> GitSyncResult<GitSyncProfile> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    // This upsert addresses the latest profile in a Workspace, not necessarily
    // the supplied profile ID. Lock that current lineage before its own row.
    if let Some(existing_id) = sqlx::query_scalar::<_, Uuid>(
      "SELECT id FROM git_sync_profiles WHERE workspace_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(profile.workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    {
      let stable = lock_credential_dependents(&mut tx, existing_id)
        .await
        .map_err(Self::map_db_err)?;
      if !stable {
        return Err(GitSyncStoreError::Validation(
          "credential changed while locking dependents; retry".into(),
        ));
      }
    }

    let existing = sqlx::query(
      r#"
            SELECT id, owner_id, credential_id, manifest_path
            FROM git_sync_profiles
            WHERE workspace_id = $1
            ORDER BY created_at DESC
            LIMIT 1
            FOR UPDATE
            "#,
    )
    .bind(profile.workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    let previous = if let Some(row) = existing.as_ref() {
      Some(Self::profile_in(&mut tx, row.get("id")).await?)
    } else {
      None
    };
    let (profile_id, owner_id, old_credential_id) = if let Some(row) = existing {
      if row.get::<String, _>("manifest_path") != profile.manifest_path {
        return Err(GitSyncStoreError::Validation(
          "Git-Sync manifest address is immutable".into(),
        ));
      }
      (
        row.get::<Uuid, _>("id"),
        row.get::<Uuid, _>("owner_id"),
        row.get::<Option<Uuid>, _>("credential_id"),
      )
    } else {
      if profile.credential_id.is_some() {
        return Err(GitSyncStoreError::Validation(
          "profile creation cannot attach a credential".into(),
        ));
      }
      (profile.id, profile.owner_id, None)
    };
    if old_credential_id.is_some() && profile.credential_id != old_credential_id {
      return Err(GitSyncStoreError::Validation(
        "profile update cannot attach a credential".into(),
      ));
    }
    if let Some(credential_id) = old_credential_id {
      let rotating: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM git_token_rotation rotation
         JOIN git_sync_credentials c ON c.profile_id = rotation.profile_id
         WHERE c.id = $1 AND rotation.state = 'Rotating')",
      )
      .bind(credential_id)
      .fetch_one(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      if rotating {
        return Err(GitSyncStoreError::Validation(
          "credential rotation is in progress".into(),
        ));
      }
    }
    let mut admitted = profile.clone();
    admitted.id = profile_id;
    admitted.owner_id = owner_id;
    admitted.enabled = true;
    Self::admit_profile_scope(&mut tx, &admitted).await?;

    let existing_any = sqlx::query_scalar::<_, i32>("SELECT 1 FROM git_sync_profiles WHERE id = $1")
      .bind(profile_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::map_db_err)?
      .is_some();

    if existing_any {
      sqlx::query(
        r#"
                UPDATE git_sync_profiles
                SET owner_id = $2,
                    repo_url = $3,
                    branch = $4,
                    root_path = $5,
                    sync_direction = $6,
                    trigger_mode = $7,
                    polling_interval_secs = $8,
                    cron_expression = $9,
                    cron_timezone = $10,
                    cron_misfire_policy = $11,
                    auth_method = $12,
                    max_mirror_storage_mb = $13,
                    enabled = true,
                    updated_at = now()
                WHERE id = $1
                "#,
      )
      .bind(profile_id)
      .bind(owner_id)
      .bind(&profile.repo_url)
      .bind(&profile.branch)
      .bind(&profile.root_path)
      .bind(profile.sync_direction.to_string())
      .bind(profile.trigger_mode.to_string())
      .bind(profile.polling_interval_secs)
      .bind(&profile.cron_expression)
      .bind(&profile.cron_timezone)
      .bind(profile.cron_misfire_policy.map(|value| value.to_string()))
      .bind(profile.auth_method.to_string())
      .bind(profile.max_mirror_storage_mb)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    } else {
      sqlx::query(
        r#"
                INSERT INTO git_sync_profiles
                    (id, workspace_id, owner_id, repo_url, branch, root_path,
                     sync_direction, trigger_mode, polling_interval_secs,
                     cron_expression, cron_timezone, cron_misfire_policy,
                       auth_method, credential_id, enabled, max_mirror_storage_mb, manifest_path)
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, NULL, true, $14, $15)
                "#,
      )
      .bind(profile_id)
      .bind(profile.workspace_id)
      .bind(owner_id)
      .bind(&profile.repo_url)
      .bind(&profile.branch)
      .bind(&profile.root_path)
      .bind(profile.sync_direction.to_string())
      .bind(profile.trigger_mode.to_string())
      .bind(profile.polling_interval_secs)
      .bind(&profile.cron_expression)
      .bind(&profile.cron_timezone)
      .bind(profile.cron_misfire_policy.map(|value| value.to_string()))
      .bind(profile.auth_method.to_string())
      .bind(profile.max_mirror_storage_mb)
      .bind(&profile.manifest_path)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    }

    let new_credential_id: Uuid = sqlx::query_scalar(
      r#"
            INSERT INTO git_sync_credentials
                (profile_id, auth_method, label, encrypted_data, expires_at)
            VALUES ($1, $2, $3, $4, $5)
            RETURNING id
            "#,
    )
    .bind(profile_id)
    .bind(profile.auth_method.to_string())
    .bind(credential_label)
    .bind(encrypted_data)
    .bind(credential_expires_at)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    if old_credential_id.is_some() {
      rehome_credentials_before_profile_deletion(&mut tx, &[profile_id])
        .await
        .map_err(Self::map_db_err)?;
    }
    sqlx::query(
      r#"
            UPDATE git_sync_profiles
            SET credential_id = $1,
                updated_at = now()
            WHERE id = $2
            "#,
    )
    .bind(new_credential_id)
    .bind(profile_id)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    if let Some(previous_credential_id) = old_credential_id
      && previous_credential_id != new_credential_id
    {
      sqlx::query("DELETE FROM git_sync_credentials WHERE id = $1 AND profile_id = $2")
        .bind(previous_credential_id)
        .bind(profile_id)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    }

    Self::write_schedules_in(&mut tx, previous.as_ref(), &admitted).await?;
    let result = Self::profile_in(&mut tx, profile_id).await?;
    tx.commit().await.map_err(Self::map_db_err)?;
    debug!(profile_id = %result.id, credential_id = %new_credential_id, "profile upserted with credential");
    Ok(result)
  }

  /// Share the source's active pointer only with its fenced Extract child.
  /// Descendants may repeat this operation without copying encrypted bytes.
  #[instrument(skip(self))]
  pub async fn inherit_extracted_credential(&self, source_id: Uuid, target_id: Uuid) -> GitSyncResult<Uuid> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let rows = sqlx::query(
      "SELECT id, workspace_id, owner_id, repo_url, branch, root_path, auth_method, credential_id
       FROM git_sync_profiles WHERE id IN ($1, $2) ORDER BY id FOR UPDATE",
    )
    .bind(source_id)
    .bind(target_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if source_id == target_id || rows.len() != 2 {
      return Err(GitSyncStoreError::Validation(
        "Extract needs two distinct profiles".into(),
      ));
    }
    let source = rows
      .iter()
      .find(|row| row.get::<Uuid, _>("id") == source_id)
      .ok_or(GitSyncStoreError::NotFound)?;
    let target = rows
      .iter()
      .find(|row| row.get::<Uuid, _>("id") == target_id)
      .ok_or(GitSyncStoreError::NotFound)?;
    if source.get::<Uuid, _>("workspace_id") == target.get::<Uuid, _>("workspace_id")
      || source.get::<Uuid, _>("owner_id") != target.get::<Uuid, _>("owner_id")
      || source.get::<String, _>("repo_url") != target.get::<String, _>("repo_url")
      || source.get::<String, _>("branch") != target.get::<String, _>("branch")
      || source.get::<String, _>("auth_method") != target.get::<String, _>("auth_method")
    {
      return Err(GitSyncStoreError::Validation(
        "Extract credential scope does not match".into(),
      ));
    }
    let credential_id: Uuid = source
      .get::<Option<Uuid>, _>("credential_id")
      .ok_or_else(|| GitSyncStoreError::Validation("Extract source has no active credential".into()))?;
    if target
      .get::<Option<Uuid>, _>("credential_id")
      .is_some_and(|id| id != credential_id)
    {
      return Err(GitSyncStoreError::Validation(
        "Extract target already has a credential".into(),
      ));
    }
    let independently_configured: bool =
      sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM git_token_rotation WHERE profile_id = $1)")
        .bind(target_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    if independently_configured {
      return Err(GitSyncStoreError::Validation(
        "Extract target already has an independent rotation configuration".into(),
      ));
    }
    let fenced: bool = sqlx::query_scalar(
      "SELECT EXISTS(SELECT 1 FROM git_sync_scope_exclusions
       WHERE profile_id = $1 AND destination_profile_id = $2
         AND is_directory AND repo_path = trim(trailing '/' from $3))",
    )
    .bind(source_id)
    .bind(target_id)
    .bind(target.get::<String, _>("root_path"))
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let steward_matches: bool = sqlx::query_scalar(
      "SELECT EXISTS(
       SELECT 1 FROM git_sync_credentials c JOIN git_sync_profiles steward ON steward.id = c.profile_id
       WHERE c.id = $1 AND steward.owner_id = $2 AND steward.repo_url = $3
         AND steward.branch = $4 AND c.auth_method = $5)",
    )
    .bind(credential_id)
    .bind(source.get::<Uuid, _>("owner_id"))
    .bind(source.get::<String, _>("repo_url"))
    .bind(source.get::<String, _>("branch"))
    .bind(source.get::<String, _>("auth_method"))
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if !fenced || !steward_matches {
      return Err(GitSyncStoreError::Validation(
        "Extract credential lineage is not registered".into(),
      ));
    }
    let rotation_active: bool = sqlx::query_scalar(
      "SELECT EXISTS(SELECT 1 FROM git_token_rotation rotation
        JOIN git_sync_credentials c ON c.profile_id = rotation.profile_id
        WHERE c.id = $1 AND rotation.state = 'Rotating')",
    )
    .bind(credential_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if rotation_active {
      return Err(GitSyncStoreError::Validation(
        "Extract cannot inherit a credential during rotation".into(),
      ));
    }
    sqlx::query("UPDATE git_sync_profiles SET credential_id = $2, updated_at = now() WHERE id = $1")
      .bind(target_id)
      .bind(credential_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(credential_id)
  }

  /// Fetch a profile by its ID.
  #[instrument(skip(self))]
  pub async fn get_profile(&self, profile_id: Uuid) -> GitSyncResult<GitSyncProfile> {
    let mut conn = self.pool.acquire().await.map_err(Self::map_db_err)?;
    let result = Self::profile_in(&mut conn, profile_id).await?;
    trace!(profile_id = %result.id, "profile fetched by id");
    Ok(result)
  }

  /// Fetch the (enabled) profile for a workspace.
  #[instrument(skip(self))]
  pub async fn get_profile_by_workspace(&self, workspace_id: Uuid) -> GitSyncResult<Option<GitSyncProfile>> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
      "{PROFILE_SELECT} WHERE p.workspace_id=$1 AND p.enabled=true"
    )))
    .bind(workspace_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    let result = row.map(Self::map_profile_row).transpose()?;
    trace!(found = result.is_some(), "profile lookup by workspace");
    Ok(result)
  }

  /// Configuration/status reads include paused profiles. Display ordering is
  /// not run admission; collision checks still cover every configured scope.
  pub async fn get_configured_profile_by_workspace(&self, workspace_id: Uuid) -> GitSyncResult<Option<GitSyncProfile>> {
    sqlx::query(sqlx::AssertSqlSafe(format!(
      "{PROFILE_SELECT} WHERE p.workspace_id=$1 ORDER BY p.enabled DESC,p.created_at DESC,p.id DESC LIMIT 1"
    )))
    .bind(workspace_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?
    .map(Self::map_profile_row)
    .transpose()
  }

  /// Update mutable fields of a profile.
  #[instrument(skip(self))]
  pub async fn update_profile(&self, profile: &GitSyncProfile) -> GitSyncResult<GitSyncProfile> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let current = Self::locked_profile_in(&mut tx, profile.id).await?;
    if current.manifest_path != profile.manifest_path {
      return Err(GitSyncStoreError::Validation(
        "Git-Sync manifest address is immutable".into(),
      ));
    }
    if current.credential_id != profile.credential_id {
      return Err(GitSyncStoreError::Validation(
        "profile update cannot attach a credential".into(),
      ));
    }
    let rotating: bool = sqlx::query_scalar(
      "SELECT EXISTS(SELECT 1 FROM git_token_rotation rotation
       JOIN git_sync_credentials c ON c.profile_id = rotation.profile_id
       WHERE c.id = $1 AND rotation.state = 'Rotating')",
    )
    .bind(profile.credential_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if rotating {
      return Err(GitSyncStoreError::Validation(
        "credential rotation is in progress".into(),
      ));
    }
    if current.repo_url != profile.repo_url
      || current.branch != profile.branch
      || current.root_path != profile.root_path
    {
      Self::admit_profile_scope(&mut tx, profile).await?;
    }
    sqlx::query(
      r#"
            UPDATE git_sync_profiles
            SET repo_url = $2, branch = $3, root_path = $4,
                sync_direction = $5, trigger_mode = $6,
                polling_interval_secs = $7, cron_expression = $8,
                cron_timezone = $9, cron_misfire_policy = $10,
                auth_method = $11, credential_id = $12, enabled = $13,
                max_mirror_storage_mb = $14, updated_at = now()
            WHERE id = $1
            "#,
    )
    .bind(profile.id)
    .bind(&profile.repo_url)
    .bind(&profile.branch)
    .bind(&profile.root_path)
    .bind(profile.sync_direction.to_string())
    .bind(profile.trigger_mode.to_string())
    .bind(profile.polling_interval_secs)
    .bind(&profile.cron_expression)
    .bind(&profile.cron_timezone)
    .bind(profile.cron_misfire_policy.map(|value| value.to_string()))
    .bind(profile.auth_method.to_string())
    .bind(profile.credential_id)
    .bind(profile.enabled)
    .bind(profile.max_mirror_storage_mb)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    Self::write_schedules_in(&mut tx, Some(&current), profile).await?;
    let result = Self::profile_in(&mut tx, profile.id).await?;
    tx.commit().await.map_err(Self::map_db_err)?;
    debug!(profile_id = %result.id, "git sync profile updated");
    Ok(result)
  }

  /// Delete a profile and all associated data (cascading).
  #[instrument(skip(self))]
  pub async fn delete_profile(&self, profile_id: Uuid) -> GitSyncResult<()> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    rehome_credentials_before_profile_deletion(&mut tx, &[profile_id])
      .await
      .map_err(Self::map_db_err)?;
    let result = sqlx::query("DELETE FROM git_sync_profiles WHERE id = $1")
      .bind(profile_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;

    if result.rows_affected() == 0 {
      return Err(GitSyncStoreError::NotFound);
    }
    tx.commit().await.map_err(Self::map_db_err)?;
    debug!("git sync profile deleted");
    Ok(())
  }

  // ── Binding Operations ───────────────────────────────────────────────

  /// Insert a new binding.
  #[instrument(skip(self), fields(binding_id = %binding.id, doc_id = %binding.doc_id))]
  pub async fn create_binding(&self, binding: &GitSyncBinding) -> GitSyncResult<GitSyncBinding> {
    let row = sqlx::query(
      r#"
            INSERT INTO git_sync_document_bindings
                (id, profile_id, workspace_id, doc_id, sync_id, repo_path,
                 last_commit_oid, content_hash, structure_hash, tombstone)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
            RETURNING id, profile_id, workspace_id, doc_id, sync_id, repo_path,
                      last_commit_oid, content_hash, structure_hash, tombstone,
                      created_at, updated_at
            "#,
    )
    .bind(binding.id)
    .bind(binding.profile_id)
    .bind(binding.workspace_id)
    .bind(binding.doc_id)
    .bind(binding.sync_id)
    .bind(&binding.repo_path)
    .bind(&binding.last_commit_oid)
    .bind(&binding.content_hash)
    .bind(&binding.structure_hash)
    .bind(binding.tombstone)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    let result = Self::map_binding_row(row)?;
    debug!(binding_id = %result.id, "binding created");
    Ok(result)
  }

  /// Fetch a binding by its ID.
  #[instrument(skip(self))]
  pub async fn get_binding(&self, binding_id: Uuid) -> GitSyncResult<GitSyncBinding> {
    let row = sqlx::query(
      r#"
            SELECT id, profile_id, workspace_id, doc_id, sync_id, repo_path,
                   last_commit_oid, content_hash, structure_hash, tombstone,
                   created_at, updated_at
            FROM git_sync_document_bindings
            WHERE id = $1
            "#,
    )
    .bind(binding_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?
    .ok_or(GitSyncStoreError::NotFound)?;

    let result = Self::map_binding_row(row)?;
    trace!(binding_id = %result.id, "binding fetched by id");
    Ok(result)
  }

  /// Fetch all non-tombstoned bindings for a profile.
  #[instrument(skip(self))]
  pub async fn get_bindings_by_profile(&self, profile_id: Uuid) -> GitSyncResult<Vec<GitSyncBinding>> {
    let rows = sqlx::query(
      r#"
            SELECT id, profile_id, workspace_id, doc_id, sync_id, repo_path,
                   last_commit_oid, content_hash, structure_hash, tombstone,
                   created_at, updated_at
            FROM git_sync_document_bindings
            WHERE profile_id = $1 AND tombstone = false
            ORDER BY created_at ASC
            "#,
    )
    .bind(profile_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    let result: GitSyncResult<Vec<GitSyncBinding>> = rows.into_iter().map(Self::map_binding_row).collect();
    let bindings = result?;
    trace!(count = bindings.len(), "bindings fetched by profile");
    Ok(bindings)
  }

  /// Verify that planned document paths do not collide with current owners.
  ///
  /// The active-path unique index also enforces this check at commit time.
  #[instrument(skip(self, paths), fields(%profile_id, path_count = paths.len()))]
  pub async fn validate_document_paths_available(
    &self,
    profile_id: Uuid,
    paths: &[(Uuid, String)],
  ) -> GitSyncResult<()> {
    let mut planned = std::collections::HashMap::new();
    for (doc_id, repo_path) in paths {
      if repo_path.trim().is_empty() {
        return Err(GitSyncStoreError::Validation(format!(
          "planned path for document {doc_id} is empty"
        )));
      }
      if let Some(existing_doc_id) = planned.insert(repo_path.as_str(), *doc_id)
        && existing_doc_id != *doc_id
      {
        return Err(GitSyncStoreError::Validation(format!(
          "planned repository path {repo_path} is assigned to multiple documents"
        )));
      }
    }
    let repo_paths = paths.iter().map(|(_, path)| path.clone()).collect::<Vec<_>>();
    let owners = sqlx::query(
      "SELECT repo_path, binding_kind AS owner_kind, COALESCE(doc_id, id) AS owner_id
       FROM git_sync_bindings
       WHERE NOT tombstone AND profile_id = $1 AND repo_path = ANY($2)",
    )
    .bind(profile_id)
    .bind(&repo_paths)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    for owner in owners {
      let repo_path: String = owner.get("repo_path");
      let owner_kind: String = owner.get("owner_kind");
      let owner_id: Uuid = owner.get("owner_id");
      if owner_kind != "document" || planned.get(repo_path.as_str()) != Some(&owner_id) {
        return Err(GitSyncStoreError::Validation(format!(
          "planned repository path {repo_path} is already owned by {owner_kind} {owner_id}"
        )));
      }
    }
    Ok(())
  }

  /// Update mutable fields of a binding (repo_path, hashes, commit OID).
  #[instrument(skip(self))]
  pub async fn update_binding(&self, binding: &GitSyncBinding) -> GitSyncResult<GitSyncBinding> {
    let row = sqlx::query(
      r#"
            UPDATE git_sync_document_bindings
            SET repo_path = $2, last_commit_oid = $3, content_hash = $4,
                structure_hash = $5, updated_at = now()
            WHERE id = $1
            RETURNING id, profile_id, workspace_id, doc_id, sync_id, repo_path,
                      last_commit_oid, content_hash, structure_hash, tombstone,
                      created_at, updated_at
            "#,
    )
    .bind(binding.id)
    .bind(&binding.repo_path)
    .bind(&binding.last_commit_oid)
    .bind(&binding.content_hash)
    .bind(&binding.structure_hash)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?
    .ok_or(GitSyncStoreError::NotFound)?;

    let result = Self::map_binding_row(row)?;
    debug!(binding_id = %result.id, "binding updated");
    Ok(result)
  }

  /// Mark a binding as tombstoned (soft-delete).
  #[instrument(skip(self))]
  pub async fn mark_tombstone(&self, binding_id: Uuid) -> GitSyncResult<()> {
    let result =
      sqlx::query("UPDATE git_sync_document_bindings SET tombstone = true, updated_at = now() WHERE id = $1")
        .bind(binding_id)
        .execute(&self.pool)
        .await
        .map_err(Self::map_db_err)?;

    if result.rows_affected() == 0 {
      return Err(GitSyncStoreError::NotFound);
    }
    debug!("binding marked as tombstone");
    Ok(())
  }

  // ── Baseline Operations ──────────────────────────────────────────────

  /// Insert or update a baseline for a binding.
  #[instrument(skip(self))]
  pub async fn upsert_baseline(&self, baseline: &GitSyncBaseline) -> GitSyncResult<()> {
    let result = sqlx::query(
      "UPDATE git_sync_document_bindings
       SET (baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at, baseline_captured_at) = ($2, $3, $4, now())
         WHERE id = $1",
    )
    .bind(baseline.binding_id)
    .bind(&baseline.content_hash)
    .bind(&baseline.commit_oid)
    .bind(baseline.myoxus_updated_at)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    if result.rows_affected() != 1 {
      return Err(GitSyncStoreError::NotFound);
    }

    debug!(binding_id = %baseline.binding_id, "baseline upserted");
    Ok(())
  }

  /// Fetch the baseline for a binding.
  #[instrument(skip(self))]
  pub async fn get_baseline(&self, binding_id: Uuid) -> GitSyncResult<Option<GitSyncBaseline>> {
    let row = sqlx::query(
      "SELECT id AS binding_id, baseline_content_hash AS content_hash, baseline_commit_oid AS commit_oid,
             baseline_myoxus_updated_at AS myoxus_updated_at, baseline_captured_at AS captured_at
      FROM git_sync_document_bindings WHERE baseline_content_hash IS NOT NULL AND id = $1",
    )
    .bind(binding_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    let result = row.map(|r| GitSyncBaseline {
      binding_id: r.get("binding_id"),
      content_hash: r.get("content_hash"),
      commit_oid: r.get("commit_oid"),
      myoxus_updated_at: r.get("myoxus_updated_at"),
      captured_at: r.get("captured_at"),
    });
    trace!(found = result.is_some(), "baseline lookup");
    Ok(result)
  }

  /// Fetch baselines for all bindings of a profile (bulk load).
  ///
  /// Returns a Vec of `(binding_id, GitSyncBaseline)` for use in reconciliation.
  #[instrument(skip(self))]
  pub async fn get_baselines_by_profile(&self, profile_id: Uuid) -> GitSyncResult<Vec<GitSyncBaseline>> {
    let rows = sqlx::query(
      r#"
      SELECT id AS binding_id, baseline_content_hash AS content_hash, baseline_commit_oid AS commit_oid,
             baseline_myoxus_updated_at AS myoxus_updated_at, baseline_captured_at AS captured_at
      FROM git_sync_document_bindings WHERE baseline_content_hash IS NOT NULL AND profile_id = $1 AND NOT tombstone
      "#,
    )
    .bind(profile_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    let baselines: Vec<GitSyncBaseline> = rows
      .iter()
      .map(|r| GitSyncBaseline {
        binding_id: r.get("binding_id"),
        content_hash: r.get("content_hash"),
        commit_oid: r.get("commit_oid"),
        myoxus_updated_at: r.get("myoxus_updated_at"),
        captured_at: r.get("captured_at"),
      })
      .collect();

    debug!(count = baselines.len(), %profile_id, "loaded baselines for profile");
    Ok(baselines)
  }

  // ── File Binding Operations ──────────────────────────────────────────

  /// Fetch all non-tombstoned file bindings for a profile.
  #[instrument(skip(self))]
  pub async fn get_file_bindings_by_profile(&self, profile_id: Uuid) -> GitSyncResult<Vec<GitSyncFileBinding>> {
    let rows = sqlx::query(
      r#"
            SELECT id, profile_id, workspace_id, blob_key, repo_path,
                   content_hash, mime_type, file_size, tombstoned,
                   created_at, updated_at
            FROM git_sync_file_bindings
            WHERE profile_id = $1 AND tombstoned = false
            ORDER BY created_at ASC
            "#,
    )
    .bind(profile_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    let result: GitSyncResult<Vec<GitSyncFileBinding>> = rows.into_iter().map(Self::map_file_binding_row).collect();
    let bindings = result?;
    trace!(count = bindings.len(), %profile_id, "file bindings fetched by profile");
    Ok(bindings)
  }

  /// Fetch file bindings for API/admin views with optional tombstoned rows.
  #[instrument(skip(self))]
  pub async fn get_file_bindings_by_profile_for_view(
    &self,
    profile_id: Uuid,
    include_tombstoned: bool,
  ) -> GitSyncResult<Vec<GitSyncFileBinding>> {
    let rows = sqlx::query(
      r#"
            SELECT id, profile_id, workspace_id, blob_key, repo_path,
                   content_hash, mime_type, file_size, tombstoned,
                   created_at, updated_at
            FROM git_sync_file_bindings
            WHERE profile_id = $1 AND ($2 OR tombstoned = false)
            ORDER BY created_at ASC
            "#,
    )
    .bind(profile_id)
    .bind(include_tombstoned)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    rows.into_iter().map(Self::map_file_binding_row).collect()
  }

  /// Fetch a single file binding by ID.
  #[instrument(skip(self))]
  pub async fn get_file_binding(&self, binding_id: Uuid) -> GitSyncResult<GitSyncFileBinding> {
    let row = sqlx::query(
      r#"
            SELECT id, profile_id, workspace_id, blob_key, repo_path,
                   content_hash, mime_type, file_size, tombstoned,
                   created_at, updated_at
            FROM git_sync_file_bindings
            WHERE id = $1
            "#,
    )
    .bind(binding_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?
    .ok_or(GitSyncStoreError::NotFound)?;

    Self::map_file_binding_row(row)
  }

  /// Fetch a file binding by profile and repo path, including tombstoned rows.
  #[instrument(skip(self))]
  pub async fn get_file_binding_by_profile_path(
    &self,
    profile_id: Uuid,
    repo_path: &str,
  ) -> GitSyncResult<Option<GitSyncFileBinding>> {
    let row = sqlx::query(
      r#"
            SELECT id, profile_id, workspace_id, blob_key, repo_path,
                   content_hash, mime_type, file_size, tombstoned,
                   created_at, updated_at
            FROM git_sync_file_bindings
            WHERE profile_id = $1 AND repo_path = $2
            "#,
    )
    .bind(profile_id)
    .bind(repo_path)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    row.map(Self::map_file_binding_row).transpose()
  }

  /// Insert or update a file binding (keyed on `profile_id + repo_path`).
  #[instrument(skip(self), fields(profile_id = %binding.profile_id, repo_path = %binding.repo_path))]
  pub async fn upsert_file_binding(&self, binding: &GitSyncFileBinding) -> GitSyncResult<()> {
    sqlx::query(
      r#"
            INSERT INTO git_sync_file_bindings
                (id, profile_id, workspace_id, blob_key, repo_path,
                 content_hash, mime_type, file_size, tombstoned)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
            ON CONFLICT (profile_id, repo_path) WHERE binding_kind = 'file' DO UPDATE SET
                blob_key = EXCLUDED.blob_key,
                content_hash = EXCLUDED.content_hash,
                mime_type = EXCLUDED.mime_type,
                file_size = EXCLUDED.file_size,
                tombstoned = EXCLUDED.tombstoned,
                updated_at = now()
            "#,
    )
    .bind(binding.id)
    .bind(binding.profile_id)
    .bind(binding.workspace_id)
    .bind(&binding.blob_key)
    .bind(&binding.repo_path)
    .bind(&binding.content_hash)
    .bind(&binding.mime_type)
    .bind(binding.file_size)
    .bind(binding.tombstoned)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    debug!(profile_id = %binding.profile_id, repo_path = %binding.repo_path, "file binding upserted");
    Ok(())
  }

  /// Mark a file binding as tombstoned (soft-delete) by profile and repo path.
  #[instrument(skip(self))]
  pub async fn tombstone_file_binding(&self, profile_id: Uuid, repo_path: &str) -> GitSyncResult<()> {
    let result = sqlx::query(
      r#"
            UPDATE git_sync_file_bindings
            SET tombstoned = true, updated_at = now()
            WHERE profile_id = $1 AND repo_path = $2 AND tombstoned = false
            "#,
    )
    .bind(profile_id)
    .bind(repo_path)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    if result.rows_affected() == 0 {
      return Err(GitSyncStoreError::NotFound);
    }
    debug!(%profile_id, %repo_path, "file binding tombstoned");
    Ok(())
  }

  // ── File Baseline Operations ────────────────────────────────────────

  /// Fetch all file baselines for a profile.
  #[instrument(skip(self))]
  pub async fn get_file_baselines_by_profile(&self, profile_id: Uuid) -> GitSyncResult<Vec<GitSyncFileBaseline>> {
    let rows = sqlx::query(
      r#"
            SELECT id, profile_id, blob_key, content_hash, commit_oid, synced_at
            FROM git_sync_file_baselines
            WHERE profile_id = $1
            "#,
    )
    .bind(profile_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    let result: GitSyncResult<Vec<GitSyncFileBaseline>> = rows.into_iter().map(Self::map_file_baseline_row).collect();
    let baselines = result?;
    debug!(count = baselines.len(), %profile_id, "loaded file baselines for profile");
    Ok(baselines)
  }

  /// Insert or update a file baseline (keyed on `profile_id + blob_key`).
  #[instrument(skip(self), fields(profile_id = %baseline.profile_id, blob_key = %baseline.blob_key))]
  pub async fn upsert_file_baseline(&self, baseline: &GitSyncFileBaseline) -> GitSyncResult<()> {
    sqlx::query(
      r#"
            INSERT INTO git_sync_file_baselines
                (id, profile_id, blob_key, content_hash, commit_oid, synced_at)
            VALUES ($1, $2, $3, $4, $5, now())
            ON CONFLICT (profile_id, blob_key) DO UPDATE SET
                content_hash = EXCLUDED.content_hash,
                commit_oid = EXCLUDED.commit_oid,
                synced_at = now()
            "#,
    )
    .bind(baseline.id)
    .bind(baseline.profile_id)
    .bind(&baseline.blob_key)
    .bind(&baseline.content_hash)
    .bind(&baseline.commit_oid)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    debug!(profile_id = %baseline.profile_id, blob_key = %baseline.blob_key, "file baseline upserted");
    Ok(())
  }

  /// Delete a file baseline by profile and blob key.
  #[instrument(skip(self))]
  pub async fn delete_file_baseline(&self, profile_id: Uuid, blob_key: &str) -> GitSyncResult<()> {
    let result = sqlx::query(
      r#"
            DELETE FROM git_sync_file_baselines
            WHERE profile_id = $1 AND blob_key = $2
            "#,
    )
    .bind(profile_id)
    .bind(blob_key)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    if result.rows_affected() == 0 {
      return Err(GitSyncStoreError::NotFound);
    }
    debug!(%profile_id, %blob_key, "file baseline deleted");
    Ok(())
  }

  // ── Credential Operations ────────────────────────────────────────────

  /// Store encrypted credential material and return the reference.
  #[instrument(skip(self, encrypted_data))]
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
  #[instrument(skip(self, encrypted_data))]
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
  #[instrument(skip(self))]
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
