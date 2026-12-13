// SPDX-License-Identifier: AGPL-3.0-or-later
//! Profile repository-scope admission, delegation fences, and workspace
//! binding-ownership preflights for [`SqlxGitSyncStore`].

use sqlx::{PgConnection, Row};
use uuid::Uuid;

use myoxus_application::git_sync::export::GitSyncWriterScope;
use myoxus_domain::git_sync::{GitSyncProfile, GitSyncScopeExclusion, RepoPath};

use super::SqlxGitSyncStore;
use super::types::{GitSyncResult, GitSyncStoreError, PROFILE_SELECT};

/// Typed input for [`SqlxGitSyncStore::add_scope_exclusion`].
#[derive(Debug, Clone, Copy)]
pub struct NewScopeExclusion<'a> {
  pub profile_id: Uuid,
  pub repo_path: &'a str,
  pub is_directory: bool,
  pub destination_profile_id: Option<Uuid>,
  pub originating_operation_id: Uuid,
  pub expected_scope_revision: i64,
}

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

impl SqlxGitSyncStore {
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
        .conflicts_with(profile, other_profile, other_scope)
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
  pub async fn writer_scope(&self, profile: &GitSyncProfile) -> GitSyncResult<GitSyncWriterScope> {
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
    let scope = GitSyncWriterScope::new(exclusions);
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
  pub async fn add_scope_exclusion(&self, exclusion: NewScopeExclusion<'_>) -> GitSyncResult<GitSyncScopeExclusion> {
    let NewScopeExclusion {
      profile_id,
      repo_path,
      is_directory,
      destination_profile_id,
      originating_operation_id,
      expected_scope_revision,
    } = exclusion;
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
}
