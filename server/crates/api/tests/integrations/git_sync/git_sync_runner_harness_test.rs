// SPDX-License-Identifier: AGPL-3.0-or-later
//! Runner-level Git-Sync tests with an injected Git port.
//!
//! The production runner still wires `Git2Adapter`. These tests inject a small
//! deterministic `GitRepositoryPort` so we can exercise the same runner code
//! without permitting `file://` profiles or public network dependencies.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use base64::Engine as _;
use bytes::Bytes;
use chrono::Utc;
use serde_json::json;
use tempfile::TempDir;
use uuid::Uuid;

use myoxus_api::config::AppConfig;
use myoxus_api::git_sync_engine::runner::{RunnerConfig, run_sync_with_git_repo};
use myoxus_api::git_sync_engine::{loader, locking};
use myoxus_application::doc::DocService;
use myoxus_application::git_sync::backend::{
  ChangeType, ChangedFile, GitAuth, GitError, GitPushReceipt, GitRemoteRefStatus, GitRepositoryIdentity,
  GitRepositoryPort,
};
use myoxus_application::git_sync::file_reconcile::blob_key_for_content;
use myoxus_application::git_sync::{
  GitSyncCoordinationError, GitSyncRepositoryCoordination, GitSyncRepositoryScope, export, projection,
};
use myoxus_application::markdown::{content_hash, markdown_to_yjs, yjs_to_markdown};
use myoxus_application::organizer::{
  CreateOrganizerFolder, CreateOrganizerLink, OrganizerLinkType, OrganizerService, UpdateOrganizerFolder,
};
use myoxus_application::ports::{
  BlobReadResponse, BlobStoragePort, BlobWriteRequest, MultipartCompleteRequest, MultipartCreateRequest,
  MultipartCreateResponse, MultipartPartUrlRequest, MultipartPartUrlResponse, PortError, PortResult,
};
use myoxus_domain::git_sync::{
  AuthMethod, GitSyncProfile, GitSyncRun, GitSyncRunSource, RunStatus, SyncDirection, TriggerMode,
};
use myoxus_infrastructure::crypto;
use myoxus_infrastructure::doc::SqlxDocStore;
use myoxus_infrastructure::git_sync::{PgGitSyncRepositoryCoordination, SqlxGitSyncStore};

use crate::helpers;

const PNG_BYTES: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89";
const REPO_PATH: &str = "content/assets/check.png";

/// Feed publication's recorded tree through the existing normal runner harness.
/// The SQL receipt fixture owns handoff; this helper owns no alternate admission.
pub(crate) async fn sync_extracted_tree(
  pool: &sqlx::PgPool,
  config: &RunnerConfig,
  storage: &dyn BlobStoragePort,
  profiles: &[Uuid],
  files: &std::collections::BTreeMap<String, Vec<u8>>,
) -> Vec<std::collections::BTreeMap<String, Vec<u8>>> {
  let entries = files
    .iter()
    .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
    .collect::<Vec<_>>();
  let repo = HarnessGitRepo::with_files(&entries);
  let store = SqlxGitSyncStore::new(pool.clone());
  let mut results = Vec::new();
  for id in profiles {
    let profile = store.get_profile(*id).await.expect("published follow-up profile");
    let run = create_run(&store, &profile).await;
    let outcome = run_sync_with_git_repo(pool, config, &locking::new_locks(), storage, &repo, *id, run)
      .await
      .expect("normal sync after Extract publication");
    assert_eq!(outcome["status"], "Completed");
    results.push(
      repo
        .files
        .lock()
        .expect("remote tree")
        .iter()
        .map(|(path, bytes)| (path.clone(), bytes.clone()))
        .collect(),
    );
  }
  results
}

#[tokio::test]
async fn source_run_preserves_a_detached_child_with_a_generated_overview() {
  let _policy_lock = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|error| error.into_inner());
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  cleanup_git_sync_policy(&pool).await;
  upsert_app_config(&pool, "git_sync.enabled", json!(true)).await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  use futures_util::FutureExt;
  let outcome = std::panic::AssertUnwindSafe(async {
    let config = AppConfig::load().expect("load app config");
    let store = SqlxGitSyncStore::new(pool.clone());
    let temp = TempDir::new().expect("mirror root");
    let child_overview = myoxus_application::workspace_overview::markdown::GIT_OVERVIEW_MARKER.as_bytes();
    let child_manifest = b"child manifest must remain unchanged";
    let repo = HarnessGitRepo::with_files(&[
      ("content/child/README.md", child_overview),
      ("content/child/.myoxus/git-sync-manifest.json", child_manifest),
      ("content/child/note.md", b"child content must remain unchanged"),
      ("content/child/private.md", b"\xff\xfe\0"),
    ]);
    let profile = create_test_profile(
      &pool,
      &store,
      &config,
      workspace_id,
      admin_id,
      &format!("https://example.test/myoxus/detached-{workspace_id}.git"),
      None,
    )
    .await;
    let retained_doc_id = seed_myoxus_doc(&pool, workspace_id, admin_id, "Retained", "# Retained\n").await;
    store
      .add_scope_exclusion(myoxus_infrastructure::git_sync::NewScopeExclusion {
        profile_id: profile.id,
        repo_path: "content/child",
        is_directory: true,
        destination_profile_id: None,
        originating_operation_id: Uuid::new_v4(),
        expected_scope_revision: 0,
      })
      .await
      .expect("detach child subtree");
    let config = RunnerConfig {
      overview_service: overview_state.workspace_overview_service(),
      repo_base_dir: temp.path().join("repos"),
      crypto_key: config.crypto.private_key.clone(),
      min_free_disk_mb: 0,
      max_mirror_storage_mb: 0,
      ..RunnerConfig::default()
    };
    let run_id = create_run(&store, &profile).await;
    let outcome = run_sync_with_git_repo(
      &pool,
      &config,
      &locking::new_locks(),
      &MemoryBlobStorage::default(),
      &repo,
      profile.id,
      run_id,
    )
    .await
    .expect("source continues syncing outside detached child");
    assert_eq!(outcome["status"], "Completed");
    assert_eq!(
      outcome["docsCreated"], 1,
      "the source must still publish its own document"
    );
    let retained_path: String =
      sqlx::query_scalar("SELECT repo_path FROM git_sync_document_bindings WHERE profile_id = $1 AND doc_id = $2")
        .bind(profile.id)
        .bind(retained_doc_id)
        .fetch_one(&pool)
        .await
        .expect("source retained its own binding");
    assert!(
      repo.remote_text(&retained_path).is_some(),
      "source document must reach Git"
    );
    let follow_up = create_run(&store, &profile).await;
    let follow_up_result = run_sync_with_git_repo(
      &pool,
      &config,
      &locking::new_locks(),
      &MemoryBlobStorage::default(),
      &repo,
      profile.id,
      follow_up,
    )
    .await
    .expect("subsequent source sync must still succeed");
    assert_eq!(follow_up_result["status"], "Completed");
    assert_eq!(
      repo.remote_text("content/child/README.md").as_deref(),
      Some(std::str::from_utf8(child_overview).expect("marker"))
    );
    assert_eq!(
      repo
        .remote_text("content/child/.myoxus/git-sync-manifest.json")
        .as_deref(),
      Some(std::str::from_utf8(child_manifest).expect("manifest bytes"))
    );
    assert_eq!(
      repo.remote_text("content/child/note.md").as_deref(),
      Some("child content must remain unchanged")
    );
    assert_eq!(
      repo
        .files
        .lock()
        .unwrap()
        .get("content/child/private.md")
        .map(Vec::as_slice),
      Some(b"\xff\xfe\0".as_slice()),
      "the source must not read, decode or rewrite the delegated Markdown"
    );
  })
  .catch_unwind()
  .await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
  cleanup_git_sync_policy(&pool).await;
  outcome.unwrap();
}

#[tokio::test]
async fn runner_cannot_admit_a_run_while_cli_owns_the_same_repository_branch() {
  let _policy_lock = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|error| error.into_inner());
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  cleanup_git_sync_policy(&pool).await;
  upsert_app_config(&pool, "git_sync.enabled", json!(true)).await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  let config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let temp = TempDir::new().expect("mirror root");
  let repo = HarnessGitRepo::with_files(&[]);
  let blob_storage = MemoryBlobStorage::default();
  let locks = locking::new_locks();
  let remote_url = format!("https://example.test/myoxus/branch-coordination-{workspace_id}.git");
  let profile = create_test_profile(&pool, &store, &config, workspace_id, admin_id, &remote_url, None).await;
  let runner_config = RunnerConfig {
    overview_service: overview_state.workspace_overview_service(),
    repo_base_dir: temp.path().join("repos"),
    crypto_key: config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    ..RunnerConfig::default()
  };
  let run_id = create_run(&store, &profile).await;
  let scope = GitSyncRepositoryScope::new(&profile.repo_url, &profile.branch).expect("profile scope");
  let coordinator = PgGitSyncRepositoryCoordination::new(pool.clone());
  let mut cli_owner = coordinator.acquire(&scope).await.expect("CLI takes branch first");
  let result = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run_id).await;
  assert!(matches!(
    result,
    Err(myoxus_api::git_sync_engine::error::SyncError::Retryable {
      phase: "repository_guard",
      ..
    })
  ));
  let pending = store.get_run(run_id).await.expect("run remains unclaimed");
  assert_eq!(pending.status, RunStatus::Pending);
  let owner_pid: i32 = sqlx::query_scalar(
    "SELECT pid FROM pg_locks WHERE locktype = 'advisory' AND granted AND objsubid = 1
       AND classid::bigint = ((hashtextextended($1, 0) >> 32) & 4294967295)
       AND objid::bigint = (hashtextextended($1, 0) & 4294967295)",
  )
  .bind(scope.advisory_key())
  .fetch_one(&pool)
  .await
  .expect("identify the dedicated branch session");
  assert!(
    sqlx::query_scalar::<_, bool>("SELECT pg_terminate_backend($1)")
      .bind(owner_pid)
      .fetch_one(&pool)
      .await
      .expect("terminate the test's branch session")
  );
  assert!(matches!(
    cli_owner.ensure_owned().await,
    Err(GitSyncCoordinationError::Lost)
  ));
  drop(cli_owner);
  coordinator
    .acquire(&scope)
    .await
    .expect("loss closed and released the session")
    .release()
    .await
    .expect("release replacement");
  helpers::cleanup_users(&pool, &[admin_id]).await;
  cleanup_git_sync_policy(&pool).await;
}
const MARKDOWN_BREADTH_FIXTURE: &str = include_str!(concat!(
  env!("CARGO_MANIFEST_DIR"),
  "/../../../build/fixtures/seed-documents/complex/03-operations-runbook-fixture.md"
));
const FOOTNOTE_FIXTURE: &str = include_str!(concat!(
  env!("CARGO_MANIFEST_DIR"),
  "/../../../build/fixtures/markdown/obsidian-vault/Structured footnotes.md"
));
const FOOTNOTE_IMAGE: &[u8] = include_bytes!(concat!(
  env!("CARGO_MANIFEST_DIR"),
  "/../../../build/fixtures/markdown/obsidian-vault/media/pixel.svg"
));

fn assert_parent_local_targets(payload: &[u8]) {
  use yrs::{Array, Map, Text, Transact, updates::decoder::Decode};
  let doc = yrs::Doc::new();
  let blocks = doc.get_or_insert_map("blocks");
  doc
    .transact_mut()
    .apply_update(yrs::Update::decode_v1(payload).unwrap())
    .unwrap();
  let txn = doc.transact();
  let definitions = blocks
    .iter(&txn)
    .filter_map(|(id, value)| {
      let yrs::Out::YMap(block) = value else { return None };
      if block
        .get(&txn, "sys:flavour")
        .map(|value| value.to_string(&txn))
        .as_deref()
        != Some("myoxus:footnote-definition")
      {
        return None;
      }
      let Some(yrs::Out::YArray(children)) = block.get(&txn, "sys:children") else {
        panic!("definition needs ordinary children")
      };
      assert!(children.len(&txn) > 0);
      Some(id.to_string())
    })
    .collect::<Vec<_>>();
  assert_eq!(definitions.len(), 2);
  let mut markers = Vec::new();
  for (_, value) in blocks.iter(&txn) {
    let yrs::Out::YMap(block) = value else { continue };
    let Some(yrs::Out::YText(text)) = block.get(&txn, "prop:text") else {
      continue;
    };
    for segment in text.diff(&txn, yrs::types::text::YChange::identity) {
      let Some(yrs::Any::Map(footnote)) = segment.attributes.as_deref().and_then(|attrs| attrs.get("footnote")) else {
        continue;
      };
      if let Some(yrs::Any::String(id)) = footnote.get("definitionId") {
        assert!(!footnote.contains_key("reference"));
        assert!(definitions.contains(&id.to_string()));
        markers.push(id.to_string());
      }
    }
  }
  assert_eq!(markers.len(), 3);
  assert_eq!(markers[0], markers[1], "repeated labels share the actual local block");
  assert_ne!(markers[1], markers[2]);
}

struct HarnessGitRepo {
  /// Authenticated remote state. Working-tree writes must never update this
  /// map before `push` succeeds.
  files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
  repo_path: Arc<Mutex<Option<PathBuf>>>,
  origin_url: Arc<Mutex<Option<String>>>,
  branch: Arc<Mutex<Option<String>>>,
  commit_counter: Arc<Mutex<u64>>,
  external_revision_counter: Arc<Mutex<u64>>,
  local_oid: Arc<Mutex<String>>,
  remote_oid: Arc<Mutex<String>>,
  clone_count: Arc<Mutex<u64>>,
  clone_failures_remaining: Arc<Mutex<u32>>,
  fetch_count: Arc<Mutex<u64>>,
  fetch_failures: Arc<Mutex<VecDeque<GitError>>>,
  source_probe_count: Arc<Mutex<u64>>,
  source_probe_failures: Arc<Mutex<VecDeque<GitError>>>,
  push_failures_remaining: Arc<Mutex<u32>>,
  push_moves_then_errors_remaining: Arc<Mutex<u32>>,
}

impl Default for HarnessGitRepo {
  fn default() -> Self {
    Self::with_files(&[])
  }
}

impl HarnessGitRepo {
  fn with_file(path: &str, bytes: &[u8]) -> Self {
    Self {
      files: Arc::new(Mutex::new(HashMap::from([(path.to_string(), bytes.to_vec())]))),
      repo_path: Arc::new(Mutex::new(None)),
      origin_url: Arc::new(Mutex::new(None)),
      branch: Arc::new(Mutex::new(None)),
      commit_counter: Arc::new(Mutex::new(0)),
      external_revision_counter: Arc::new(Mutex::new(0)),
      local_oid: Arc::new(Mutex::new("0".repeat(40))),
      remote_oid: Arc::new(Mutex::new("0".repeat(40))),
      clone_count: Arc::new(Mutex::new(0)),
      clone_failures_remaining: Arc::new(Mutex::new(0)),
      fetch_count: Arc::new(Mutex::new(0)),
      fetch_failures: Arc::new(Mutex::new(VecDeque::new())),
      source_probe_count: Arc::new(Mutex::new(0)),
      source_probe_failures: Arc::new(Mutex::new(VecDeque::new())),
      push_failures_remaining: Arc::new(Mutex::new(0)),
      push_moves_then_errors_remaining: Arc::new(Mutex::new(0)),
    }
  }

  fn with_files(files: &[(&str, &[u8])]) -> Self {
    Self {
      files: Arc::new(Mutex::new(
        files
          .iter()
          .map(|(path, bytes)| ((*path).to_string(), (*bytes).to_vec()))
          .collect(),
      )),
      repo_path: Arc::new(Mutex::new(None)),
      origin_url: Arc::new(Mutex::new(None)),
      branch: Arc::new(Mutex::new(None)),
      commit_counter: Arc::new(Mutex::new(0)),
      external_revision_counter: Arc::new(Mutex::new(0)),
      local_oid: Arc::new(Mutex::new("0".repeat(40))),
      remote_oid: Arc::new(Mutex::new("0".repeat(40))),
      clone_count: Arc::new(Mutex::new(0)),
      clone_failures_remaining: Arc::new(Mutex::new(0)),
      fetch_count: Arc::new(Mutex::new(0)),
      fetch_failures: Arc::new(Mutex::new(VecDeque::new())),
      source_probe_count: Arc::new(Mutex::new(0)),
      source_probe_failures: Arc::new(Mutex::new(VecDeque::new())),
      push_failures_remaining: Arc::new(Mutex::new(0)),
      push_moves_then_errors_remaining: Arc::new(Mutex::new(0)),
    }
  }

  fn clone_count(&self) -> u64 {
    *self.clone_count.lock().expect("clone count lock")
  }

  fn commit_count(&self) -> u64 {
    *self.commit_counter.lock().expect("commit counter lock")
  }

  fn fetch_count(&self) -> u64 {
    *self.fetch_count.lock().expect("fetch count lock")
  }

  fn source_probe_count(&self) -> u64 {
    *self.source_probe_count.lock().expect("source probe count lock")
  }

  fn fail_next_clones(self, count: u32) -> Self {
    *self.clone_failures_remaining.lock().expect("clone failure lock") = count;
    self
  }

  fn fail_next_fetch(&self, error: GitError) {
    self.fetch_failures.lock().expect("fetch failure lock").push_back(error);
  }

  fn fail_next_source_probe(&self, error: GitError) {
    self
      .source_probe_failures
      .lock()
      .expect("source probe failure lock")
      .push_back(error);
  }

  fn fail_next_pushes(self, count: u32) -> Self {
    *self.push_failures_remaining.lock().expect("push failure lock") = count;
    self
  }

  fn move_remote_then_fail_next_pushes(self, count: u32) -> Self {
    *self
      .push_moves_then_errors_remaining
      .lock()
      .expect("push move-then-error lock") = count;
    self
  }

  fn advance_external_remote(&self) {
    let mut revision = self.external_revision_counter.lock().expect("external revision lock");
    *revision += 1;
    *self.remote_oid.lock().expect("remote oid lock") = format!("e{:039x}", *revision);
  }

  fn remove_remote_file(&self, path: &str) {
    self.files.lock().expect("files lock").remove(path);
    self.advance_external_remote();
  }

  fn remote_text(&self, path: &str) -> Option<String> {
    self
      .files
      .lock()
      .expect("files lock")
      .get(path)
      .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
  }

  fn remote_bytes(&self, path: &str) -> Option<Vec<u8>> {
    self.files.lock().expect("files lock").get(path).cloned()
  }

  fn remote_oid(&self) -> String {
    self.remote_oid.lock().expect("remote oid lock").clone()
  }

  fn adopt_materialized_head_as_remote(&self, path: &Path) -> String {
    let oid = git2::Repository::open(path)
      .expect("open materialized harness repository")
      .head()
      .expect("materialized harness HEAD")
      .target()
      .expect("direct materialized harness HEAD")
      .to_string();
    *self.local_oid.lock().expect("local oid lock") = oid.clone();
    *self.remote_oid.lock().expect("remote oid lock") = oid.clone();
    oid
  }

  fn set_remote_file(&self, path: &str, bytes: &[u8]) {
    self
      .files
      .lock()
      .expect("files lock")
      .insert(path.to_string(), bytes.to_vec());
    self.advance_external_remote();
  }

  fn materialize(&self, path: &Path) -> Result<(), GitError> {
    std::fs::create_dir_all(path)?;
    let repo = if path.join(".git").is_dir() {
      git2::Repository::open(path).map_err(|error| GitError::Repository(format!("open harness repo: {error}")))?
    } else {
      git2::Repository::init(path).map_err(|error| GitError::Repository(format!("init harness repo: {error}")))?
    };
    for entry in std::fs::read_dir(path)? {
      let entry = entry?;
      if entry.file_name() == ".git" {
        continue;
      }
      let file_type = entry.file_type()?;
      if file_type.is_dir() {
        std::fs::remove_dir_all(entry.path())?;
      } else {
        std::fs::remove_file(entry.path())?;
      }
    }
    for (repo_path, bytes) in self.files.lock().expect("files lock").iter() {
      let full = path.join(repo_path);
      if let Some(parent) = full.parent() {
        std::fs::create_dir_all(parent)?;
      }
      std::fs::write(full, bytes)?;
    }
    let mut index = repo
      .index()
      .map_err(|error| GitError::Repository(format!("open harness index: {error}")))?;
    index
      .clear()
      .map_err(|error| GitError::Repository(format!("clear harness index: {error}")))?;
    index
      .add_all(["."], git2::IndexAddOption::DEFAULT, None)
      .map_err(|error| GitError::Repository(format!("stage harness worktree: {error}")))?;
    index
      .write()
      .map_err(|error| GitError::Repository(format!("write harness index: {error}")))?;
    let tree_oid = index
      .write_tree()
      .map_err(|error| GitError::Repository(format!("write harness tree: {error}")))?;
    let tree = repo
      .find_tree(tree_oid)
      .map_err(|error| GitError::Repository(format!("find harness tree: {error}")))?;
    let signature = git2::Signature::now("Myoxus Harness", "harness@myoxus.invalid")
      .map_err(|error| GitError::Internal(format!("create harness signature: {error}")))?;
    let parent = match repo.head() {
      Ok(head) => Some(
        head
          .peel_to_commit()
          .map_err(|error| GitError::Repository(format!("resolve harness parent commit: {error}")))?,
      ),
      Err(error) if matches!(error.code(), git2::ErrorCode::UnbornBranch | git2::ErrorCode::NotFound) => None,
      Err(error) => return Err(GitError::Repository(format!("read harness HEAD: {error}"))),
    };
    let parents = parent.iter().collect::<Vec<_>>();
    repo
      .commit(
        Some("HEAD"),
        &signature,
        &signature,
        "materialize remote fixture",
        &tree,
        &parents,
      )
      .map_err(|error| GitError::Repository(format!("commit harness tree: {error}")))?;
    *self.local_oid.lock().expect("local oid lock") = self.remote_oid.lock().expect("remote oid lock").clone();
    Ok(())
  }

  fn working_files(&self) -> Result<HashMap<String, Vec<u8>>, GitError> {
    fn collect(root: &Path, current: &Path, files: &mut HashMap<String, Vec<u8>>) -> Result<(), GitError> {
      for entry in std::fs::read_dir(current)? {
        let entry = entry?;
        if entry.file_name() == ".git" {
          continue;
        }
        let path = entry.path();
        if entry.file_type()?.is_dir() {
          collect(root, &path, files)?;
        } else {
          let relative = path
            .strip_prefix(root)
            .map_err(|error| GitError::Internal(format!("strip working-tree prefix: {error}")))?
            .to_string_lossy()
            .replace('\\', "/");
          files.insert(relative, std::fs::read(path)?);
        }
      }
      Ok(())
    }

    let root = self
      .repo_path
      .lock()
      .expect("repo path lock")
      .clone()
      .ok_or_else(|| GitError::Repository("repo not opened".to_string()))?;
    let mut files = HashMap::new();
    collect(&root, &root, &mut files)?;
    Ok(files)
  }
}

#[derive(Debug, PartialEq, Eq)]
struct MirrorRecoverySnapshot {
  head: String,
  index: Vec<(Vec<u8>, String, u16)>,
  files: HashMap<String, Vec<u8>>,
  stashes: Vec<(usize, String, String)>,
}

fn mirror_recovery_snapshot(git_repo: &HarnessGitRepo, repo_path: &Path) -> MirrorRecoverySnapshot {
  let mut repo = git2::Repository::open(repo_path).expect("open recovery mirror");
  let head = repo
    .head()
    .expect("recovery mirror HEAD")
    .target()
    .expect("direct recovery mirror HEAD")
    .to_string();
  let index = repo
    .index()
    .expect("recovery mirror index")
    .iter()
    .map(|entry| (entry.path.clone(), entry.id.to_string(), entry.flags))
    .collect();
  let mut stashes = Vec::new();
  repo
    .stash_foreach(|index, message, oid| {
      stashes.push((index, message.to_string(), oid.to_string()));
      true
    })
    .expect("enumerate recovery stashes");
  MirrorRecoverySnapshot {
    head,
    index,
    files: git_repo.working_files().expect("snapshot recovery working tree"),
    stashes,
  }
}

fn add_recovery_state(git_repo: &HarnessGitRepo, repo_path: &Path, tracked_path: &str) {
  git_repo.materialize(repo_path).expect("clean real harness repository");
  let mut repo = git2::Repository::open(repo_path).expect("open real harness repository");
  let signature = git2::Signature::now("Myoxus Recovery", "recovery@myoxus.invalid").expect("stash signature");

  std::fs::write(repo_path.join(tracked_path), b"pre-existing tracked stash state")
    .expect("write pre-existing tracked stash state");
  std::fs::write(repo_path.join("pre-existing-untracked.txt"), "pre-existing stash")
    .expect("write pre-existing untracked stash state");
  repo
    .stash_save(
      &signature,
      "pre-existing recovery stash",
      Some(git2::StashFlags::INCLUDE_UNTRACKED),
    )
    .expect("create pre-existing recovery stash");

  std::fs::write(repo_path.join(tracked_path), b"indexed tracked recovery state")
    .expect("write indexed recovery state");
  let mut index = repo.index().expect("open recovery index");
  index.add_path(Path::new(tracked_path)).expect("stage recovery state");
  index.write().expect("write recovery index");
  std::fs::write(repo_path.join("recovery-untracked.txt"), "untracked recovery state")
    .expect("write untracked recovery state");
}

#[tokio::test]
async fn runner_processes_git_markdown_partial_session_across_runs() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|error| error.into_inner());
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  cleanup_git_sync_policy(&pool).await;
  upsert_app_config(&pool, "git_sync.enabled", json!(true)).await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  use futures_util::FutureExt;
  let outcome = std::panic::AssertUnwindSafe(async {
    let app_config = AppConfig::load().expect("load app config");
    let store = SqlxGitSyncStore::new(pool.clone());
    let repo_dir = TempDir::new().expect("repo tempdir");
    let git_repo = HarnessGitRepo::with_files(&[
      ("content/a.md", b"# Alpha\n\nFirst partial document."),
      ("content/b.md", b"# Beta\n\nSecond partial document."),
    ]);
    let blob_storage = MemoryBlobStorage::default();
    let locks = locking::new_locks();
    let profile = create_test_profile(
      &pool,
      &store,
      &app_config,
      workspace_id,
      admin_id,
      "https://example.test/myoxus/partial-docs.git",
      None,
    )
    .await;
    let runner_config = RunnerConfig {
      overview_service: overview_state.workspace_overview_service(),
      repo_base_dir: repo_dir.path().join("repos"),
      crypto_key: app_config.crypto.private_key.clone(),
      min_free_disk_mb: 0,
      max_mirror_storage_mb: 0,
      max_docs_per_sync: 1,
      mime_validation_mode: "strict".to_string(),
      ..RunnerConfig::default()
    };

    let first_run_id = create_run(&store, &profile).await;
    let first = run_sync_with_git_repo(
      &pool,
      &runner_config,
      &locks,
      &blob_storage,
      &git_repo,
      profile.id,
      first_run_id,
    )
    .await
    .expect("first partial run");
    assert_eq!(first["status"], "Completed");
    assert_eq!(first["partial"], true);
    assert_eq!(first["partialHasMore"], true);
    assert_eq!(first["partialSelectedItems"], 1);
    assert_eq!(first["docsCreated"], 1);
    assert_eq!(first["partialSession"]["status"], "Open");
    assert_eq!(first["partialSession"]["totalItems"], 2);
    assert_eq!(first["partialSession"]["processedItems"], 1);

    let item_statuses: Vec<String> =
      sqlx::query_scalar("SELECT status FROM git_sync_partial_items WHERE profile_id = $1 ORDER BY sort_key")
        .bind(profile.id)
        .fetch_all(&pool)
        .await
        .expect("partial item statuses after first run");
    assert_eq!(
      item_statuses,
      vec!["Completed".to_string(), "Pending".to_string()],
      "first partial run must complete exactly one deterministic item"
    );

    let second_run_id = create_run(&store, &profile).await;
    let second = run_sync_with_git_repo(
      &pool,
      &runner_config,
      &locks,
      &blob_storage,
      &git_repo,
      profile.id,
      second_run_id,
    )
    .await
    .expect("second partial run");
    assert_eq!(second["status"], "Completed");
    assert_eq!(second["partial"], true);
    assert_eq!(second["partialHasMore"], false);
    assert_eq!(second["docsCreated"], 1);
    assert_eq!(second["partialSession"]["status"], "Completed");
    assert_eq!(second["partialSession"]["processedItems"], 2);
    assert_eq!(second["partialSession"]["failedItems"], 0);

    let open_sessions: i64 = sqlx::query_scalar(
      "SELECT COUNT(*)::bigint FROM git_sync_partial_sessions WHERE profile_id = $1 AND status = 'Open'",
    )
    .bind(profile.id)
    .fetch_one(&pool)
    .await
    .expect("open partial session count");
    assert_eq!(open_sessions, 0, "second run must close the partial session");

    let bindings: i64 = sqlx::query_scalar(
      "SELECT COUNT(*)::bigint FROM git_sync_document_bindings WHERE profile_id = $1 AND tombstone = false",
    )
    .bind(profile.id)
    .fetch_one(&pool)
    .await
    .expect("doc binding count");
    assert_eq!(bindings, 2, "both markdown files must be bound after two partial runs");

    let before: Vec<(Uuid, String)> = sqlx::query_as(
      "SELECT doc_id,repo_path FROM git_sync_document_bindings WHERE profile_id=$1 AND NOT tombstone ORDER BY doc_id",
    )
    .bind(profile.id)
    .fetch_all(&pool)
    .await
    .unwrap();
    for (index, (id, _)) in before.iter().enumerate() {
      update_myoxus_doc(
        &pool,
        workspace_id,
        *id,
        &format!("Renamed {index}"),
        "Current native body.",
      )
      .await;
    }
    seed_myoxus_doc(
      &pool,
      workspace_id,
      admin_id,
      "Pending new file",
      "Only link after materialization.",
    )
    .await;
    let mut verified_retained = false;
    for _ in 0..3 {
      let id = create_run(&store, &profile).await;
      let batch = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &git_repo, profile.id, id)
        .await
        .expect("outbound partial path change");
      let manifest: export::GitSyncManifest =
        serde_json::from_slice(&git_repo.remote_bytes(export::GIT_SYNC_MANIFEST_PATH).unwrap()).unwrap();
      assert!(
        manifest
          .documents
          .iter()
          .all(|doc| git_repo.remote_bytes(&doc.repo_path).is_some()),
        "partial manifest cannot advertise future files"
      );
      if !verified_retained {
        assert!(
          before.iter().any(|(id, path)| manifest
            .documents
            .iter()
            .any(|doc| doc.doc_id == *id && doc.repo_path == *path)),
          "pending moves keep verified existing paths"
        );
        verified_retained = true;
      }
      let root = git_repo.remote_text(&manifest.overview.unwrap().repo_path).unwrap();
      for document in manifest.documents {
        assert!(
          root.contains(&format!("({})", document.repo_path.strip_prefix("content/").unwrap())),
          "register must consume the same final map"
        );
      }
      if batch["partialHasMore"] == false {
        break;
      }
    }
  })
  .catch_unwind()
  .await;
  cleanup_git_sync_policy(&pool).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
  outcome.expect("partial projection after fixture cleanup");
}

#[tokio::test]
async fn runner_pushes_updates_and_deletes_myoxus_docs_to_git() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  cleanup_git_sync_policy(&pool).await;
  upsert_app_config(&pool, "git_sync.enabled", json!(true)).await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  use futures_util::FutureExt;
  let outcome = std::panic::AssertUnwindSafe(async {
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let git_repo = HarnessGitRepo::default();
  let blob_storage = MemoryBlobStorage::default();
  let locks = locking::new_locks();
  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/doc-push.git",
    None,
  )
  .await;
  let runner_config = RunnerConfig {
    overview_service: overview_state.workspace_overview_service(),
    repo_base_dir: repo_dir.path().join("repos"),
    crypto_key: app_config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    mime_validation_mode: "strict".to_string(),
    ..RunnerConfig::default()
  };

  let doc_id = seed_myoxus_doc(&pool, workspace_id, admin_id, "Myoxus Alpha", MARKDOWN_BREADTH_FIXTURE).await;
  let external_id = "RunnerNanoPlacement8kR";
  sqlx::query("UPDATE docs SET external_id = $2 WHERE id = $1")
    .bind(doc_id)
    .bind(external_id)
    .execute(&pool)
    .await
    .expect("assign NanoID-shaped external document key");
  let organizer = OrganizerService::new(DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))));
  let folder_ids = ["operations", "platform", "services", "sync", "procedures"];
  let folder_names = ["Operations", "Platform", "Services", "Sync", "Procedures"];
  for index in 0..folder_ids.len() {
    organizer
      .create_folder(
        workspace_id,
        CreateOrganizerFolder {
          id: folder_ids[index].to_string(),
          parent_id: index.checked_sub(1).map(|parent| folder_ids[parent].to_string()),
          name: folder_names[index].to_string(),
          index: Some("a0".to_string()),
        },
      )
      .await
      .expect("create organizer hierarchy");
  }
  organizer
    .create_folder(
      workspace_id,
      CreateOrganizerFolder {
        id: "empty-reference".to_string(),
        parent_id: Some("operations".to_string()),
        name: "Empty reference".to_string(),
        index: Some("a1".to_string()),
      },
    )
    .await
    .expect("create empty organizer folder");
  organizer
    .create_link(
      workspace_id,
      CreateOrganizerLink {
        id: "myoxus-alpha-link".to_string(),
        parent_id: "procedures".to_string(),
        link_type: OrganizerLinkType::Doc,
        target_id: external_id.to_string(),
        target_workspace_id: None,
        index: Some("a0".to_string()),
      },
    )
    .await
    .expect("link document into organizer hierarchy");

  let first_run_id = create_run(&store, &profile).await;
  let first = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    first_run_id,
  )
  .await
  .expect("create-in-git run");
  assert_eq!(first["status"], "Completed");
  assert_eq!(first["docsCreated"], 1, "first run must export the new Myoxus doc");
  let (binding_id, bound_doc_id, sync_id, repo_path) = active_doc_binding(&pool, profile.id).await;
  assert_eq!(bound_doc_id, doc_id);
  assert_eq!(
    repo_path,
    "content/operations/platform/services/sync/procedures/myoxus-alpha.md"
  );
  let exported = git_repo.remote_text(&repo_path).expect("exported markdown");
  for expected in [
    "# Operations Runbook Fixture",
    "## Scope",
    "### Incident Overview",
    "#### Severity Definitions",
    "##### Severity Notes",
    "###### Severity Leaf",
    "**confirmed regression**",
    "*suspected regression*",
    "`servedBundleHash`",
    "[API](https://example.test/api)",
    "literal \\*marker\\* and A \\| B",
    "A soft line break normalizes to a space, while this hard break\\\nalso normalizes without losing either side.",
    "> Keep the incident channel factual; quote verified observations and preserve literal Markdown punctuation in exported evidence.",
    "1. Create a narrow patch.",
    "   1. Keep unrelated changes out.",
    "- [ ] Confirm the impacted workspace.",
    "- [x] Record the verified outcome.",
    "  - [ ] Link the nested follow-up evidence.",
    "| Severity | Description | Response Target | Evidence |",
    "| :--- | :---: | ---: | --- |",
    "| SEV-4 |  | Planned | Minor copy mismatch |",
    "| Unaligned | Empty | Rich |",
    "| Plain |  | **bold** and `code` |",
    "```bash\nbuild/scripts/server/stack-status.sh",
    "```mermaid\ngraph TD\n    Observe --> Diagnose\n    Diagnose --> Verify\n```",
    "data:image/svg+xml",
    "data:image/png;base64",
    "![Repository diagram](assets/runbook-diagram.svg)",
  ] {
    assert!(
      exported.contains(expected),
      "missing `{expected}` in Git export:\n{exported}"
    );
  }
  assert!(
    !exported.contains("- [ ] Remove accidental local CSS"),
    "bullets must not become unchecked tasks:\n{exported}"
  );
  assert!(
    !exported.contains("- [ ] Create a narrow patch"),
    "numbered items must not become unchecked tasks:\n{exported}"
  );
  assert!(
    exported.contains(&format!("sync_id: {sync_id}")),
    "exported markdown must carry the durable sync id"
  );
  let manifest: serde_json::Value = serde_json::from_str(
    &git_repo
      .remote_text(export::GIT_SYNC_MANIFEST_PATH)
      .expect("Git Sync manifest"),
  )
  .expect("valid Git Sync manifest");
  let manifest_document = manifest["documents"]
    .as_array()
    .expect("manifest documents")
    .iter()
    .find(|document| document["docId"] == doc_id.to_string())
    .expect("NanoID-linked document manifest entry");
  assert_eq!(manifest_document["organizerEntryId"], "myoxus-alpha-link");
  assert_eq!(
    manifest_document["organizerFolderIds"],
    json!(["operations", "platform", "services", "sync", "procedures"])
  );
  assert_eq!(manifest_document["repoPath"], repo_path);
  assert!(
    manifest["folders"]
      .as_array()
      .expect("manifest folders")
      .iter()
      .any(|folder| folder["path"] == json!(["Operations", "Empty reference"])),
    "empty organizer folders must remain represented in the manifest"
  );

  let root_path = manifest["overview"]["repoPath"].as_str().expect("workspace output");
  let root = git_repo.remote_text(root_path).expect("workspace README");
  assert!(root.contains("operations/platform/services/sync/procedures/myoxus-alpha.md"));
  assert!(manifest["folders"].as_array().unwrap().iter().all(|folder|folder["overview"]["repoPath"].as_str().is_some()));
  // The consuming runner must reject derived ownership before document/file
  // execution, not merely expose a validator which no caller uses.
  let original_manifest = git_repo.remote_bytes(export::GIT_SYNC_MANIFEST_PATH).unwrap();
  let mut colliding_manifest = manifest.clone();
  colliding_manifest["overview"] = json!({ "repoPath": repo_path, "contentHash": content_hash("derived") });
  git_repo.files.lock().unwrap().insert(export::GIT_SYNC_MANIFEST_PATH.into(), serde_json::to_vec(&colliding_manifest).unwrap());
  git_repo.advance_external_remote();
  let commits_before = git_repo.commit_count();
  let invalid_run_id = create_run(&store, &profile).await;
  let invalid = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &git_repo, profile.id, invalid_run_id)
    .await.expect_err("colliding derived ownership must fail before Git writes");
  assert!(matches!(invalid, myoxus_api::git_sync_engine::error::SyncError::Permanent { phase: "overview_preflight", .. }));
  assert_eq!(git_repo.commit_count(), commits_before);
  git_repo.files.lock().unwrap().insert(export::GIT_SYNC_MANIFEST_PATH.into(), original_manifest);
  git_repo.advance_external_remote();

  let marker = myoxus_application::workspace_overview::markdown::GIT_OVERVIEW_MARKER;
  let derived_path = manifest["overview"]["repoPath"].as_str().expect("native workspace overview path");
  let owned_manifest = manifest.clone();
  git_repo.files.lock().unwrap().insert(export::GIT_SYNC_MANIFEST_PATH.into(), serde_json::to_vec(&owned_manifest).unwrap());
  let mut pull_profile = profile.clone();
  pull_profile.sync_direction = SyncDirection::GitToMyoxus;
  store.update_profile(&pull_profile).await.expect("select actual inbound-only profile policy");
  for bytes in [Some(b"manually edited derived page".to_vec()),None] {
    if let Some(bytes) = bytes { git_repo.files.lock().unwrap().insert(derived_path.into(),bytes); }
    else { git_repo.files.lock().unwrap().remove(derived_path); }
    git_repo.advance_external_remote();
    let before = git_repo.commit_count();
    let pull_id = create_run(&store,&pull_profile).await;
    let pulled = run_sync_with_git_repo(&pool,&runner_config,&locks,&blob_storage,&git_repo,profile.id,pull_id).await.expect("known derived edit/deletion must not import");
    assert_eq!(pulled["docsCreated"],0);
    assert_eq!(pulled["docsUpdated"],0);
    assert_eq!(pulled["docsDeleted"],0);
    assert_eq!(git_repo.commit_count(),before,"inbound-only cannot regenerate derived bytes");
    assert_eq!(git_repo.remote_bytes(export::GIT_SYNC_MANIFEST_PATH).unwrap(),serde_json::to_vec(&owned_manifest).unwrap());
    let count:i64 = sqlx::query_scalar("SELECT count(*) FROM git_sync_document_bindings WHERE profile_id=$1 AND NOT tombstone").bind(profile.id).fetch_one(&pool).await.unwrap();
    assert_eq!(count,1,"no derived document binding");
  }
  store.update_profile(&profile).await.expect("restore bidirectional profile policy");
  git_repo.files.lock().unwrap().insert(export::GIT_SYNC_MANIFEST_PATH.into(),serde_json::to_vec(&manifest).unwrap());
  for unknown_path in ["content/copied-overview.md","content/copied-overview.txt"] {
    git_repo.files.lock().unwrap().insert(unknown_path.into(),marker.as_bytes().to_vec());
    git_repo.advance_external_remote();
    let before = git_repo.commit_count();
    let id = create_run(&store,&profile).await;
    let error = run_sync_with_git_repo(&pool,&runner_config,&locks,&blob_storage,&git_repo,profile.id,id).await.expect_err("unknown marked output must fail before identities or writes");
    assert!(matches!(error,myoxus_api::git_sync_engine::error::SyncError::Permanent{phase:"overview_preflight",..}));
    assert_eq!(git_repo.commit_count(),before);
    git_repo.files.lock().unwrap().remove(unknown_path);
  }
  git_repo.advance_external_remote();

  let native_lists = base64::engine::general_purpose::STANDARD
    .decode(
      include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../build/fixtures/seed-documents/complex/native-yjs-list-fidelity.b64"
      ))
      .trim(),
    )
    .expect("decode native Yjs list fixture");
  sqlx::query(
    "UPDATE doc_snapshots
     SET payload = $3, last_sequence = last_sequence + 1, updated_at = now()
     WHERE workspace_id = $1 AND doc_id = $2",
  )
  .bind(workspace_id)
  .bind(doc_id)
  .bind(native_lists)
  .execute(&pool)
  .await
  .expect("install native list fixture");
  let native_run_id = create_run(&store, &profile).await;
  let native = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    native_run_id,
  )
  .await
  .expect("native-list Git run");
  assert_eq!(native["docsUpdated"], 1);
  let (_, _, _, native_repo_path) = active_doc_binding(&pool, profile.id).await;
  let native_file = git_repo
    .remote_text(&native_repo_path)
    .expect("native list Git projection");
  let (_, native_body) = export::split_markdown_file(&native_file);
  assert_eq!(
    native_body.trim(),
    concat!(
      "- Bullet absent\n",
      "  - Bullet false\n",
      "- Bullet true\n",
      "1. Numbered absent\n",
      "   1. Numbered false\n",
      "1. Numbered true\n",
      "- [ ] Open\n",
      "  - [x] Nested done\n",
      "- [x] Done",
    ),
    "Git must use list type, not the presence or value of checked"
  );

  let mut native_mermaid = yjs::YjsDocumentBuilder::new("Myoxus Alpha");
  native_mermaid.push_mermaid("graph TD\n  Observe --> Verify\n``` embedded", "", "");
  sqlx::query(
    "UPDATE doc_snapshots
     SET payload = $3, last_sequence = last_sequence + 1, updated_at = now()
     WHERE workspace_id = $1 AND doc_id = $2",
  )
  .bind(workspace_id)
  .bind(doc_id)
  .bind(native_mermaid.encode())
  .execute(&pool)
  .await
  .expect("install native Mermaid fixture");
  let mermaid_run_id = create_run(&store, &profile).await;
  let mermaid = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    mermaid_run_id,
  )
  .await
  .expect("native-Mermaid Git run");
  assert_eq!(mermaid["docsUpdated"], 1);
  let (_, _, _, mermaid_repo_path) = active_doc_binding(&pool, profile.id).await;
  let mermaid_file = git_repo
    .remote_text(&mermaid_repo_path)
    .expect("native Mermaid Git projection");
  let (_, mermaid_body) = export::split_markdown_file(&mermaid_file);
  assert!(
    mermaid_body.contains("````mermaid\ngraph TD\n  Observe --> Verify\n``` embedded\n````"),
    "Git must export native Mermaid source through a safe fence: {mermaid_body}"
  );

  update_myoxus_doc(
    &pool,
    workspace_id,
    doc_id,
    "Myoxus Alpha",
    "# Myoxus Alpha\n\nUpdated Myoxus body.",
  )
  .await;
  organizer
    .update_folder(
      workspace_id,
      "sync",
      UpdateOrganizerFolder {
        name: Some("Git synchronization".to_string()),
        ..UpdateOrganizerFolder::default()
      },
    )
    .await
    .expect("rename organizer folder");
  let second_run_id = create_run(&store, &profile).await;
  let second = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    second_run_id,
  )
  .await
  .expect("push-to-git run");
  assert_eq!(second["status"], "Completed");
  assert_eq!(
    second["docsUpdated"], 1,
    "second run must push the changed Myoxus state at its renamed organizer path"
  );
  let renamed_repo_path = "content/operations/platform/services/git-synchronization/procedures/myoxus-alpha.md";
  assert!(
    git_repo.remote_text(&native_repo_path).is_none(),
    "organizer rename must remove the obsolete Git path"
  );
  let exported = git_repo
    .remote_text(renamed_repo_path)
    .expect("updated markdown at renamed path");
  assert!(
    exported.contains("Updated Myoxus body."),
    "updated export must overwrite the Git markdown body: {exported}"
  );

  let tags = overview_state.workspace_tag_service().expect("native tags");
  let tag = tags.create_tag(admin_id,workspace_id,"Git register | label","blue",None).await.expect("create native tag");
  tags.set_document_tags(admin_id,workspace_id,doc_id,&[tag.id]).await.expect("assign native tag");
  let before_metadata = git_repo.commit_count();
  let metadata_id = create_run(&store,&profile).await;
  let metadata = run_sync_with_git_repo(&pool,&runner_config,&locks,&blob_storage,&git_repo,profile.id,metadata_id).await.expect("metadata-only projection");
  assert_eq!(metadata["docsUpdated"],0);
  assert_eq!(git_repo.commit_count(),before_metadata+1);
  assert_eq!(git_repo.remote_text(renamed_repo_path).as_deref(),Some(exported.as_str()),"metadata-only projection preserves ordinary bytes");
  let current:serde_json::Value = serde_json::from_slice(&git_repo.remote_bytes(export::GIT_SYNC_MANIFEST_PATH).unwrap()).unwrap();
  assert!(git_repo.remote_text(current["overview"]["repoPath"].as_str().unwrap()).unwrap().contains(r"Git register \| label"));
  let commits_before_unchanged_run = git_repo.commit_count();
  let unchanged_run_id = create_run(&store, &profile).await;
  let unchanged = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    unchanged_run_id,
  )
  .await
  .expect("unchanged run");
  assert_eq!(unchanged["status"], "Completed");
  assert_eq!(unchanged["docsCreated"], 0);
  assert_eq!(unchanged["docsUpdated"], 0);
  assert_eq!(unchanged["docsDeleted"], 0);
  assert_eq!(
    git_repo.commit_count(),
    commits_before_unchanged_run,
    "an unchanged state must not create a Git commit"
  );

  soft_delete_doc(&pool, workspace_id, doc_id).await;
  let delete_run_id = create_run(&store, &profile).await;
  let deleted = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    delete_run_id,
  )
  .await
  .expect("delete-in-git run");
  assert_eq!(deleted["status"], "Completed");
  assert_eq!(
    deleted["docsDeleted"], 1,
    "delete run must remove the Git file for the soft-deleted doc"
  );
  assert!(
    git_repo.remote_text(renamed_repo_path).is_none(),
    "soft-deleted Myoxus doc must remove the bound Git markdown file"
  );
  let tombstoned: bool = sqlx::query_scalar("SELECT tombstone FROM git_sync_document_bindings WHERE id = $1")
    .bind(binding_id)
    .fetch_one(&pool)
    .await
    .expect("binding tombstone");
  assert!(tombstoned, "DeleteInGit must tombstone the document binding");
  // Exercise an exact old derived destination, including a safely retained
  // lower-case README path, becoming a new ordinary document's destination.
  let mut old:serde_json::Value = serde_json::from_slice(&git_repo.remote_bytes(export::GIT_SYNC_MANIFEST_PATH).unwrap()).unwrap();
  let old_path = old["overview"]["repoPath"].as_str().unwrap().to_string();
  let bytes = git_repo.files.lock().unwrap().remove(&old_path).unwrap();
  git_repo.files.lock().unwrap().insert("content/readme.md".into(),bytes);
  old["overview"]["repoPath"] = json!("content/readme.md");
  git_repo.files.lock().unwrap().insert(export::GIT_SYNC_MANIFEST_PATH.into(),serde_json::to_vec(&old).unwrap());
  git_repo.advance_external_remote();
  let readme_id = seed_myoxus_doc(&pool,workspace_id,admin_id,"README","Ordinary README wins its native path.").await;
  let handover_id = create_run(&store,&profile).await;
  let handover = run_sync_with_git_repo(&pool,&runner_config,&locks,&blob_storage,&git_repo,profile.id,handover_id).await.expect("derived path handover");
  assert_eq!(handover["docsCreated"],1);
  let final_manifest:export::GitSyncManifest = serde_json::from_slice(&git_repo.remote_bytes(export::GIT_SYNC_MANIFEST_PATH).unwrap()).unwrap();
  let ordinary = final_manifest.documents.iter().find(|doc|doc.doc_id==readme_id).unwrap();
  assert_eq!(ordinary.repo_path,"content/readme.md");
  assert!(git_repo.remote_text(&ordinary.repo_path).unwrap().contains("Ordinary README wins"));
  let root = final_manifest.overview.unwrap();
  assert_ne!(root.repo_path.to_lowercase(),ordinary.repo_path);
  let rendered = git_repo.remote_text(&root.repo_path).unwrap();
  assert!(rendered.contains("[README](readme.md)"));
  assert_eq!(root.content_hash,content_hash(&rendered));

  }).catch_unwind().await;
  cleanup_git_sync_policy(&pool).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
  outcome.expect("runner projection contract after fixture cleanup");
}

#[tokio::test]
async fn runner_reprojects_referrers_after_a_linked_document_moves() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|error| error.into_inner());
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  cleanup_git_sync_policy(&pool).await;
  upsert_app_config(&pool, "git_sync.enabled", json!(true)).await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let git_repo = HarnessGitRepo::default();
  let blob_storage = MemoryBlobStorage::default();
  let locks = locking::new_locks();
  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/document-links.git",
    None,
  )
  .await;
  let mut runner_config = RunnerConfig {
    overview_service: overview_state.workspace_overview_service(),
    repo_base_dir: repo_dir.path().join("repos"),
    crypto_key: app_config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    mime_validation_mode: "strict".to_string(),
    parallel_conversion_threshold: 1,
    ..RunnerConfig::default()
  };

  let source_id = seed_myoxus_doc(&pool, workspace_id, admin_id, "Source", "placeholder").await;
  let target_id = seed_myoxus_doc(&pool, workspace_id, admin_id, "Target", "target body").await;
  let unrelated_id = seed_myoxus_doc(&pool, workspace_id, admin_id, "Unrelated", "unrelated body").await;
  let source_external_id = "RunnerReferenceSource1";
  let target_external_id = "RunnerReferenceTarget1";
  for (doc_id, external_id) in [
    (source_id, source_external_id),
    (target_id, target_external_id),
    (unrelated_id, "RunnerReferenceUnrelated1"),
  ] {
    sqlx::query("UPDATE docs SET external_id = $2 WHERE id = $1")
      .bind(doc_id)
      .bind(external_id)
      .execute(&pool)
      .await
      .expect("assign external document key");
  }

  let mut source_builder = yjs::YjsDocumentBuilder::new("Source");
  let mut reference_segment = yjs::YjsTextSegment::plain(" ");
  reference_segment.reference = Some(yjs::MarkdownDocumentReference {
    page_id: target_external_id.to_string(),
    title: Some("Stable alias".to_string()),
    description: None,
    params: None,
  });
  source_builder.push_paragraph(&[reference_segment]);
  sqlx::query(
    "UPDATE doc_snapshots
     SET payload = $3, last_sequence = last_sequence + 1, updated_at = now()
     WHERE workspace_id = $1 AND doc_id = $2",
  )
  .bind(workspace_id)
  .bind(source_id)
  .bind(source_builder.encode())
  .execute(&pool)
  .await
  .expect("install native document reference");

  let mut subset = loader::load_myoxus_docs(&pool, workspace_id)
    .await
    .expect("load authorized reference inventory");
  subset.docs.retain(|document| document.doc_id == source_id);
  subset.docs[0].planned_repo_path = Some("content/source.md".to_string());
  let projection_ids = std::collections::HashSet::from([source_id]);
  let (captured, selected) = loader::capture_myoxus_docs_in_path_plan(
    &pool,
    workspace_id,
    "https://myoxus.test",
    &subset.docs,
    &subset.reference_documents,
    &subset.reference_external_ids,
    &projection_ids,
  )
  .await
  .expect("capture native projection");
  let (subset_failures, subset_failed_ids, _, _) = loader::project_myoxus_docs_in_path_plan(
    &mut subset.docs,
    &subset.reference_external_ids,
    captured,
    &selected,
    10,
    &std::collections::HashMap::new(),
  )
  .await
  .expect("project subset with omitted authorized target");
  assert_eq!((subset_failures, subset_failed_ids), (0, Vec::new()));
  let subset_source = subset.docs[0].markdown.as_deref().expect("subset source projection");
  assert!(
    subset_source.contains(&format!(
      "[Stable alias](https://myoxus.test/workspace/{workspace_id}/{target_external_id})"
    )),
    "an authorized target outside the Git payload subset needs its canonical link: {subset_source}"
  );
  assert_eq!(
    subset.docs.len(),
    1,
    "link resolution must not expand the Git payload subset"
  );

  let organizer = OrganizerService::new(DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))));
  for (folder_id, name) in [("source-folder", "Source folder"), ("target-folder", "Target folder")] {
    organizer
      .create_folder(
        workspace_id,
        CreateOrganizerFolder {
          id: folder_id.to_string(),
          parent_id: None,
          name: name.to_string(),
          index: Some("a0".to_string()),
        },
      )
      .await
      .expect("create document folder");
  }
  for (link_id, parent_id, target_id) in [
    ("source-link", "source-folder", source_external_id),
    ("target-link", "target-folder", target_external_id),
  ] {
    organizer
      .create_link(
        workspace_id,
        CreateOrganizerLink {
          id: link_id.to_string(),
          parent_id: parent_id.to_string(),
          link_type: OrganizerLinkType::Doc,
          target_id: target_id.to_string(),
          target_workspace_id: None,
          index: Some("a0".to_string()),
        },
      )
      .await
      .expect("create document organizer link");
  }

  let first_run_id = create_run(&store, &profile).await;
  let first = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    first_run_id,
  )
  .await
  .expect("initial document-reference export");
  assert_eq!(first["docsCreated"], 3);
  assert_eq!(first["projectedDocumentPayloads"], 3);
  assert_eq!(first["documentProjectionConcurrency"], 3);
  assert_eq!(first["documentReferenceInventories"], 1);
  let source_path = "content/source-folder/source.md";
  let first_source = git_repo.remote_text(source_path).expect("source projection");
  assert!(
    first_source.contains("[Stable alias](../target-folder/target.md)"),
    "Git export must use the final relative target path: {first_source}"
  );
  let first_hash: String =
    sqlx::query_scalar("SELECT content_hash FROM git_sync_document_bindings WHERE profile_id = $1 AND doc_id = $2")
      .bind(profile.id)
      .bind(source_id)
      .fetch_one(&pool)
      .await
      .expect("source binding hash");

  let graph_inventory = loader::load_myoxus_docs(&pool, workspace_id)
    .await
    .expect("load graph freshness inventory");
  for doc_id in [source_id, target_id, unrelated_id] {
    let updated_at = graph_inventory.effective_updated_at[&doc_id];
    sqlx::query(
      "INSERT INTO document_graph_index_state
         (workspace_id, doc_id, source_updated_at, indexed_at, stale_state, occurrence_count)
       VALUES ($1, $2, $3, now(), 'current', $4)
       ON CONFLICT (workspace_id, doc_id) DO UPDATE
       SET source_updated_at = EXCLUDED.source_updated_at,
           indexed_at = EXCLUDED.indexed_at,
           stale_state = EXCLUDED.stale_state,
           occurrence_count = EXCLUDED.occurrence_count",
    )
    .bind(workspace_id)
    .bind(doc_id)
    .bind(updated_at)
    .bind(i32::from(doc_id == source_id))
    .execute(&pool)
    .await
    .expect("seed fresh document graph state");
  }
  sqlx::query(
    "INSERT INTO document_graph_occurrences
       (workspace_id, source_doc_id, source_block_id, raw_target_doc_id, target_doc_id,
        link_kind, params_key, target_state, source_updated_at)
     VALUES ($1, $2, 'reference-block', $3, $4, 'inline_reference', 'none', 'available', $5)",
  )
  .bind(workspace_id)
  .bind(source_id)
  .bind(target_external_id)
  .bind(target_id)
  .bind(graph_inventory.effective_updated_at[&source_id])
  .execute(&pool)
  .await
  .expect("seed source-to-target document graph edge");

  organizer
    .update_folder(
      workspace_id,
      "target-folder",
      UpdateOrganizerFolder {
        name: Some("Moved target".to_string()),
        ..UpdateOrganizerFolder::default()
      },
    )
    .await
    .expect("move target projection path");
  runner_config.max_docs_per_sync = 1;
  let move_run_id = create_run(&store, &profile).await;
  let moved = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    move_run_id,
  )
  .await
  .expect("target move export");
  assert_eq!(moved["docsUpdated"], 1);
  assert_eq!(moved["partial"], true);
  assert_eq!(moved["partialHasMore"], true);
  assert_eq!(moved["projectedDocumentPayloads"], 2);
  assert_eq!(moved["documentProjectionConcurrency"], 2);
  assert_eq!(moved["documentReferenceInventories"], 1);
  assert_eq!(moved["documentGraphDependenciesUsed"], true);
  let move_completion_run_id = create_run(&store, &profile).await;
  let move_completion = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    move_completion_run_id,
  )
  .await
  .expect("target move partial-session completion");
  assert_eq!(move_completion["docsUpdated"], 1);
  assert_eq!(move_completion["partial"], true);
  assert_eq!(move_completion["partialHasMore"], false);
  assert_eq!(move_completion["partialSession"]["status"], "Completed");
  assert_eq!(move_completion["projectedDocumentPayloads"], 1);
  assert_eq!(move_completion["documentProjectionConcurrency"], 1);
  assert_eq!(move_completion["documentReferenceInventories"], 1);
  let moved_source = git_repo.remote_text(source_path).expect("reprojected source");
  assert!(
    moved_source.contains("[Stable alias](../moved-target/target.md)"),
    "referrer must follow the moved final path: {moved_source}"
  );
  let moved_hash: String =
    sqlx::query_scalar("SELECT content_hash FROM git_sync_document_bindings WHERE profile_id = $1 AND doc_id = $2")
      .bind(profile.id)
      .bind(source_id)
      .fetch_one(&pool)
      .await
      .expect("moved source binding hash");
  assert_ne!(
    moved_hash, first_hash,
    "referrer hash must include the final relative link"
  );

  let commits_before_noop = git_repo.commit_count();
  let noop_run_id = create_run(&store, &profile).await;
  let noop = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    noop_run_id,
  )
  .await
  .expect("unchanged reference export");
  assert_eq!(noop["docsCreated"], 0);
  assert_eq!(noop["docsUpdated"], 0);
  assert_eq!(noop["docsDeleted"], 0);
  assert_eq!(noop["projectedDocumentPayloads"], 0);
  assert_eq!(noop["documentProjectionConcurrency"], 1);
  assert_eq!(noop["documentReferenceInventories"], 1);
  assert_eq!(git_repo.commit_count(), commits_before_noop);

  // Continue the same real runner journey with native selectors. A changed
  // source must not erase an export-only anchor used by an unchanged referrer.
  let target_binary = markdown_to_yjs(
    "Target",
    "# Über Größe\n\nRelease instruction\n\n- Check backup\n\nAdditional instruction\n",
  )
  .expect("current precise target body");
  let native_targets = yjs::markdown::markdown_native_targets(&target_binary).expect("current native tree");
  assert_eq!(native_targets.len(), 4);
  let native_source = |title: &str, targets: &[(&str, usize)]| {
    let mut builder = yjs::YjsDocumentBuilder::new(title);
    for (alias, index) in targets {
      let mut segment = yjs::YjsTextSegment::plain(" ");
      segment.reference = Some(yjs::MarkdownDocumentReference {
        page_id: target_external_id.to_string(),
        title: Some(alias.to_string()),
        description: None,
        params: Some(json!({"mode":"page", "blockIds":[native_targets[*index].block_id]})),
      });
      builder.push_paragraph(&[segment]);
    }
    builder.encode()
  };
  update_myoxus_payload(&pool, workspace_id, target_id, target_binary.clone()).await;
  update_myoxus_payload(
    &pool,
    workspace_id,
    source_id,
    native_source("Source", &[("Heading alias", 0), ("Instruction alias", 1)]),
  )
  .await;
  update_myoxus_payload(
    &pool,
    workspace_id,
    unrelated_id,
    native_source("Unrelated", &[("Backup alias", 2)]),
  )
  .await;
  runner_config.max_docs_per_sync = 100;
  let precise_run_id = create_run(&store, &profile).await;
  let precise = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    precise_run_id,
  )
  .await
  .expect("precise native target export");
  assert_eq!(precise["docsUpdated"], 3);
  assert_eq!(precise["projectedDocumentPayloads"], 3);
  assert_eq!(precise["documentReferenceInventories"], 1);
  let target_path = "content/moved-target/target.md";
  let anchor = |index: usize| format!("myoxus-{}", content_hash(&native_targets[index].block_id));
  let target_file = git_repo.remote_text(target_path).expect("actual prepared target file");
  for index in 0..3 {
    assert!(
      target_file.contains(&format!(" ^{}", anchor(index))),
      "the serialized target must own every linked anchor: {target_file}"
    );
  }
  assert!(
    !target_file.contains(&anchor(3)),
    "unreferenced blocks must not gain anchors"
  );
  let source_file = git_repo.remote_text(source_path).expect("precise source file");
  assert!(source_file.contains(&format!("[Heading alias](../moved-target/target.md#%5E{})", anchor(0))));
  assert!(source_file.contains(&format!(
    "[Instruction alias](../moved-target/target.md#%5E{})",
    anchor(1)
  )));
  let other_path = "content/unrelated.md";
  let unchanged_referrer = git_repo.remote_text(other_path).expect("second precise referrer");
  assert!(unchanged_referrer.contains(&format!("[Backup alias](moved-target/target.md#%5E{})", anchor(2))));

  let graph_service = myoxus_application::document_graph::DocumentGraphService::new(
    Arc::new(myoxus_infrastructure::document_graph::PgDocumentGraphRepository::new(
      pool.clone(),
    )),
    Arc::new(DocService::new(Arc::new(SqlxDocStore::new(pool.clone())))),
    Arc::new(myoxus_application::permission::PermissionService::new(
      auth_store.clone(),
    )),
    Arc::new(myoxus_application::document_metadata::DocumentMetadataService::new(
      Arc::new(myoxus_infrastructure::document_metadata::PgDocumentMetadataRepository::new(pool.clone())),
    )),
    None,
    None,
    None,
    myoxus_application::document_graph::DocumentGraphLimits::default(),
  );
  for id in [source_id, target_id, unrelated_id] {
    graph_service
      .reindex_document_now(workspace_id, id)
      .await
      .expect("index actual native references");
  }
  update_myoxus_payload(
    &pool,
    workspace_id,
    source_id,
    native_source(
      "Source",
      &[("Heading alias", 0), ("Instruction alias", 1), ("Additional alias", 3)],
    ),
  )
  .await;
  graph_service
    .reindex_document_now(workspace_id, source_id)
    .await
    .expect("refresh the changed referrer");
  let incremental_run_id = create_run(&store, &profile).await;
  let incremental = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    incremental_run_id,
  )
  .await
  .expect("incremental precise target export");
  assert_eq!(
    incremental["docsUpdated"], 2,
    "only changed source and newly anchored target need writes"
  );
  assert_eq!(
    incremental["projectedDocumentPayloads"], 3,
    "complete precise batch must retain other referrers' anchors"
  );
  assert_eq!(incremental["documentGraphDependenciesUsed"], true);
  assert_eq!(
    git_repo.remote_text(other_path).expect("unchanged referrer"),
    unchanged_referrer
  );
  let target_file = git_repo.remote_text(target_path).expect("updated prepared target");
  for index in 0..4 {
    assert!(target_file.contains(&format!(" ^{}", anchor(index))));
  }
  let live_target = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())))
    .load_full_doc(workspace_id, target_id)
    .await
    .expect("live target after both exports");
  assert_eq!(
    yjs::markdown::markdown_native_targets(&live_target).expect("unchanged live native tree"),
    native_targets,
    "export preparation must not write anchors into the live document"
  );

  let mut partial_inventory = loader::load_myoxus_docs(&pool, workspace_id)
    .await
    .expect("partial target inventory");
  let paths = HashMap::from([
    (source_id, source_path.to_string()),
    (target_id, target_path.to_string()),
    (unrelated_id, other_path.to_string()),
  ]);
  for doc in &mut partial_inventory.docs {
    doc.planned_repo_path = Some(paths[&doc.doc_id].clone());
  }
  let selection = loader::select_projection_doc_ids(
    &pool,
    workspace_id,
    &partial_inventory.docs,
    &partial_inventory.effective_updated_at,
    Some(Utc::now()),
    &paths.keys().copied().collect(),
    &paths,
    Some(&std::collections::HashSet::from([target_id])),
  )
  .await
  .expect("fresh graph protects anchors in a target-only partial batch");
  assert!(selection.used_fresh_document_graph);
  assert_eq!(
    selection.doc_ids,
    paths.keys().copied().collect::<std::collections::HashSet<_>>()
  );
  let commits_before_precise_noop = git_repo.commit_count();
  let precise_noop_id = create_run(&store, &profile).await;
  let precise_noop = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    precise_noop_id,
  )
  .await
  .expect("precise native reference noop");
  assert_eq!(precise_noop["docsUpdated"], 0);
  assert_eq!(precise_noop["projectedDocumentPayloads"], 0);
  assert_eq!(git_repo.commit_count(), commits_before_precise_noop);

  // A source-only remote edit must resolve generated export anchors against
  // the unchanged native target, whose persisted body has no source anchors.
  let edited_source = git_repo
    .remote_text(source_path)
    .expect("exported source before remote edit")
    .replace("Instruction alias", "Reviewed instruction");
  git_repo.set_remote_file(source_path, edited_source.as_bytes());
  let pull_id = create_run(&store, &profile).await;
  let pulled = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    pull_id,
  )
  .await
  .expect("source-only edit of generated anchor links");
  assert_eq!(pulled["docsUpdated"], 1);
  assert_eq!(pulled["conflictsFound"], 0);
  let service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
  let imported_source = service
    .load_full_doc(workspace_id, source_id)
    .await
    .expect("pulled source");
  let references = yjs::extract_document_references_from_yjs(&imported_source).expect("pulled exact references");
  for (alias, index) in [
    ("Heading alias", 0),
    ("Reviewed instruction", 1),
    ("Additional alias", 3),
  ] {
    let reference = references
      .occurrences
      .iter()
      .find(|reference| reference.params_json["title"] == alias)
      .unwrap_or_else(|| panic!("generated anchor link lost native identity: {alias}: {references:?}"));
    assert_eq!(reference.raw_target_doc_id, target_external_id);
    assert_eq!(
      reference.params_json["params"]["blockIds"],
      json!([native_targets[index].block_id])
    );
  }
  let target_after_pull = service
    .load_full_doc(workspace_id, target_id)
    .await
    .expect("unchanged target after pull");
  assert_eq!(
    yjs::markdown::markdown_native_targets(&target_after_pull).unwrap(),
    native_targets
  );
  assert_eq!(git_repo.remote_text(target_path).unwrap(), target_file);
  let commits_before_pull_noop = git_repo.commit_count();
  let pull_noop_id = create_run(&store, &profile).await;
  let pull_noop = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    pull_noop_id,
  )
  .await
  .expect("source-only native pull baseline is a noop");
  assert_eq!(pull_noop["docsUpdated"], 0);
  assert_eq!(pull_noop["conflictsFound"], 0);
  assert_eq!(git_repo.commit_count(), commits_before_pull_noop);

  cleanup_git_sync_policy(&pool).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn runner_imports_precise_forward_and_existing_targets_with_matching_persisted_baselines() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|error| error.into_inner());
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  cleanup_git_sync_policy(&pool).await;
  upsert_app_config(&pool, "git_sync.enabled", json!(true)).await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  use futures_util::FutureExt;
  let outcome = std::panic::AssertUnwindSafe(async {
  let app_config = AppConfig::load().expect("app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("isolated Git directory");
  let source = "[[target#^instruction|Instruction alias]]\n\n[Heading alias](target.md#%C3%9Cber%20Gr%C3%B6%C3%9Fe)\n\n[Local alias](#Local)\n\n## Local\n";
  let git_repo = HarnessGitRepo::with_files(&[
    ("content/source.md", source.as_bytes()),
    (
      "content/target.md",
      "# Über Größe\n\nRelease instruction ^instruction\n\n[[source|Source alias]]\n".as_bytes(),
    ),
  ]);
  let blob_storage = MemoryBlobStorage::default();
  let locks = locking::new_locks();
  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/precise-import.git",
    None,
  )
  .await;
  let config = RunnerConfig {
    overview_service: overview_state.workspace_overview_service(),
    repo_base_dir: repo_dir.path().join("repos"),
    crypto_key: app_config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    mime_validation_mode: "strict".into(),
    ..RunnerConfig::default()
  };
  let run_id = create_run(&store, &profile).await;
  let first = run_sync_with_git_repo(&pool, &config, &locks, &blob_storage, &git_repo, profile.id, run_id)
    .await
    .expect("atomic two-file native import");
  assert_eq!(first["docsCreated"], 2);
  assert_eq!(first["conflictsFound"], 0);
  let documents = loader::load_myoxus_docs(&pool, workspace_id)
    .await
    .expect("current imported documents");
  let by_title = documents
    .docs
    .iter()
    .map(|document| (document.title.as_str(), document.doc_id))
    .collect::<HashMap<_, _>>();
  let source_id = by_title["Source"];
  let target_id = by_title["Target"];
  let service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
  let target = service
    .load_full_doc(workspace_id, target_id)
    .await
    .expect("persisted target");
  let targets = yjs::markdown::markdown_native_targets(&target).expect("persisted target tree");
  let target_external_id = &documents.reference_external_ids[&target_id];
  let assert_source = |binary: &[u8], heading_alias: &str| {
    let source_targets = yjs::markdown::markdown_native_targets(binary).expect("persisted source tree");
    let references = yjs::extract_document_references_from_yjs(binary).expect("persisted native references");
    for (alias, external_id, tree, fragment) in [
      (
        "Instruction alias",
        target_external_id.as_str(),
        &targets,
        "^instruction",
      ),
      (heading_alias, target_external_id.as_str(), &targets, "Über Größe"),
      (
        "Local alias",
        documents.reference_external_ids[&source_id].as_str(),
        &source_targets,
        "Local",
      ),
    ] {
      let occurrence = references
        .occurrences
        .iter()
        .find(|reference| reference.params_json["title"] == alias)
        .unwrap_or_else(|| panic!("missing actual native reference {alias}: {references:?}"));
      let target = yjs::markdown::resolve_markdown_target(tree, fragment).expect("unique persisted native target");
      assert_eq!(occurrence.raw_target_doc_id, external_id);
      assert_eq!(occurrence.params_json["params"]["blockIds"], json!([target.block_id]));
    }
  };
  assert_source(
    &service
      .load_full_doc(workspace_id, source_id)
      .await
      .expect("imported source"),
    "Heading alias",
  );
  let mut projected = loader::load_myoxus_docs(&pool, workspace_id)
    .await
    .expect("independent persisted baseline read");
  for document in &mut projected.docs {
    document.planned_repo_path = Some(
      if document.doc_id == source_id {
        "content/source.md"
      } else {
        "content/target.md"
      }
      .into(),
    );
  }
  let projection_ids = projected.docs.iter().map(|document| document.doc_id).collect();
  let (captured, selected) = loader::capture_myoxus_docs_in_path_plan(
    &pool, workspace_id, &config.server_origin, &projected.docs,
    &projected.reference_documents, &projected.reference_external_ids, &projection_ids,
  ).await.expect("capture native projection");
  let (failures, failed_ids, _, _) = loader::project_myoxus_docs_in_path_plan(
    &mut projected.docs,
    &projected.reference_external_ids,
    captured,
    &selected,
    10,
    &std::collections::HashMap::new(),
  )
  .await
  .expect("actual future outbound projection");
  assert_eq!((failures, failed_ids), (0, Vec::new()));
  for document in projected.docs {
    let baseline: String = sqlx::query_scalar("SELECT b.baseline_content_hash FROM git_sync_document_bindings b WHERE b.baseline_content_hash IS NOT NULL AND b.profile_id = $1 AND b.doc_id = $2")
      .bind(profile.id).bind(document.doc_id).fetch_one(&pool).await.expect("persisted imported baseline");
    assert_eq!(
      document.content_hash.as_deref(),
      Some(baseline.as_str()),
      "baseline must describe the stored native body and exact target paths, not a fresh conversion of source Markdown"
    );
  }
  let before_manifest:serde_json::Value = serde_json::from_slice(&git_repo.remote_bytes(export::GIT_SYNC_MANIFEST_PATH).unwrap()).unwrap();
  let overview_path = before_manifest["overview"]["repoPath"].as_str().unwrap();
  let overview_before = git_repo.remote_text(overview_path);
  let commits_before_noop = git_repo.commit_count();
  let unchanged_id = create_run(&store, &profile).await;
  let unchanged = run_sync_with_git_repo(
    &pool,
    &config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    unchanged_id,
  )
  .await
  .expect("imported organizer identities converge without document changes");
  assert_eq!(unchanged["docsUpdated"], 0);
  assert_eq!(unchanged["conflictsFound"], 0);
  assert_eq!(
    git_repo.commit_count(),
    commits_before_noop,
    "first import manifest must already contain its newly published parent; overview before={overview_before:?}, after={:?}",git_repo.remote_text(overview_path)
  );
  assert_eq!(
    git_repo.remote_text("content/source.md").as_deref(),
    Some(source),
    "manifest convergence must not rewrite authored Markdown"
  );
  let converged_commit_count = git_repo.commit_count();
  let converged_id = create_run(&store, &profile).await;
  let converged = run_sync_with_git_repo(
    &pool,
    &config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    converged_id,
  )
  .await
  .expect("converged native import is a genuine noop");
  assert_eq!(converged["docsUpdated"], 0);
  assert_eq!(converged["conflictsFound"], 0);
  assert_eq!(git_repo.commit_count(), converged_commit_count);

  let updated = source.replace("Heading alias", "Current heading alias");
  git_repo.set_remote_file("content/source.md", updated.as_bytes());
  let pull_id = create_run(&store, &profile).await;
  let pulled = run_sync_with_git_repo(&pool, &config, &locks, &blob_storage, &git_repo, profile.id, pull_id)
    .await
    .expect("existing target lookup uses current native IDs");
  assert_eq!(pulled["docsUpdated"], 1);
  assert_eq!(pulled["conflictsFound"], 0);
  assert_source(
    &service
      .load_full_doc(workspace_id, source_id)
      .await
      .expect("replaced source"),
    "Current heading alias",
  );
  assert_eq!(
    yjs::markdown::markdown_native_targets(
      &service
        .load_full_doc(workspace_id, target_id)
        .await
        .expect("unchanged target")
    )
    .expect("unchanged native target tree"),
    targets
  );
  let commits_after_pull = git_repo.commit_count();
  let next_id = create_run(&store, &profile).await;
  let next = run_sync_with_git_repo(&pool, &config, &locks, &blob_storage, &git_repo, profile.id, next_id)
    .await
    .expect("unchanged reimport is a genuine noop");
  assert_eq!(
    (
      next["docsCreated"].as_i64(),
      next["docsUpdated"].as_i64(),
      next["docsDeleted"].as_i64()
    ),
    (Some(0), Some(0), Some(0))
  );
  assert_eq!(next["conflictsFound"], 0);
  assert_eq!(git_repo.commit_count(), commits_after_pull);
  }).catch_unwind().await;
  cleanup_git_sync_policy(&pool).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
  outcome.expect("precise import projection after fixture cleanup");
}

#[tokio::test]
async fn empty_document_materializes_and_second_run_is_exact_noop() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|error| error.into_inner());
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  cleanup_git_sync_policy(&pool).await;
  upsert_app_config(&pool, "git_sync.enabled", json!(true)).await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let git_repo = HarnessGitRepo::default();
  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/empty-document.git",
    None,
  )
  .await;
  let empty_doc_id = seed_doc_metadata_only(&pool, workspace_id, admin_id, "Empty document").await;
  let runner_config = RunnerConfig {
    overview_service: overview_state.workspace_overview_service(),
    repo_base_dir: repo_dir.path().join("repos"),
    crypto_key: app_config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    ..RunnerConfig::default()
  };

  let first_run_id = create_run(&store, &profile).await;
  let first = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locking::new_locks(),
    &MemoryBlobStorage::default(),
    &git_repo,
    profile.id,
    first_run_id,
  )
  .await
  .expect("empty-document outbound run");
  assert_eq!(first["status"], "Completed");
  assert_eq!(first["docsCreated"], 1);
  assert_eq!(git_repo.commit_count(), 1, "first materialization must commit once");

  let (binding_id, bound_doc_id, sync_id, repo_path) = active_doc_binding(&pool, profile.id).await;
  assert_eq!(bound_doc_id, empty_doc_id);
  assert_eq!(repo_path, "content/empty-document.md");
  let remote_file = git_repo.remote_text(&repo_path).expect("frontmatter-only remote file");
  let (frontmatter_yaml, body) = export::split_markdown_file(&remote_file);
  let frontmatter =
    export::ExportFrontmatter::from_yaml(&frontmatter_yaml.expect("empty document has canonical frontmatter"))
      .expect("valid empty-document frontmatter");
  assert_eq!(frontmatter.sync_id, sync_id);
  assert_eq!(frontmatter.doc_id, empty_doc_id);
  assert_eq!(frontmatter.workspace_id, workspace_id);
  assert_eq!(frontmatter.title, "Empty document");
  assert!(body.is_empty(), "empty document must have an empty Markdown body");

  let empty_hash = content_hash("");
  let binding_hash: Option<String> =
    sqlx::query_scalar("SELECT content_hash FROM git_sync_document_bindings WHERE id = $1")
      .bind(binding_id)
      .fetch_one(&pool)
      .await
      .expect("empty binding hash");
  assert_eq!(binding_hash.as_deref(), Some(empty_hash.as_str()));
  let baseline_hash: String = sqlx::query_scalar("SELECT baseline_content_hash AS content_hash FROM git_sync_document_bindings WHERE baseline_content_hash IS NOT NULL AND id = $1")
    .bind(binding_id)
    .fetch_one(&pool)
    .await
    .expect("empty baseline hash");
  assert_eq!(baseline_hash, empty_hash);
  let manifest: export::GitSyncManifest = serde_json::from_str(
    &git_repo
      .remote_text(export::GIT_SYNC_MANIFEST_PATH)
      .expect("Git Sync manifest"),
  )
  .expect("valid Git Sync manifest");
  let manifest_doc = manifest
    .documents
    .iter()
    .find(|document| document.doc_id == empty_doc_id)
    .expect("empty document manifest entry");
  assert_eq!(manifest_doc.repo_path, repo_path);
  assert_eq!(manifest_doc.content_hash, empty_hash);

  let commits_before_noop = git_repo.commit_count();
  let second_run_id = create_run(&store, &profile).await;
  let second = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locking::new_locks(),
    &MemoryBlobStorage::default(),
    &git_repo,
    profile.id,
    second_run_id,
  )
  .await
  .expect("unchanged empty-document run");
  assert_eq!(second["status"], "Completed");
  assert_eq!(second["docsCreated"], 0);
  assert_eq!(second["docsUpdated"], 0);
  assert_eq!(second["docsDeleted"], 0);
  assert_eq!(
    git_repo.commit_count(),
    commits_before_noop,
    "unchanged empty document must not create another commit"
  );

  cleanup_git_sync_policy(&pool).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn empty_document_contract_keeps_conversion_failure_before_git_mutation() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|error| error.into_inner());
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  cleanup_git_sync_policy(&pool).await;
  upsert_app_config(&pool, "git_sync.enabled", json!(true)).await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let git_repo = HarnessGitRepo::default();
  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/conversion-failure.git",
    None,
  )
  .await;
  let broken_doc_id = seed_doc_metadata_only(&pool, workspace_id, admin_id, "Broken document").await;
  sqlx::query(
    "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at)
     VALUES ($1, $2, $3, 1, now())",
  )
  .bind(broken_doc_id)
  .bind(workspace_id)
  .bind(vec![0xff_u8, 0xff, 0xff])
  .execute(&pool)
  .await
  .expect("insert invalid Yjs snapshot");

  let run_id = create_run(&store, &profile).await;
  let error = run_sync_with_git_repo(
    &pool,
    &RunnerConfig {
      overview_service: overview_state.workspace_overview_service(),
      repo_base_dir: repo_dir.path().join("repos"),
      crypto_key: app_config.crypto.private_key.clone(),
      min_free_disk_mb: 0,
      max_mirror_storage_mb: 0,
      ..RunnerConfig::default()
    },
    &locking::new_locks(),
    &MemoryBlobStorage::default(),
    &git_repo,
    profile.id,
    run_id,
  )
  .await
  .expect_err("invalid Yjs conversion must fail the run");
  assert!(!error.is_retryable(), "persisted conversion failure is permanent");
  assert_eq!(git_repo.commit_count(), 0, "conversion failure must precede commit");
  assert!(
    git_repo.remote_text(export::GIT_SYNC_MANIFEST_PATH).is_none(),
    "conversion failure must not publish a manifest"
  );
  let bindings: i64 =
    sqlx::query_scalar("SELECT COUNT(*)::bigint FROM git_sync_document_bindings WHERE profile_id = $1")
      .bind(profile.id)
      .fetch_one(&pool)
      .await
      .expect("binding count after conversion failure");
  assert_eq!(bindings, 0, "conversion failure must not create a binding");

  cleanup_git_sync_policy(&pool).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn unsupported_git_html_fails_before_document_or_repository_mutation() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|error| error.into_inner());
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  cleanup_git_sync_policy(&pool).await;
  upsert_app_config(&pool, "git_sync.enabled", json!(true)).await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let source = "# Valid heading\n\n<div data-secret='hidden'>unsupported</div>";
  let git_repo = HarnessGitRepo::with_file("content/unsupported.md", source.as_bytes());
  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/unsupported-html.git",
    None,
  )
  .await;
  let docs_before: i64 = sqlx::query_scalar("SELECT COUNT(*)::bigint FROM docs WHERE workspace_id = $1")
    .bind(workspace_id)
    .fetch_one(&pool)
    .await
    .expect("document count before rejected Git import");
  let run_id = create_run(&store, &profile).await;
  let error = run_sync_with_git_repo(
    &pool,
    &RunnerConfig {
      overview_service: overview_state.workspace_overview_service(),
      repo_base_dir: repo_dir.path().join("repos"),
      crypto_key: app_config.crypto.private_key.clone(),
      min_free_disk_mb: 0,
      max_mirror_storage_mb: 0,
      ..RunnerConfig::default()
    },
    &locking::new_locks(),
    &MemoryBlobStorage::default(),
    &git_repo,
    profile.id,
    run_id,
  )
  .await
  .expect_err("raw Git HTML must fail before persistence");
  assert!(!error.to_string().contains("hidden"));
  assert_eq!(git_repo.commit_count(), 0);
  let docs_after: i64 = sqlx::query_scalar("SELECT COUNT(*)::bigint FROM docs WHERE workspace_id = $1")
    .bind(workspace_id)
    .fetch_one(&pool)
    .await
    .expect("document count after rejected Git import");
  let bindings: i64 =
    sqlx::query_scalar("SELECT COUNT(*)::bigint FROM git_sync_document_bindings WHERE profile_id = $1")
      .bind(profile.id)
      .fetch_one(&pool)
      .await
      .expect("binding count after rejected Git import");
  assert_eq!(docs_after, docs_before);
  assert_eq!(bindings, 0);
  assert_eq!(git_repo.remote_text("content/unsupported.md").as_deref(), Some(source));

  cleanup_git_sync_policy(&pool).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn rejected_push_never_materializes_normal_state_or_a_successful_commit() {
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let git_repo = HarnessGitRepo::default().fail_next_pushes(1);
  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/rejected-push.git",
    None,
  )
  .await;
  seed_myoxus_doc(
    &pool,
    workspace_id,
    admin_id,
    "Rejected push",
    "# Rejected push\n\nThis must never become remote truth.",
  )
  .await;
  let run_id = create_run(&store, &profile).await;
  let error = run_sync_with_git_repo(
    &pool,
    &RunnerConfig {
      overview_service: overview_state.workspace_overview_service(),
      repo_base_dir: repo_dir.path().join("repos"),
      crypto_key: app_config.crypto.private_key.clone(),
      min_free_disk_mb: 0,
      max_mirror_storage_mb: 0,
      push_max_retries: 0,
      ..RunnerConfig::default()
    },
    &locking::new_locks(),
    &MemoryBlobStorage::default(),
    &git_repo,
    profile.id,
    run_id,
  )
  .await
  .expect_err("rejected push must fail the runner");
  assert!(
    error.is_retryable(),
    "transport rejection must retain queue retry semantics"
  );
  assert!(
    git_repo.remote_text("content/rejected-push.md").is_none(),
    "working-tree bytes must not leak into remote state before a successful push"
  );

  let pending = store.get_run(run_id).await.expect("pending retry run");
  assert_eq!(pending.status, RunStatus::Pending);
  assert_eq!(pending.commit_after, None);
  assert_eq!(pending.observed_remote_oid, None);
  assert!(!pending.reconciliation_required);
  for table in ["git_sync_document_bindings", "git_sync_version_links"] {
    let count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
      "SELECT COUNT(*)::bigint FROM {table} WHERE profile_id = $1"
    )))
    .bind(profile.id)
    .fetch_one(&pool)
    .await
    .expect("normal state count");
    assert_eq!(count, 0, "{table} must remain empty after push rejection");
  }
  let baseline_count: i64 = sqlx::query_scalar(
    "SELECT COUNT(*)::bigint
     FROM git_sync_document_bindings d WHERE d.baseline_content_hash IS NOT NULL AND d.profile_id = $1",
  )
  .bind(profile.id)
  .fetch_one(&pool)
  .await
  .expect("document baseline count");
  assert_eq!(
    baseline_count, 0,
    "document baselines must remain empty after push rejection"
  );

  let job_id = format!("git-sync-{run_id}");
  assert!(
    store
      .fail_pending_run_after_retry_exhaustion(run_id, &job_id, "queue retry budget exhausted after push rejection")
      .await
      .expect("terminalize exhausted run")
  );
  let failed = store.get_run(run_id).await.expect("failed run");
  assert_eq!(failed.status, RunStatus::Failed);
  assert_eq!(failed.commit_after, None);
  assert!(!failed.reconciliation_required);

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn transport_error_after_remote_move_is_recovered_from_authenticated_remote_truth() {
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let git_repo = HarnessGitRepo::default().move_remote_then_fail_next_pushes(1);
  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/moved-before-error.git",
    None,
  )
  .await;
  seed_myoxus_doc(
    &pool,
    workspace_id,
    admin_id,
    "Remote truth",
    "# Remote truth\n\nThe transport loses its acknowledgement.",
  )
  .await;
  let run_id = create_run(&store, &profile).await;
  let result = run_sync_with_git_repo(
    &pool,
    &RunnerConfig {
      overview_service: overview_state.workspace_overview_service(),
      repo_base_dir: repo_dir.path().join("repos"),
      crypto_key: app_config.crypto.private_key.clone(),
      min_free_disk_mb: 0,
      max_mirror_storage_mb: 0,
      push_max_retries: 0,
      ..RunnerConfig::default()
    },
    &locking::new_locks(),
    &MemoryBlobStorage::default(),
    &git_repo,
    profile.id,
    run_id,
  )
  .await
  .expect("authenticated ref observation must recover the lost push acknowledgement");
  assert_eq!(result["status"], "Completed");
  assert!(
    git_repo.remote_text("content/remote-truth.md").is_some(),
    "fixture must actually move the remote before returning its transport error"
  );
  let run = store.get_run(run_id).await.expect("completed run");
  assert_eq!(run.status, RunStatus::Completed);
  assert_eq!(run.commit_after, run.observed_remote_oid);
  assert!(run.commit_after.is_some());
  assert!(!run.reconciliation_required);

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn runner_pulls_updates_and_deletes_git_markdown_to_myoxus() {
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let git_repo = HarnessGitRepo::with_files(&[
    ("content/git-alpha.md", b"# Git Alpha\n\nInitial Git body."),
    ("content/.gitkeep", b""),
  ]);
  let blob_storage = MemoryBlobStorage::default();
  let locks = locking::new_locks();
  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/doc-pull.git",
    None,
  )
  .await;
  let runner_config = RunnerConfig {
    overview_service: overview_state.workspace_overview_service(),
    repo_base_dir: repo_dir.path().join("repos"),
    crypto_key: app_config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    mime_validation_mode: "strict".to_string(),
    ..RunnerConfig::default()
  };

  let first_run_id = create_run(&store, &profile).await;
  let first = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    first_run_id,
  )
  .await
  .expect("create-in-myoxus run");
  assert_eq!(first["status"], "Completed");
  assert_eq!(first["docsCreated"], 1, "first run must import the Git markdown file");
  let (binding_id, doc_id, sync_id, repo_path) = active_doc_binding(&pool, profile.id).await;
  assert_eq!(repo_path, "content/git-alpha.md");
  assert!(
    doc_markdown(&pool, doc_id).await.contains("Initial Git body."),
    "imported Myoxus snapshot must contain the Git body"
  );

  let registration: String =
    sqlx::query_scalar("SELECT state FROM page_registration_evidence WHERE workspace_id=$1 AND doc_id=$2")
      .bind(workspace_id)
      .bind(doc_id)
      .fetch_one(&pool)
      .await
      .unwrap();
  let root = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())))
    .load_full_doc(workspace_id, workspace_id)
    .await
    .unwrap();
  assert_eq!(
    (
      registration.as_str(),
      yjs::extract_workspace_root_metadata(&root)
        .unwrap()
        .pages
        .iter()
        .any(|page| page.id == doc_id.to_string())
    ),
    ("registered", true),
    "a native Git import must open through the ordinary editor, without local recovery"
  );

  let updated_git = export::compose_markdown_file(
    &export::ExportFrontmatter {
      sync_id,
      doc_id,
      workspace_id,
      title: "Git Alpha".to_string(),
    },
    "# Git Alpha\n\nUpdated Git body.",
  );
  git_repo.set_remote_file(&repo_path, updated_git.as_bytes());
  let second_run_id = create_run(&store, &profile).await;
  let second = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    second_run_id,
  )
  .await
  .expect("pull-to-myoxus run");
  assert_eq!(second["status"], "Completed");
  assert_eq!(
    second["docsUpdated"], 1,
    "second run must pull the changed Git markdown"
  );
  assert!(
    doc_markdown(&pool, doc_id).await.contains("Updated Git body."),
    "updated Git markdown must overwrite the Myoxus snapshot"
  );

  git_repo.remove_remote_file(&repo_path);
  let third_run_id = create_run(&store, &profile).await;
  let third = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    third_run_id,
  )
  .await
  .expect("delete-in-myoxus run");
  assert_eq!(third["status"], "Completed");
  assert_eq!(
    third["docsDeleted"], 1,
    "third run must soft-delete the Myoxus doc after Git delete"
  );
  let deleted_at_exists: bool = sqlx::query_scalar("SELECT deleted_at IS NOT NULL FROM docs WHERE id = $1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("doc deleted_at");
  assert!(deleted_at_exists, "DeleteInMyoxus must soft-delete the imported doc");
  let tombstoned: bool = sqlx::query_scalar("SELECT tombstone FROM git_sync_document_bindings WHERE id = $1")
    .bind(binding_id)
    .fetch_one(&pool)
    .await
    .expect("binding tombstone");
  assert!(tombstoned, "DeleteInMyoxus must tombstone the document binding");

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn runner_keeps_normalized_markdown_noop_and_propagates_later_edits() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|error| error.into_inner());
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  cleanup_git_sync_policy(&pool).await;
  upsert_app_config(&pool, "git_sync.enabled", json!(true)).await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  use futures_util::FutureExt;
  let outcome=std::panic::AssertUnwindSafe(async {
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");

  let external_doc_id = Uuid::new_v4();
  let external_sync_id = Uuid::new_v4();
  let external_path = "content/external-roundtrip.md";
  let external_body = "# External roundtrip\r\n\r\nsoft\r\nwrap\r\n\r\nold hard break  \r\nstays visible\r\n\r\n```text\r\ncode  \r\nbytes\\\r\n```\r\n";
  const HEADER_TABLES: &str = "<table><tbody><tr><td><strong>Headerless label</strong></td><td></td></tr><tr><td>first<br>second</td><td>&lt;literal&gt;</td></tr></tbody></table>\n\n<table><thead><tr><th>First header</th></tr><tr><th><em>Second header</em></th></tr></thead><tbody><tr><td>Body</td></tr></tbody></table>";
  let external_body = format!("{external_body}\r\n{FOOTNOTE_FIXTURE}\n\n{HEADER_TABLES}");
  let external_file = export::compose_markdown_file(
    &export::ExportFrontmatter {
      sync_id: external_sync_id,
      doc_id: external_doc_id,
      workspace_id,
      title: "External roundtrip".to_string(),
    },
    &external_body,
  );
  let git_repo = HarnessGitRepo::with_files(&[
    (external_path, external_file.as_bytes()),
    ("content/media/pixel.svg", FOOTNOTE_IMAGE),
  ]);
  let blob_storage = MemoryBlobStorage::default();
  let locks = locking::new_locks();
  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/roundtrip-noop.git",
    None,
  )
  .await;
  let runner_config = RunnerConfig {
    overview_service: overview_state.workspace_overview_service(),
    repo_base_dir: repo_dir.path().join("repos"),
    crypto_key: app_config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    mime_validation_mode: "strict".to_string(),
    ..RunnerConfig::default()
  };

  let native_doc_id = seed_myoxus_doc(&pool, workspace_id, admin_id, "Native roundtrip", "placeholder").await;
  let mut native = yjs::YjsDocumentBuilder::new("Native roundtrip");
  let mut native_break = yjs::YjsTextSegment::plain("native hard\nbreak");
  native_break.bold = true;
  native.push_paragraph(&[native_break]);
  native.push_paragraph(&[yjs::YjsTextSegment::plain("separate paragraph")]);
  let headerless_rows=vec![vec![yjs::YjsTextSegment::plain("Native first body")],vec![yjs::YjsTextSegment::plain("Native second body")]].into_iter().map(|row|row.into_iter().map(|cell|vec![cell]).collect::<Vec<_>>()).collect::<Vec<_>>();
  native.push_table(&headerless_rows);
  update_myoxus_payload(&pool, workspace_id, native_doc_id, native.encode()).await;

  let first = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    create_run(&store, &profile).await,
  )
  .await
  .expect("initial bidirectional normalization run");
  assert_eq!(first["status"], "Completed");
  assert_eq!(first["docsCreated"], 2);
  assert_eq!(first["conflictsFound"], 0);
  let imported = doc_markdown(&pool, external_doc_id).await;
  assert!(
    imported.contains("soft wrap"),
    "soft wrap must normalize to a space: {imported}"
  );
  assert!(
    imported.contains("old hard break\\\nstays visible"),
    "two-space hard break must normalize once to the canonical spelling: {imported}"
  );
  assert!(
    imported.contains("```text\ncode  \nbytes\\\n```"),
    "code bytes must retain their source spelling: {imported}"
  );
  let service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
  let payload = service.load_full_doc(workspace_id, external_doc_id).await.unwrap();
  assert_parent_local_targets(&payload);
  assert_eq!(imported.matches("[^Research]:").count(), 1);
  assert!(imported.contains("    3. Ordered item"));
  assert!(imported.contains("    | :--- | :---: | ---: |"));
  assert!(imported.contains("<table><tbody><tr><td><strong>Headerless label</strong>"));
  assert!(imported.contains("<thead><tr><th>First header</th></tr><tr><th><em>Second header</em>"));
  assert!(imported.contains("first<br>second")&&imported.contains("&lt;literal&gt;"));
  let assets = yjs::extract_portable_asset_references(&payload).unwrap();
  assert_eq!(assets.len(), 1);
  assert_eq!(
    blob_storage
      .read_blob(&format!("{workspace_id}/{}", assets[0].source_key))
      .await
      .unwrap()
      .data
      .as_ref(),
    FOOTNOTE_IMAGE
  );
  let metadata: (String, i64) = sqlx::query_as("SELECT status,size FROM blobs WHERE workspace_id=$1 AND key=$2")
    .bind(workspace_id)
    .bind(&assets[0].source_key)
    .fetch_one(&pool)
    .await
    .unwrap();
  assert_eq!(metadata, ("completed".into(), FOOTNOTE_IMAGE.len() as i64));
  let document_count: i64 =
    sqlx::query_scalar("SELECT count(*) FROM docs WHERE workspace_id=$1 AND NOT is_workspace_root")
      .bind(workspace_id)
      .fetch_one(&pool)
      .await
      .unwrap();
  assert_eq!(
    document_count, 2,
    "only the normal native and imported source parents exist"
  );
  let native_path: String = sqlx::query_scalar(
    "SELECT repo_path FROM git_sync_document_bindings WHERE profile_id = $1 AND doc_id = $2 AND tombstone = false",
  )
  .bind(profile.id)
  .bind(native_doc_id)
  .fetch_one(&pool)
  .await
  .expect("native binding path");
  let native_export = git_repo.remote_text(&native_path).expect("native Git projection");
  assert!(native_export.contains("**native hard\\\nbreak**"));
  assert!(native_export.contains("<table><tbody><tr><td>Native first body</td></tr>"),"an absent native count must export without an invented header");

  let first_external_bytes = git_repo.remote_bytes(external_path).expect("external source bytes");
  // Persisted-body baselines and the deterministic organizer projection must
  // make the very next unchanged run a noop, including its manifest.
  let first_commit_count_before_followup = git_repo.commit_count();
  let manifest_convergence = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    create_run(&store, &profile).await,
  )
  .await
  .expect("converge imported document manifest identity");
  assert_eq!(manifest_convergence["docsCreated"], 0);
  assert_eq!(manifest_convergence["docsUpdated"], 0);
  assert_eq!(manifest_convergence["docsDeleted"], 0);
  assert_eq!(manifest_convergence["conflictsFound"], 0);
  assert_eq!(
    git_repo.commit_count(),
    first_commit_count_before_followup,
    "the second unchanged sync must not publish a corrective commit"
  );
  assert_eq!(
    git_repo.remote_bytes(external_path).as_deref(),
    Some(first_external_bytes.as_slice())
  );

  let first_oid = git_repo.remote_oid();
  let first_commit_count = git_repo.commit_count();
  let first_state = document_sync_hash_state(&pool, profile.id).await;
  for pass in 1..=2 {
    let unchanged = run_sync_with_git_repo(
      &pool,
      &runner_config,
      &locks,
      &blob_storage,
      &git_repo,
      profile.id,
      create_run(&store, &profile).await,
    )
    .await
    .unwrap_or_else(|error| panic!("unchanged normalization run {pass}: {error}"));
    assert_eq!(unchanged["docsCreated"], 0);
    assert_eq!(unchanged["docsUpdated"], 0);
    assert_eq!(unchanged["docsDeleted"], 0);
    assert_eq!(unchanged["conflictsFound"], 0);
    assert_eq!(git_repo.remote_oid(), first_oid);
    assert_eq!(git_repo.commit_count(), first_commit_count);
    assert_eq!(
      git_repo.remote_bytes(external_path).as_deref(),
      Some(first_external_bytes.as_slice())
    );
    assert_eq!(document_sync_hash_state(&pool, profile.id).await, first_state);
  }

  let mut native_edit = yjs::YjsDocumentBuilder::new("Native roundtrip");
  native_edit.push_paragraph(&[yjs::YjsTextSegment::plain("native edit\nstill visible")]);
  native_edit.push_table(&headerless_rows);
  update_myoxus_payload(&pool, workspace_id, native_doc_id, native_edit.encode()).await;
  let pushed = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    create_run(&store, &profile).await,
  )
  .await
  .expect("push later native edit");
  assert_eq!(pushed["docsUpdated"], 1);
  assert_eq!(pushed["conflictsFound"], 0);
  assert!(
    git_repo
      .remote_text(&native_path)
      .expect("edited native projection")
      .contains("native edit\\\nstill visible")
  );

  let native_pushed = git_repo.remote_text(&native_path).expect("pushed native document");
  let baseline_for_native = || sqlx::query_as::<_, (Uuid, String)>(
    "SELECT id, baseline_content_hash FROM git_sync_document_bindings WHERE profile_id=$1 AND doc_id=$2 AND NOT tombstone"
  ).bind(profile.id).bind(native_doc_id).fetch_one(&pool);
  let (binding_id, pushed_hash) = baseline_for_native().await.unwrap();
  assert_eq!(pushed_hash, content_hash(&export::split_markdown_file(&native_pushed).1));
  let native_remote_edit = native_pushed.replace("native edit", "edited again in Git");
  git_repo.set_remote_file(&native_path, native_remote_edit.as_bytes());

  let external_edit_body = external_body.replace("soft\r\nwrap", "remote\r\nedit");
  let external_edit = export::compose_markdown_file(
    &export::ExportFrontmatter {
      sync_id: external_sync_id,
      doc_id: external_doc_id,
      workspace_id,
      title: "External roundtrip".to_string(),
    },
    &external_edit_body,
  );
  git_repo.set_remote_file(external_path, external_edit.as_bytes());
  let pulled = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    create_run(&store, &profile).await,
  )
  .await
  .expect("pull later external edit");
  assert_eq!(pulled["docsUpdated"], 2);
  assert_eq!(pulled["conflictsFound"], 0);
  let native_pulled = doc_markdown(&pool, native_doc_id).await;
  assert!(native_pulled.contains("edited again in Git"));
  assert_eq!(baseline_for_native().await.unwrap(), (binding_id, content_hash(&native_pulled)));
  assert!(doc_markdown(&pool, external_doc_id).await.contains("remote edit"));
  assert_parent_local_targets(&service.load_full_doc(workspace_id, external_doc_id).await.unwrap());
  let final_body=doc_markdown(&pool,external_doc_id).await;
  assert!(final_body.contains("<table><tbody><tr><td><strong>Headerless label</strong>")&&final_body.contains("<em>Second header</em>"));
  assert!(git_repo.remote_text(&native_path).unwrap().contains("<table><tbody><tr><td>Native first body</td></tr>"));

  let final_oid = git_repo.remote_oid();
  let final_commit_count = git_repo.commit_count();
  let final_files = (
    git_repo.remote_bytes(external_path),
    git_repo.remote_bytes(&native_path),
  );
  let final_state = document_sync_hash_state(&pool, profile.id).await;
  for pass in 1..=2 {
    let unchanged = run_sync_with_git_repo(
      &pool,
      &runner_config,
      &locks,
      &blob_storage,
      &git_repo,
      profile.id,
      create_run(&store, &profile).await,
    )
    .await
    .unwrap_or_else(|error| panic!("post-edit no-op run {pass}: {error}"));
    assert_eq!(unchanged["docsCreated"], 0);
    assert_eq!(unchanged["docsUpdated"], 0);
    assert_eq!(unchanged["docsDeleted"], 0);
    assert_eq!(unchanged["conflictsFound"], 0);
    assert_eq!(git_repo.remote_oid(), final_oid);
    assert_eq!(git_repo.commit_count(), final_commit_count);
    assert_eq!(
      (
        git_repo.remote_bytes(external_path),
        git_repo.remote_bytes(&native_path)
      ),
      final_files
    );
    assert_eq!(document_sync_hash_state(&pool, profile.id).await, final_state);
  }
  let open_conflicts: i64 = sqlx::query_scalar("SELECT COUNT(*)::bigint FROM git_sync_conflicts WHERE profile_id = $1")
    .bind(profile.id)
    .fetch_one(&pool)
    .await
    .expect("open conflict count");
  assert_eq!(open_conflicts, 0);

  }).catch_unwind().await;
  cleanup_git_sync_policy(&pool).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}

#[tokio::test]
async fn runner_creates_document_conflict_for_bidirectional_changes() {
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  use futures_util::FutureExt;
  let outcome = std::panic::AssertUnwindSafe(async {
    let app_config = AppConfig::load().expect("load app config");
    let store = SqlxGitSyncStore::new(pool.clone());
    let repo_dir = TempDir::new().expect("repo tempdir");
    let git_repo = HarnessGitRepo::default();
    let blob_storage = MemoryBlobStorage::default();
    let locks = locking::new_locks();
    let profile = create_test_profile(
      &pool,
      &store,
      &app_config,
      workspace_id,
      admin_id,
      "https://example.test/myoxus/doc-conflict.git",
      None,
    )
    .await;
    let runner_config = RunnerConfig {
      overview_service: overview_state.workspace_overview_service(),
      repo_base_dir: repo_dir.path().join("repos"),
      crypto_key: app_config.crypto.private_key.clone(),
      min_free_disk_mb: 0,
      max_mirror_storage_mb: 0,
      mime_validation_mode: "strict".to_string(),
      ..RunnerConfig::default()
    };

    let doc_id = seed_myoxus_doc(
      &pool,
      workspace_id,
      admin_id,
      "Conflict Alpha",
      "# Conflict Alpha\n\nBase body.",
    )
    .await;
    let first_run_id = create_run(&store, &profile).await;
    run_sync_with_git_repo(
      &pool,
      &runner_config,
      &locks,
      &blob_storage,
      &git_repo,
      profile.id,
      first_run_id,
    )
    .await
    .expect("baseline export run");
    let (_binding_id, _bound_doc_id, sync_id, repo_path) = active_doc_binding(&pool, profile.id).await;

    update_myoxus_doc(
      &pool,
      workspace_id,
      doc_id,
      "Conflict Alpha",
      "# Conflict Alpha\n\nMyoxus side body.",
    )
    .await;
    let git_side = export::compose_markdown_file(
      &export::ExportFrontmatter {
        sync_id,
        doc_id,
        workspace_id,
        title: "Conflict Alpha".to_string(),
      },
      "# Conflict Alpha\n\nGit side body.",
    );
    git_repo.set_remote_file(&repo_path, git_side.as_bytes());

    let second_run_id = create_run(&store, &profile).await;
    let second = run_sync_with_git_repo(
      &pool,
      &runner_config,
      &locks,
      &blob_storage,
      &git_repo,
      profile.id,
      second_run_id,
    )
    .await
    .expect("bidirectional conflict run");
    assert_eq!(second["status"], "Completed");
    assert_eq!(
      second["conflictsFound"], 1,
      "bidirectional divergent edits must create a conflict"
    );
    let conflict: (String, Option<String>, Option<String>) = sqlx::query_as(
      "SELECT resolution, myoxus_content, git_content FROM git_sync_conflicts WHERE profile_id = $1 AND doc_id = $2",
    )
    .bind(profile.id)
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("document conflict row");
    assert_eq!(conflict.0, "Open");
    assert!(
      conflict
        .1
        .as_deref()
        .is_some_and(|content| content.contains("Myoxus side body.")),
      "conflict must preserve Myoxus content"
    );
    assert!(
      conflict
        .2
        .as_deref()
        .is_some_and(|content| content.contains("Git side body.")),
      "conflict must preserve Git content"
    );

    let original = store
      .get_conflicts_by_profile(profile.id, false)
      .await
      .unwrap()
      .pop()
      .unwrap();
    let repeat = create_run(&store, &profile).await;
    let repeated = run_sync_with_git_repo(
      &pool,
      &runner_config,
      &locks,
      &blob_storage,
      &git_repo,
      profile.id,
      repeat,
    )
    .await
    .unwrap();
    assert_eq!(
      repeated["conflictsCreated"], 0,
      "unchanged divergence must not copy the full payload again"
    );
    let mut repeated_input = original.clone();
    repeated_input.id = Uuid::new_v4();
    assert_eq!(
      store.create_conflict(&repeated_input).await.unwrap().id,
      original.id,
      "direct writes use the same rule"
    );
    let current = store.get_conflicts_by_profile(profile.id, false).await.unwrap();
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].id, original.id);
    assert_eq!(current[0].created_at, original.created_at);
    let changed = git_side.replace("Git side body.", "New Git side body.");
    git_repo.set_remote_file(&repo_path, changed.as_bytes());
    let next = create_run(&store, &profile).await;
    let observed = run_sync_with_git_repo(
      &pool,
      &runner_config,
      &locks,
      &blob_storage,
      &git_repo,
      profile.id,
      next,
    )
    .await
    .unwrap();
    assert_eq!(observed["conflictsCreated"], 1);
    let replacement = store.get_conflicts_by_profile(profile.id, false).await.unwrap();
    assert_eq!(replacement.len(), 1);
    assert_ne!(replacement[0].id, original.id);
    assert_eq!(
      store.get_conflict(original.id).await.unwrap().resolution,
      myoxus_domain::git_sync::ConflictResolution::Dismissed
    );
    let before: Vec<u8> = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())))
      .load_full_doc(workspace_id, doc_id)
      .await
      .unwrap();
    let resolution_ctx = myoxus_api::git_sync_engine::conflicts::ConflictResolutionContext {
      store: &store,
      profile: &profile,
      resolved_by: admin_id,
      blob_storage: None,
      config: None,
      policy: None,
      locks: None,
      lock_redis: None,
    };
    assert!(
      myoxus_api::git_sync_engine::conflicts::resolve_document_conflict(
        &resolution_ctx,
        &original,
        myoxus_domain::git_sync::ConflictResolution::GitWins,
        None,
      )
      .await
      .is_err(),
      "a stale Open clone is no longer authority to replace content"
    );
    let after = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())))
      .load_full_doc(workspace_id, doc_id)
      .await
      .unwrap();
    assert_eq!(after, before, "superseded resolution must fail before a document write");
  })
  .catch_unwind()
  .await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}

#[async_trait]
impl GitRepositoryPort for HarnessGitRepo {
  async fn probe_remote(
    &self,
    _url: &str,
    branch: Option<&str>,
    _auth: &GitAuth,
  ) -> Result<myoxus_application::git_sync::GitRemoteProbe, GitError> {
    Ok(myoxus_application::git_sync::GitRemoteProbe {
      branch: branch.map(str::to_string),
      observed_remote_oid: branch.map(|_| self.remote_oid.lock().expect("remote oid lock").clone()),
    })
  }

  async fn clone_repo(&self, url: &str, path: &Path, branch: &str, _auth: &GitAuth) -> Result<(), GitError> {
    *self.clone_count.lock().expect("clone count lock") += 1;
    let mut failures = self.clone_failures_remaining.lock().expect("clone failure lock");
    if *failures > 0 {
      *failures -= 1;
      return Err(GitError::Network("injected transient clone failure".to_string()));
    }
    drop(failures);
    self.materialize(path)?;
    *self.repo_path.lock().expect("repo path lock") = Some(path.to_path_buf());
    *self.origin_url.lock().expect("origin URL lock") = Some(url.to_string());
    *self.branch.lock().expect("branch lock") = Some(branch.to_string());
    Ok(())
  }

  async fn open_repo(&self, path: &Path) -> Result<(), GitError> {
    if !path.exists() {
      return Err(GitError::NotFound(path.display().to_string()));
    }
    *self.repo_path.lock().expect("repo path lock") = Some(path.to_path_buf());
    Ok(())
  }

  async fn repository_identity(&self) -> Result<GitRepositoryIdentity, GitError> {
    let repo_path = self
      .repo_path
      .lock()
      .expect("repo path lock")
      .clone()
      .ok_or_else(|| GitError::Repository("repo not opened".to_string()))?;
    Ok(GitRepositoryIdentity {
      workdir: std::fs::canonicalize(repo_path)?,
      origin_url: self
        .origin_url
        .lock()
        .expect("origin URL lock")
        .clone()
        .ok_or_else(|| GitError::Repository("origin not configured".to_string()))?,
      head_branch: self
        .branch
        .lock()
        .expect("branch lock")
        .clone()
        .ok_or_else(|| GitError::Repository("branch not configured".to_string()))?,
      head_oid: self.local_oid.lock().expect("local oid lock").clone(),
      head_tree_oid: "fixture-tree".to_string(),
    })
  }

  async fn fetch(&self, _auth: &GitAuth) -> Result<(), GitError> {
    *self.fetch_count.lock().expect("fetch count lock") += 1;
    if let Some(error) = self.fetch_failures.lock().expect("fetch failure lock").pop_front() {
      return Err(error);
    }
    self
      .repo_path
      .lock()
      .expect("repo path lock")
      .clone()
      .ok_or_else(|| GitError::Repository("repo not opened".to_string()))?;
    Ok(())
  }

  async fn checkout_branch(&self, _branch: &str) -> Result<(), GitError> {
    Ok(())
  }

  async fn reset_to_remote(&self, _branch: &str) -> Result<String, GitError> {
    let repo_path = self
      .repo_path
      .lock()
      .expect("repo path lock")
      .clone()
      .ok_or_else(|| GitError::Repository("repo not opened".to_string()))?;
    self.materialize(&repo_path)?;
    self.head_oid().await
  }

  async fn stash_if_dirty(&self) -> Result<bool, GitError> {
    let repo_path = self
      .repo_path
      .lock()
      .expect("repo path lock")
      .clone()
      .ok_or_else(|| GitError::Repository("repo not opened".to_string()))?;
    myoxus_infrastructure::git_sync::stash_if_dirty(&repo_path)
  }

  async fn drop_all_stashes(&self) -> Result<(), GitError> {
    let repo_path = self
      .repo_path
      .lock()
      .expect("repo path lock")
      .clone()
      .ok_or_else(|| GitError::Repository("repo not opened".to_string()))?;
    myoxus_infrastructure::git_sync::drop_all_stashes(&repo_path);
    Ok(())
  }

  async fn head_oid(&self) -> Result<String, GitError> {
    Ok(self.local_oid.lock().expect("local oid lock").clone())
  }

  async fn remote_branch_oid(&self, _branch: &str, _auth: &GitAuth) -> Result<String, GitError> {
    *self.source_probe_count.lock().expect("source probe count lock") += 1;
    if let Some(error) = self
      .source_probe_failures
      .lock()
      .expect("source probe failure lock")
      .pop_front()
    {
      return Err(error);
    }
    Ok(self.remote_oid.lock().expect("remote oid lock").clone())
  }

  async fn changed_files(&self, _from: Option<&str>, _to: Option<&str>) -> Result<Vec<ChangedFile>, GitError> {
    let remote = self.files.lock().expect("files lock").clone();
    let working = self.working_files()?;
    let mut paths = remote.keys().chain(working.keys()).cloned().collect::<Vec<_>>();
    paths.sort();
    paths.dedup();
    Ok(
      paths
        .into_iter()
        .filter_map(|path| match (remote.get(&path), working.get(&path)) {
          (None, Some(_)) => Some(ChangedFile {
            path,
            change_type: myoxus_application::git_sync::backend::ChangeType::Added,
            old_path: None,
          }),
          (Some(_), None) => Some(ChangedFile {
            path,
            change_type: myoxus_application::git_sync::backend::ChangeType::Deleted,
            old_path: None,
          }),
          (Some(remote), Some(working)) if remote != working => Some(ChangedFile {
            path,
            change_type: myoxus_application::git_sync::backend::ChangeType::Modified,
            old_path: None,
          }),
          _ => None,
        })
        .collect(),
    )
  }

  async fn read_file(&self, path: &str) -> Result<Vec<u8>, GitError> {
    let repo_path = self
      .repo_path
      .lock()
      .expect("repo path lock")
      .clone()
      .ok_or_else(|| GitError::Repository("repo not opened".to_string()))?;
    let full_path = repo_path.join(path);
    std::fs::read(&full_path).map_err(|error| {
      if error.kind() == std::io::ErrorKind::NotFound {
        GitError::NotFound(full_path.display().to_string())
      } else {
        GitError::Internal(format!("read failed: {error}"))
      }
    })
  }

  async fn write_file(&self, path: &str, content: &[u8]) -> Result<(), GitError> {
    if let Some(repo_path) = self.repo_path.lock().expect("repo path lock").clone() {
      let full = repo_path.join(path);
      if let Some(parent) = full.parent() {
        std::fs::create_dir_all(parent)?;
      }
      std::fs::write(full, content)?;
    }
    Ok(())
  }

  async fn delete_file(&self, path: &str) -> Result<(), GitError> {
    if let Some(repo_path) = self.repo_path.lock().expect("repo path lock").clone() {
      let _ = std::fs::remove_file(repo_path.join(path));
    }
    Ok(())
  }

  async fn rename_file(&self, from: &str, to: &str) -> Result<(), GitError> {
    let repo_path = self
      .repo_path
      .lock()
      .expect("repo path lock")
      .clone()
      .ok_or_else(|| GitError::Repository("repo not opened".to_string()))?;
    let source = repo_path.join(from);
    let target = repo_path.join(to);
    if let Some(parent) = target.parent() {
      std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(source, target)?;
    Ok(())
  }

  async fn commit(&self, _message: &str, _author_name: &str, _author_email: &str) -> Result<String, GitError> {
    let mut counter = self.commit_counter.lock().expect("commit counter lock");
    *counter += 1;
    let oid = format!("c{:039x}", *counter);
    *self.local_oid.lock().expect("local oid lock") = oid.clone();
    Ok(oid)
  }

  async fn push(&self, branch: &str, intended_oid: &str, _auth: &GitAuth) -> Result<GitPushReceipt, GitError> {
    let mut moved_failures = self
      .push_moves_then_errors_remaining
      .lock()
      .expect("push move-then-error lock");
    if *moved_failures > 0 {
      *moved_failures -= 1;
      *self.files.lock().expect("files lock") = self.working_files()?;
      *self.remote_oid.lock().expect("remote oid lock") = intended_oid.to_string();
      return Err(GitError::Network(
        "injected transport error after remote update".to_string(),
      ));
    }
    drop(moved_failures);
    let mut failures = self.push_failures_remaining.lock().expect("push failure lock");
    if *failures > 0 {
      *failures -= 1;
      return Err(GitError::Network("injected push rejection".to_string()));
    }
    drop(failures);
    *self.files.lock().expect("files lock") = self.working_files()?;
    *self.remote_oid.lock().expect("remote oid lock") = intended_oid.to_string();
    Ok(GitPushReceipt {
      branch: branch.to_string(),
      local_commit_oid: intended_oid.to_string(),
      remote_ref_status: GitRemoteRefStatus::Updated,
      observed_remote_oid: intended_oid.to_string(),
    })
  }
}

#[derive(Clone, Default)]
struct MemoryBlobStorage {
  blobs: Arc<Mutex<HashMap<String, Bytes>>>,
  deleted: Arc<Mutex<Vec<String>>>,
  write_failures_remaining: Arc<Mutex<u32>>,
}

impl MemoryBlobStorage {
  fn put(&self, key: &str, bytes: &[u8]) {
    self
      .blobs
      .lock()
      .expect("blob lock")
      .insert(key.to_string(), Bytes::copy_from_slice(bytes));
  }

  fn contains(&self, key: &str) -> bool {
    self.blobs.lock().expect("blob lock").contains_key(key)
  }

  fn deleted_keys(&self) -> Vec<String> {
    self.deleted.lock().expect("deleted lock").clone()
  }

  fn fail_next_writes(self, count: u32) -> Self {
    *self.write_failures_remaining.lock().expect("write failures lock") = count;
    self
  }

  fn is_empty(&self) -> bool {
    self.blobs.lock().expect("blob lock").is_empty()
  }
}

#[async_trait]
impl BlobStoragePort for MemoryBlobStorage {
  async fn write_blob(&self, req: BlobWriteRequest) -> PortResult<()> {
    let mut failures = self.write_failures_remaining.lock().expect("write failures lock");
    if *failures > 0 {
      *failures -= 1;
      return Err(PortError::Transport(format!(
        "injected blob write failure for {}",
        req.key
      )));
    }
    drop(failures);
    self.blobs.lock().expect("blob lock").insert(req.key, req.body);
    Ok(())
  }

  async fn read_blob(&self, key: &str) -> PortResult<BlobReadResponse> {
    let data = self
      .blobs
      .lock()
      .expect("blob lock")
      .get(key)
      .cloned()
      .ok_or_else(|| PortError::NotFound(key.to_string()))?;
    Ok(BlobReadResponse {
      key: key.to_string(),
      content_type: Some("image/png".to_string()),
      data: data.clone(),
      last_modified: None,
      content_length: data.len() as u64,
    })
  }

  async fn read_blob_bounded(&self, key: &str, max_bytes: u64) -> PortResult<BlobReadResponse> {
    let response = self.read_blob(key).await?;
    if response.data.len() as u64 > max_bytes {
      return Err(PortError::InvalidInput(format!(
        "blob '{key}' exceeds bounded limit {max_bytes}"
      )));
    }
    Ok(response)
  }

  async fn delete_blob(&self, key: &str) -> PortResult<()> {
    self.blobs.lock().expect("blob lock").remove(key);
    self.deleted.lock().expect("deleted lock").push(key.to_string());
    Ok(())
  }

  async fn put_avatar(&self, _key: &str, _data: Bytes, _content_type: &str) -> PortResult<String> {
    Err(PortError::InvalidInput(
      "avatar storage is not part of this test".into(),
    ))
  }

  async fn get_avatar(&self, key: &str) -> PortResult<BlobReadResponse> {
    self.read_blob(key).await
  }

  async fn delete_avatar(&self, _key: &str) -> PortResult<()> {
    Ok(())
  }

  async fn create_multipart_upload(&self, _req: MultipartCreateRequest) -> PortResult<MultipartCreateResponse> {
    Err(PortError::InvalidInput(
      "multipart upload is not part of this test".into(),
    ))
  }

  async fn create_multipart_part_url(&self, _req: MultipartPartUrlRequest) -> PortResult<MultipartPartUrlResponse> {
    Err(PortError::InvalidInput(
      "multipart upload is not part of this test".into(),
    ))
  }

  async fn complete_multipart_upload(&self, _req: MultipartCompleteRequest) -> PortResult<()> {
    Err(PortError::InvalidInput(
      "multipart upload is not part of this test".into(),
    ))
  }

  async fn abort_multipart_upload(&self, _upload_id: Uuid) -> PortResult<()> {
    Ok(())
  }
}

fn pending_run(profile: &GitSyncProfile) -> GitSyncRun {
  let id = Uuid::new_v4();
  GitSyncRun {
    id,
    profile_id: profile.id,
    direction: profile.sync_direction,
    trigger_source: GitSyncRunSource::Manual,
    scheduled_for: None,
    status: RunStatus::Pending,
    started_at: Utc::now(),
    finished_at: None,
    commit_before: None,
    commit_after: None,
    observed_remote_oid: None,
    reconciliation_required: false,
    reconciliation_reason: None,
    docs_created: 0,
    docs_updated: 0,
    docs_deleted: 0,
    conflicts_found: 0,
    files_pulled: 0,
    files_pushed: 0,
    files_deleted: 0,
    files_denied: 0,
    files_warned: 0,
    folders_synced: 0,
    file_diagnostics: Vec::new(),
    error_message: None,
    error_class: None,
    job_id: Some(format!("git-sync-{id}")),
  }
}

async fn create_run(store: &SqlxGitSyncStore, profile: &GitSyncProfile) -> Uuid {
  store
    .create_run(&pending_run(profile))
    .await
    .expect("create sync run")
    .id
}

async fn seed_myoxus_doc(pool: &sqlx::PgPool, workspace_id: Uuid, actor_id: Uuid, title: &str, markdown: &str) -> Uuid {
  let doc_id = Uuid::new_v4();
  let payload = markdown_to_yjs(title, markdown).expect("markdown to yjs");
  sqlx::query(
    r#"
    INSERT INTO docs (id, workspace_id, title, default_role, is_workspace_root, created_by, updated_by)
    VALUES ($1, $2, $3, 'viewer', false, $4, $4)
    "#,
  )
  .bind(doc_id)
  .bind(workspace_id)
  .bind(title)
  .bind(actor_id)
  .execute(pool)
  .await
  .expect("insert myoxus doc");
  sqlx::query(
    r#"
    INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at)
    VALUES ($1, $2, $3, 1, now())
    "#,
  )
  .bind(doc_id)
  .bind(workspace_id)
  .bind(payload)
  .execute(pool)
  .await
  .expect("insert myoxus doc snapshot");
  doc_id
}

async fn seed_doc_metadata_only(pool: &sqlx::PgPool, workspace_id: Uuid, actor_id: Uuid, title: &str) -> Uuid {
  let doc_id = Uuid::new_v4();
  sqlx::query(
    r#"
    INSERT INTO docs (id, workspace_id, title, default_role, is_workspace_root, created_by, updated_by)
    VALUES ($1, $2, $3, 'viewer', false, $4, $4)
    "#,
  )
  .bind(doc_id)
  .bind(workspace_id)
  .bind(title)
  .bind(actor_id)
  .execute(pool)
  .await
  .expect("insert document metadata");
  doc_id
}

async fn update_myoxus_doc(pool: &sqlx::PgPool, workspace_id: Uuid, doc_id: Uuid, title: &str, markdown: &str) {
  let payload = markdown_to_yjs(title, markdown).expect("markdown to yjs");
  sqlx::query(
    r#"
    UPDATE docs SET title = $3, updated_at = now() WHERE id = $1 AND workspace_id = $2
    "#,
  )
  .bind(doc_id)
  .bind(workspace_id)
  .bind(title)
  .execute(pool)
  .await
  .expect("update doc title");
  sqlx::query(
    r#"
    INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at)
    VALUES ($1, $2, $3, 2, now())
    ON CONFLICT (doc_id) DO UPDATE
      SET payload = EXCLUDED.payload,
          last_sequence = doc_snapshots.last_sequence + 1,
          updated_at = now()
    "#,
  )
  .bind(doc_id)
  .bind(workspace_id)
  .bind(payload)
  .execute(pool)
  .await
  .expect("update myoxus doc snapshot");
}

async fn update_myoxus_payload(pool: &sqlx::PgPool, workspace_id: Uuid, doc_id: Uuid, payload: Vec<u8>) {
  sqlx::query("UPDATE docs SET updated_at = now() WHERE workspace_id = $1 AND id = $2")
    .bind(workspace_id)
    .bind(doc_id)
    .execute(pool)
    .await
    .expect("update native Myoxus document timestamp");
  sqlx::query(
    "UPDATE doc_snapshots
     SET payload = $3, last_sequence = last_sequence + 1, updated_at = now()
     WHERE workspace_id = $1 AND doc_id = $2",
  )
  .bind(workspace_id)
  .bind(doc_id)
  .bind(payload)
  .execute(pool)
  .await
  .expect("update native Myoxus payload");
}

async fn document_sync_hash_state(pool: &sqlx::PgPool, profile_id: Uuid) -> Vec<(Uuid, String, String)> {
  sqlx::query_as(
    "SELECT b.doc_id, b.content_hash, b.baseline_content_hash
     FROM git_sync_document_bindings b
     WHERE b.baseline_content_hash IS NOT NULL AND b.profile_id = $1 AND b.tombstone = false
     ORDER BY b.doc_id",
  )
  .bind(profile_id)
  .fetch_all(pool)
  .await
  .expect("document binding and baseline hashes")
}

async fn soft_delete_doc(pool: &sqlx::PgPool, workspace_id: Uuid, doc_id: Uuid) {
  sqlx::query("UPDATE docs SET deleted_at = now(), updated_at = now() WHERE id = $1 AND workspace_id = $2")
    .bind(doc_id)
    .bind(workspace_id)
    .execute(pool)
    .await
    .expect("soft delete doc");
}

async fn doc_markdown(pool: &sqlx::PgPool, doc_id: Uuid) -> String {
  let payload: Vec<u8> = sqlx::query_scalar("SELECT payload FROM doc_snapshots WHERE doc_id = $1")
    .bind(doc_id)
    .fetch_one(pool)
    .await
    .expect("doc snapshot payload");
  yjs_to_markdown(&payload)
    .expect("yjs to markdown")
    .expect("markdown content")
    .markdown
}

async fn active_doc_binding(pool: &sqlx::PgPool, profile_id: Uuid) -> (Uuid, Uuid, Uuid, String) {
  sqlx::query_as(
    "SELECT id, doc_id, sync_id, repo_path FROM git_sync_document_bindings WHERE profile_id = $1 AND tombstone = false",
  )
  .bind(profile_id)
  .fetch_one(pool)
  .await
  .expect("active doc binding")
}

fn file_hash(bytes: &[u8]) -> String {
  use sha2::{Digest, Sha256};

  let mut hasher = Sha256::new();
  hasher.update(bytes);
  hex::encode(hasher.finalize())
}

async fn seed_file_binding(
  pool: &sqlx::PgPool,
  profile: &GitSyncProfile,
  blob_key: &str,
  repo_path: &str,
  bytes: &[u8],
  tombstoned: bool,
) -> Uuid {
  let binding_id = Uuid::new_v4();
  sqlx::query(
    r#"
    INSERT INTO git_sync_file_bindings
      (id, profile_id, workspace_id, blob_key, repo_path, content_hash, mime_type, file_size, tombstoned)
    VALUES ($1, $2, $3, $4, $5, $6, 'image/png', $7, $8)
    "#,
  )
  .bind(binding_id)
  .bind(profile.id)
  .bind(profile.workspace_id)
  .bind(blob_key)
  .bind(repo_path)
  .bind(file_hash(bytes))
  .bind(bytes.len() as i64)
  .bind(tombstoned)
  .execute(pool)
  .await
  .expect("seed file binding");
  binding_id
}

async fn seed_file_baseline(
  pool: &sqlx::PgPool,
  profile: &GitSyncProfile,
  blob_key: &str,
  repo_path: &str,
  bytes: &[u8],
) {
  sqlx::query(
    r#"
    INSERT INTO git_sync_file_baselines (profile_id, blob_key, repo_path, content_hash, commit_oid)
    VALUES ($1, $2, $3, $4, '1111111111111111111111111111111111111111')
    ON CONFLICT (profile_id, repo_path)
      DO UPDATE SET blob_key = EXCLUDED.blob_key, content_hash = EXCLUDED.content_hash, commit_oid = EXCLUDED.commit_oid, synced_at = now()
    "#,
  )
  .bind(profile.id)
  .bind(blob_key)
  .bind(repo_path)
  .bind(file_hash(bytes))
  .execute(pool)
  .await
  .expect("seed file baseline");
}

async fn upsert_app_config(pool: &sqlx::PgPool, id: &str, value: serde_json::Value) {
  sqlx::query(
    r#"
    INSERT INTO app_configs (id, value)
    VALUES ($1, $2)
    ON CONFLICT (id) DO UPDATE SET value = EXCLUDED.value, updated_at = now()
    "#,
  )
  .bind(id)
  .bind(value)
  .execute(pool)
  .await
  .expect("upsert app config");
}

async fn cleanup_git_sync_policy(pool: &sqlx::PgPool) {
  sqlx::query("DELETE FROM app_configs WHERE id LIKE 'git_sync.%'")
    .execute(pool)
    .await
    .ok();
}

async fn create_test_profile(
  pool: &sqlx::PgPool,
  store: &SqlxGitSyncStore,
  app_config: &AppConfig,
  workspace_id: Uuid,
  owner_id: Uuid,
  repo_url: &str,
  max_mirror_storage_mb: Option<i64>,
) -> GitSyncProfile {
  let has_root: bool =
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM docs WHERE id=$1 AND workspace_id=$1 AND is_workspace_root)")
      .bind(workspace_id)
      .fetch_one(pool)
      .await
      .unwrap();
  if !has_root {
    helpers::create_workspace_root_doc(pool, workspace_id, owner_id).await;
  }
  let profile = GitSyncProfile {
    id: Uuid::new_v4(),
    workspace_id,
    owner_id,
    repo_url: repo_url.to_string(),
    branch: "main".to_string(),
    root_path: "content/".to_string(),
    manifest_path: export::GIT_SYNC_MANIFEST_PATH.to_string(),
    scope_revision: 0,
    force_full_projection: false,
    sync_direction: SyncDirection::Bidirectional,
    trigger_mode: TriggerMode::Manual,
    polling_interval_secs: None,
    cron_expression: None,
    cron_timezone: None,
    cron_misfire_policy: None,
    cron_next_scheduled_at: None,
    cron_pending_misfire_scheduled_for: None,
    auth_method: AuthMethod::HttpsToken,
    credential_id: None,
    enabled: true,
    max_mirror_storage_mb,
    office_sync_mode: None,
    standalone_file_mode: None,
    created_at: Utc::now(),
    updated_at: Utc::now(),
  };
  let encrypted = crypto::encrypt(
    &app_config.crypto.private_key,
    json!({ "username": "runner-test", "token": "test-token" })
      .to_string()
      .as_bytes(),
  )
  .expect("encrypt git credential");
  store
    .upsert_profile_with_credential(&profile, "runner-test", &encrypted)
    .await
    .expect("profile with credential")
}

#[tokio::test]
async fn history_capture_run_exports_current_content_without_importing_remote_only_document() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|error| error.into_inner());
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  cleanup_git_sync_policy(&pool).await;
  upsert_app_config(&pool, "git_sync.enabled", json!(true)).await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let mut profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/history-capture.git",
    None,
  )
  .await;
  sqlx::query("UPDATE git_sync_profiles SET trigger_mode='HistoryCapture' WHERE id=$1")
    .bind(profile.id)
    .execute(&pool)
    .await
    .expect("enable history capture trigger");
  profile.trigger_mode = TriggerMode::HistoryCapture;

  let doc_id = seed_myoxus_doc(
    &pool,
    workspace_id,
    admin_id,
    "Current local",
    "# Current local\n\nInitial content.",
  )
  .await;
  update_myoxus_doc(
    &pool,
    workspace_id,
    doc_id,
    "Current local",
    "# Current local\n\nRecent uncompacted edit.",
  )
  .await;
  let remote_only_path = "content/remote-only.md";
  let remote_only = b"# Remote only\n\nThis must not be imported by the automatic run.\n";
  let git_repo = HarnessGitRepo::with_file(remote_only_path, remote_only);
  let repo_dir = TempDir::new().expect("repo tempdir");
  let runner_config = RunnerConfig {
    overview_service: overview_state.workspace_overview_service(),
    repo_base_dir: repo_dir.path().join("repos"),
    crypto_key: app_config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    mime_validation_mode: "strict".to_string(),
    ..RunnerConfig::default()
  };
  let locks = locking::new_locks();
  let blob_storage = MemoryBlobStorage::default();

  let mut capture_run = pending_run(&profile);
  capture_run.direction = SyncDirection::MyoxusToGit;
  capture_run.trigger_source = GitSyncRunSource::HistoryCapture;
  let capture_run_id = store.create_run(&capture_run).await.unwrap().id;
  let capture_result = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    capture_run_id,
  )
  .await
  .expect("history capture run");

  assert_eq!(capture_result["status"], "Completed");
  assert_eq!(capture_result["docsCreated"], 1);
  assert_eq!(
    git_repo.remote_bytes(remote_only_path).as_deref(),
    Some(remote_only.as_slice())
  );
  let (_, _, _, exported_path) = active_doc_binding(&pool, profile.id).await;
  assert!(
    git_repo
      .remote_text(&exported_path)
      .expect("current document export")
      .contains("Recent uncompacted edit."),
    "the automatic run must export authoritative current workspace content"
  );
  let docs_after_capture: i64 = sqlx::query_scalar(
    "SELECT COUNT(*)::bigint FROM docs WHERE workspace_id=$1 AND deleted_at IS NULL AND NOT is_workspace_root",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .unwrap();
  assert_eq!(
    docs_after_capture, 1,
    "outgoing capture run must not import remote content"
  );
  let history_after_capture: i64 =
    sqlx::query_scalar("SELECT COUNT(*)::bigint FROM doc_histories WHERE workspace_id=$1")
      .bind(workspace_id)
      .fetch_one(&pool)
      .await
      .unwrap();
  assert_eq!(
    history_after_capture, 0,
    "Git export must not create another saved version"
  );

  let commits_before_noop = git_repo.commit_count();
  let mut noop_capture = pending_run(&profile);
  noop_capture.direction = SyncDirection::MyoxusToGit;
  noop_capture.trigger_source = GitSyncRunSource::HistoryCapture;
  let noop_id = store.create_run(&noop_capture).await.unwrap().id;
  run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    noop_id,
  )
  .await
  .expect("no-change history capture run");
  assert_eq!(
    git_repo.commit_count(),
    commits_before_noop,
    "a no-change follow-up must settle without a capture/sync feedback loop"
  );

  let manual_id = create_run(&store, &profile).await;
  let manual = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    manual_id,
  )
  .await
  .expect("manual bidirectional run");
  assert_eq!(
    manual["docsCreated"], 1,
    "manual run must retain bidirectional import behavior"
  );
  let docs_after_manual: i64 = sqlx::query_scalar(
    "SELECT COUNT(*)::bigint FROM docs WHERE workspace_id=$1 AND deleted_at IS NULL AND NOT is_workspace_root",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .unwrap();
  assert_eq!(docs_after_manual, 2);

  cleanup_git_sync_policy(&pool).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn blob_preparation_failure_cannot_publish_prepared_document_or_persistence_state() {
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let git_repo = HarnessGitRepo::with_files(&[
    (REPO_PATH, PNG_BYTES),
    (
      "content/footnote-parent.md",
      b"# Incoming parent\n\nReference[^body]\n\n[^body]: ![normal image](assets/check.png)\n",
    ),
  ]);
  let remote_oid_before = git_repo.remote_oid();
  let blob_storage = MemoryBlobStorage::default().fail_next_writes(1);
  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/pre-push-blob-failure.git",
    None,
  )
  .await;
  seed_myoxus_doc(
    &pool,
    workspace_id,
    admin_id,
    "Prepared but unpublished",
    "# Prepared but unpublished\n\nThis must never reach Git.",
  )
  .await;
  let run_id = create_run(&store, &profile).await;

  let error = run_sync_with_git_repo(
    &pool,
    &RunnerConfig {
      overview_service: overview_state.workspace_overview_service(),
      repo_base_dir: repo_dir.path().join("repos"),
      crypto_key: app_config.crypto.private_key.clone(),
      min_free_disk_mb: 0,
      max_mirror_storage_mb: 0,
      mime_allowlist_admin: vec!["image/png".to_string()],
      mime_validation_mode: "strict".to_string(),
      ..RunnerConfig::default()
    },
    &locking::new_locks(),
    &blob_storage,
    &git_repo,
    profile.id,
    run_id,
  )
  .await
  .expect_err("injected blob preparation failure must fail before remote mutation");

  assert!(
    !error.is_retryable(),
    "deterministic blob preparation failure is permanent"
  );
  assert_eq!(git_repo.commit_count(), 0, "blob preparation must precede local commit");
  assert_eq!(
    git_repo.remote_oid(),
    remote_oid_before,
    "blob preparation failure must leave the authenticated remote OID unchanged"
  );
  assert_eq!(
    git_repo.remote_bytes(REPO_PATH).as_deref(),
    Some(PNG_BYTES),
    "the original remote file must remain untouched"
  );
  assert!(
    git_repo.remote_text(export::GIT_SYNC_MANIFEST_PATH).is_none(),
    "the prepared manifest must not be published"
  );

  let (document_bindings, file_bindings, document_baselines, file_baselines, promotions): (i64, i64, i64, i64, i64) =
    sqlx::query_as(
      r#"
    SELECT
      (SELECT COUNT(*)::bigint FROM git_sync_document_bindings WHERE profile_id = $1),
      (SELECT COUNT(*)::bigint FROM git_sync_file_bindings WHERE profile_id = $1),
      (SELECT COUNT(*)::bigint
       FROM git_sync_document_bindings binding WHERE binding.baseline_content_hash IS NOT NULL AND binding.profile_id = $1),
      (SELECT COUNT(*)::bigint FROM git_sync_file_baselines WHERE profile_id = $1),
      (SELECT COUNT(*)::bigint FROM git_sync_blob_promotions WHERE run_id = $2)
    "#,
    )
    .bind(profile.id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("normal persistence state after pre-push failure");
  assert_eq!(
    (
      document_bindings,
      file_bindings,
      document_baselines,
      file_baselines,
      promotions
    ),
    (0, 0, 0, 0, 0),
    "pre-push failure must leave no normal binding, baseline, or promotion state"
  );
  assert!(
    blob_storage.is_empty(),
    "failed preparation must leave no staged or promoted blob"
  );
  assert!(
    blob_storage
      .deleted_keys()
      .iter()
      .any(|key| key.starts_with("git-sync-staging/")),
    "the failed stage must be explicitly cleaned"
  );

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn runner_file_pull_nochange_and_delete_use_the_same_content_addressed_blob_key() {
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let git_repo = HarnessGitRepo::with_files(&[(REPO_PATH, PNG_BYTES), ("content/.gitkeep", b"")]);
  let blob_storage = MemoryBlobStorage::default();
  let locks = locking::new_locks();

  let profile = GitSyncProfile {
    id: Uuid::new_v4(),
    workspace_id,
    owner_id: admin_id,
    repo_url: "https://example.test/myoxus/git-sync-runner.git".to_string(),
    branch: "main".to_string(),
    root_path: "content/".to_string(),
    manifest_path: export::GIT_SYNC_MANIFEST_PATH.to_string(),
    scope_revision: 0,
    force_full_projection: false,
    sync_direction: SyncDirection::Bidirectional,
    trigger_mode: TriggerMode::Manual,
    polling_interval_secs: None,
    cron_expression: None,
    cron_timezone: None,
    cron_misfire_policy: None,
    cron_next_scheduled_at: None,
    cron_pending_misfire_scheduled_for: None,
    auth_method: AuthMethod::HttpsToken,
    credential_id: None,
    enabled: true,
    max_mirror_storage_mb: None,
    office_sync_mode: None,
    standalone_file_mode: None,
    created_at: Utc::now(),
    updated_at: Utc::now(),
  };
  let encrypted = crypto::encrypt(
    &app_config.crypto.private_key,
    json!({ "username": "runner-test", "token": "test-token" })
      .to_string()
      .as_bytes(),
  )
  .expect("encrypt git credential");
  let profile = store
    .upsert_profile_with_credential(&profile, "runner-test", &encrypted)
    .await
    .expect("profile with credential");

  let runner_config = RunnerConfig {
    overview_service: overview_state.workspace_overview_service(),
    repo_base_dir: repo_dir.path().join("repos"),
    crypto_key: app_config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    mime_allowlist_admin: vec!["image/png".to_string()],
    mime_validation_mode: "strict".to_string(),
    ..RunnerConfig::default()
  };
  let expected_blob_key = blob_key_for_content(profile.id, &file_hash(PNG_BYTES));

  let first_run_id = create_run(&store, &profile).await;
  let first = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    first_run_id,
  )
  .await
  .expect("first file pull run");
  assert_eq!(first["status"], "Completed");
  assert_eq!(first["filesPulled"], 1);
  assert_eq!(first["fileExecPulled"], 1);
  assert_eq!(
    first["versionLinksCreated"], 1,
    "a successful file pull must create one provenance link"
  );

  let bindings: Vec<(String, String, bool)> = sqlx::query_as(
    "SELECT repo_path, blob_key, tombstoned
     FROM git_sync_file_bindings
     WHERE profile_id = $1
     ORDER BY repo_path",
  )
  .bind(profile.id)
  .fetch_all(&pool)
  .await
  .expect("file bindings");
  assert_eq!(
    bindings.len(),
    1,
    "first pull run must persist exactly one file binding, got {bindings:?}"
  );
  let (actual_repo_path, binding_key, tombstoned) = &bindings[0];
  assert_eq!(actual_repo_path, REPO_PATH);
  assert!(!tombstoned, "newly pulled binding must be active");
  assert_eq!(binding_key, &expected_blob_key);
  let baseline_count: i64 = sqlx::query_scalar(
    "SELECT COUNT(*)::bigint FROM git_sync_file_baselines WHERE profile_id = $1 AND repo_path = $2 AND blob_key = $3",
  )
  .bind(profile.id)
  .bind(REPO_PATH)
  .bind(&expected_blob_key)
  .fetch_one(&pool)
  .await
  .expect("baseline count");
  assert_eq!(baseline_count, 1, "baseline must use the same blob_key as binding");
  assert!(
    blob_storage.contains(&format!("{workspace_id}/{expected_blob_key}")),
    "pulled blob must be readable through normal workspace blob storage"
  );
  let blobs = myoxus_application::ports::blob_service::BlobService::new(
    Arc::new(myoxus_infrastructure::blob::SqlxBlobStore::new(pool.clone())),
    Arc::new(blob_storage.clone()),
    "fixture-key".into(),
  );
  assert_eq!(
    blobs
      .get_blob(workspace_id, &expected_blob_key)
      .await
      .expect("normal BlobService read")
      .data
      .as_ref(),
    PNG_BYTES
  );
  let first_links: Vec<(String, String, Option<String>, String, Option<String>)> = sqlx::query_as(
    "SELECT sync_object_kind, sync_object_id, git_commit_oid, repo_path, content_hash
     FROM git_sync_version_links
     WHERE run_id = $1
     ORDER BY created_at ASC",
  )
  .bind(first_run_id)
  .fetch_all(&pool)
  .await
  .expect("first run version links");
  assert_eq!(first_links.len(), 1, "file pull must have one version link");
  assert_eq!(first_links[0].0, "file");
  assert_eq!(
    first_links[0].1, REPO_PATH,
    "file pull links use repo_path as sync object id because no blob existed before pull"
  );
  assert_eq!(
    first_links[0].2,
    first["commitOid"].as_str().map(str::to_string),
    "file provenance must carry the remote revision verified at finalization"
  );
  assert_eq!(first_links[0].3, REPO_PATH);
  let pulled_hash = first_links[0].4.as_deref().expect("file version link content hash");
  assert_eq!(pulled_hash.len(), 64, "file version link must carry SHA-256 hex");
  assert!(
    pulled_hash.chars().all(|c| c.is_ascii_hexdigit()),
    "file version link hash must be hex"
  );

  let second_run_id = create_run(&store, &profile).await;
  let second = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    second_run_id,
  )
  .await
  .expect("second no-change run");
  assert_eq!(second["status"], "Completed");
  assert_eq!(second["filesPulled"], 0, "unchanged file must not be pulled again");
  assert_eq!(
    second["fileExecPulled"], 0,
    "unchanged file must not rewrite blob storage"
  );
  assert_eq!(
    second["versionLinksCreated"], 0,
    "no-change run must not create provenance noise"
  );

  let active_bindings: i64 = sqlx::query_scalar(
    "SELECT COUNT(*)::bigint FROM git_sync_file_bindings WHERE profile_id = $1 AND repo_path = $2 AND tombstoned = false",
  )
  .bind(profile.id)
  .bind(REPO_PATH)
  .fetch_one(&pool)
  .await
  .expect("active binding count");
  assert_eq!(active_bindings, 1, "no-change run must not duplicate bindings");

  git_repo.remove_remote_file(REPO_PATH);
  let third_run_id = create_run(&store, &profile).await;
  let third = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    third_run_id,
  )
  .await
  .expect("delete-from-myoxus run");
  assert_eq!(third["status"], "Completed");
  assert_eq!(third["filesDeleted"], 1);
  assert!(
    blob_storage.contains(&format!("{workspace_id}/{expected_blob_key}")),
    "runner finalization must retain content-addressed bytes for reference-aware GC"
  );

  let active_after_delete: i64 = sqlx::query_scalar(
    "SELECT COUNT(*)::bigint FROM git_sync_file_bindings WHERE profile_id = $1 AND tombstoned = false",
  )
  .bind(profile.id)
  .fetch_one(&pool)
  .await
  .expect("active binding count after delete");
  let baselines_after_delete: i64 =
    sqlx::query_scalar("SELECT COUNT(*)::bigint FROM git_sync_file_baselines WHERE profile_id = $1")
      .bind(profile.id)
      .fetch_one(&pool)
      .await
      .expect("baseline count after delete");
  assert_eq!(active_after_delete, 0, "delete run must tombstone the file binding");
  assert_eq!(baselines_after_delete, 0, "delete run must remove the file baseline");

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn runner_pushes_and_deletes_myoxus_file_bindings_to_git() {
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let git_repo = HarnessGitRepo::default();
  let blob_storage = MemoryBlobStorage::default();
  let locks = locking::new_locks();
  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/file-push.git",
    None,
  )
  .await;
  let runner_config = RunnerConfig {
    overview_service: overview_state.workspace_overview_service(),
    repo_base_dir: repo_dir.path().join("repos"),
    crypto_key: app_config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    mime_allowlist_admin: vec!["image/png".to_string()],
    mime_validation_mode: "strict".to_string(),
    ..RunnerConfig::default()
  };

  const PUSH_PATH: &str = "content/assets/from-myoxus.png";
  let blob_key = "from-myoxus";
  let storage_key = myoxus_application::ports::blob::BlobKey::parse(blob_key)
    .unwrap()
    .storage_key(workspace_id);
  blob_storage.put(&storage_key, PNG_BYTES);
  sqlx::query("INSERT INTO blobs (workspace_id,key,size,mime,status) VALUES ($1,$2,$3,'image/png','completed')")
    .bind(workspace_id)
    .bind(blob_key)
    .bind(PNG_BYTES.len() as i64)
    .execute(&pool)
    .await
    .unwrap();
  let doc_id = seed_myoxus_doc(&pool, workspace_id, admin_id, "Image", "").await;
  let mut body = yjs::YjsDocumentBuilder::new("Image");
  body.push_image(blob_key, "Editor image");
  sqlx::query("UPDATE doc_snapshots SET payload=$3, last_sequence=last_sequence+1, updated_at=now() WHERE workspace_id=$1 AND doc_id=$2")
    .bind(workspace_id).bind(doc_id).bind(body.encode()).execute(&pool).await.unwrap();

  let first_run_id = create_run(&store, &profile).await;
  let first = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    first_run_id,
  )
  .await
  .expect("file push run");
  assert_eq!(first["status"], "Completed");
  assert_eq!(first["filesPushed"], 1);
  assert_eq!(first["fileExecPushed"], 1);
  assert_eq!(
    git_repo.remote_bytes(PUSH_PATH).as_deref(),
    Some(PNG_BYTES),
    "PushToGit must write the Myoxus blob bytes to the Git working tree"
  );
  let baseline_exists: bool = sqlx::query_scalar(
    "SELECT EXISTS(SELECT 1 FROM git_sync_file_baselines WHERE profile_id = $1 AND repo_path = $2 AND blob_key = $3)",
  )
  .bind(profile.id)
  .bind(PUSH_PATH)
  .bind(blob_key)
  .fetch_one(&pool)
  .await
  .expect("file baseline exists");
  assert!(
    baseline_exists,
    "file push must persist a baseline for later delete/conflict decisions"
  );

  sqlx::query("UPDATE git_sync_file_bindings SET tombstoned = true, updated_at = now() WHERE profile_id = $1")
    .bind(profile.id)
    .execute(&pool)
    .await
    .expect("tombstone myoxus file binding");
  let second_run_id = create_run(&store, &profile).await;
  let second = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    second_run_id,
  )
  .await
  .expect("file delete-from-git run");
  assert_eq!(second["status"], "Completed");
  assert_eq!(second["filesDeleted"], 1);
  assert_eq!(second["fileExecDeletedGit"], 1);
  assert!(
    git_repo.remote_bytes(PUSH_PATH).is_none(),
    "tombstoned Myoxus file binding must delete the Git file"
  );
  let baseline_after_delete: bool =
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM git_sync_file_baselines WHERE profile_id = $1 AND repo_path = $2)")
      .bind(profile.id)
      .bind(PUSH_PATH)
      .fetch_one(&pool)
      .await
      .expect("file baseline after delete");
  assert!(
    !baseline_after_delete,
    "file delete must remove the stale file baseline"
  );

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn runner_denies_blocked_git_file_without_binding_or_blob_write() {
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let git_repo = HarnessGitRepo::with_file("content/assets/malware.exe", b"MZ\x00blocked");
  let blob_storage = MemoryBlobStorage::default();
  let locks = locking::new_locks();
  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/file-mime.git",
    None,
  )
  .await;
  let runner_config = RunnerConfig {
    overview_service: overview_state.workspace_overview_service(),
    repo_base_dir: repo_dir.path().join("repos"),
    crypto_key: app_config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    mime_allowlist_admin: vec!["image/png".to_string()],
    mime_validation_mode: "strict".to_string(),
    ..RunnerConfig::default()
  };

  let run_id = create_run(&store, &profile).await;
  let result = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    run_id,
  )
  .await
  .expect("mime denied file run");
  assert_eq!(result["status"], "Completed");
  assert_eq!(result["filesDenied"], 1);
  assert_eq!(result["filesPulled"], 0);
  assert_eq!(result["fileExecPulled"], 0);
  let bindings: i64 = sqlx::query_scalar("SELECT COUNT(*)::bigint FROM git_sync_file_bindings WHERE profile_id = $1")
    .bind(profile.id)
    .fetch_one(&pool)
    .await
    .expect("file binding count");
  assert_eq!(bindings, 0, "MIME-denied files must not create file bindings");

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn runner_persists_file_conflict_when_git_and_myoxus_blob_changed() {
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let git_repo = HarnessGitRepo::with_file("content/assets/conflict.png", b"\x89PNG\r\n\x1a\ngit-side");
  let blob_storage = MemoryBlobStorage::default();
  let locks = locking::new_locks();
  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/file-conflict.git",
    None,
  )
  .await;
  let runner_config = RunnerConfig {
    overview_service: overview_state.workspace_overview_service(),
    repo_base_dir: repo_dir.path().join("repos"),
    crypto_key: app_config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    mime_allowlist_admin: vec!["image/png".to_string()],
    mime_validation_mode: "strict".to_string(),
    ..RunnerConfig::default()
  };

  let blob_key = "workspace-files/conflict.png";
  let baseline_bytes = b"\x89PNG\r\n\x1a\nbaseline";
  let myoxus_bytes = b"\x89PNG\r\n\x1a\nmyoxus-side";
  blob_storage.put(blob_key, myoxus_bytes);
  seed_file_binding(
    &pool,
    &profile,
    blob_key,
    "content/assets/conflict.png",
    myoxus_bytes,
    false,
  )
  .await;
  seed_file_baseline(&pool, &profile, blob_key, "content/assets/conflict.png", baseline_bytes).await;

  let run_id = create_run(&store, &profile).await;
  let result = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    run_id,
  )
  .await
  .expect("file conflict run");
  assert_eq!(result["status"], "Completed");
  assert_eq!(result["filesConflicted"], 1);
  assert_eq!(result["fileExecErrors"], 0);
  let conflict: (String, String, String) = sqlx::query_as(
    "SELECT git_hash, myoxus_hash, baseline_hash FROM git_sync_file_conflicts WHERE profile_id = $1 AND repo_path = 'content/assets/conflict.png'",
  )
  .bind(profile.id)
  .fetch_one(&pool)
  .await
  .expect("file conflict row");
  assert_eq!(conflict.0, file_hash(b"\x89PNG\r\n\x1a\ngit-side"));
  assert_eq!(conflict.1, file_hash(myoxus_bytes));
  assert_eq!(conflict.2, file_hash(baseline_bytes));

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn runner_rechecks_current_policy_before_git_io() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  cleanup_git_sync_policy(&pool).await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let git_repo = HarnessGitRepo::default();
  let blob_storage = MemoryBlobStorage::default();
  let locks = locking::new_locks();

  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/policy-runner.git",
    None,
  )
  .await;
  let runner_config = RunnerConfig {
    overview_service: overview_state.workspace_overview_service(),
    repo_base_dir: repo_dir.path().join("repos"),
    static_policy: app_config.git_sync.clone(),
    config_overrides: Arc::new(tokio::sync::RwLock::new(
      myoxus_api::config_reload::ConfigOverrides::new(HashMap::from([
        ("git_sync.enabled".to_string(), json!(true)),
        ("git_sync.allowed_hosts".to_string(), json!(["blocked.example.test"])),
      ])),
    )),
    crypto_key: app_config.crypto.private_key.clone(),
    max_mirror_storage_mb: 0,
    min_free_disk_mb: 0,
    mime_validation_mode: "strict".to_string(),
    ..RunnerConfig::default()
  };
  let run_id = create_run(&store, &profile).await;
  let err = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    run_id,
  )
  .await
  .expect_err("disallowed host must block runner");

  assert!(
    err.to_string().contains("administrator policy"),
    "runner error must explain policy block: {err}"
  );
  assert_eq!(git_repo.clone_count(), 0, "policy block must happen before clone/fetch");
  let run: (String, Option<String>, Option<String>) =
    sqlx::query_as("SELECT status, error_message, error_class FROM git_sync_runs WHERE id = $1")
      .bind(run_id)
      .fetch_one(&pool)
      .await
      .expect("run row");
  assert_eq!(run.0, "Failed");
  assert!(
    run.1.unwrap_or_default().contains("repository host is not allowed"),
    "run error must preserve policy reason"
  );
  assert_eq!(run.2.as_deref(), Some("InternalError"));
  let binding_count: i64 =
    sqlx::query_scalar("SELECT COUNT(*)::bigint FROM git_sync_file_bindings WHERE profile_id = $1")
      .bind(profile.id)
      .fetch_one(&pool)
      .await
      .expect("binding count");
  assert_eq!(binding_count, 0, "blocked runner must not create bindings");

  cleanup_git_sync_policy(&pool).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn runner_rejects_terminal_run_before_git_or_binding_io() {
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let git_repo = HarnessGitRepo::default();
  let blob_storage = MemoryBlobStorage::default();
  let locks = locking::new_locks();
  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/terminal-run.git",
    None,
  )
  .await;
  let run_id = create_run(&store, &profile).await;
  sqlx::query(
    "UPDATE git_sync_runs
     SET status = 'Failed', finished_at = now(), error_class = 'InternalError',
         error_message = 'synthetic terminal test state'
     WHERE id = $1",
  )
  .bind(run_id)
  .execute(&pool)
  .await
  .expect("make run terminal before worker delivery");

  let error = run_sync_with_git_repo(
    &pool,
    &RunnerConfig {
      overview_service: overview_state.workspace_overview_service(),
      repo_base_dir: repo_dir.path().join("repos"),
      crypto_key: app_config.crypto.private_key.clone(),
      min_free_disk_mb: 0,
      max_mirror_storage_mb: 0,
      ..RunnerConfig::default()
    },
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    run_id,
  )
  .await
  .expect_err("terminal run must never execute again");

  assert!(
    error.to_string().contains("terminal, stale, disabled"),
    "admission rejection must explain why execution stopped: {error}"
  );
  assert_eq!(
    git_repo.clone_count(),
    0,
    "terminal run rejection must happen before clone/fetch"
  );
  let binding_count: i64 =
    sqlx::query_scalar("SELECT COUNT(*)::bigint FROM git_sync_document_bindings WHERE profile_id = $1")
      .bind(profile.id)
      .fetch_one(&pool)
      .await
      .expect("binding count");
  assert_eq!(binding_count, 0, "terminal replay must not mutate bindings");
  let status: String = sqlx::query_scalar("SELECT status FROM git_sync_runs WHERE id = $1")
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("terminal run status");
  assert_eq!(status, "Failed", "terminal replay must preserve terminal state");

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn auth_denial_preserves_existing_mirror_and_terminal_replay_performs_no_git_io() {
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let git_repo = HarnessGitRepo::with_file(REPO_PATH, PNG_BYTES);
  let blob_storage = MemoryBlobStorage::default();
  let locks = locking::new_locks();
  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/mirror-recovery.git",
    None,
  )
  .await;
  let runner_config = RunnerConfig {
    overview_service: overview_state.workspace_overview_service(),
    repo_base_dir: repo_dir.path().join("repos"),
    crypto_key: app_config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    mime_allowlist_admin: vec!["image/png".to_string()],
    mime_validation_mode: "strict".to_string(),
    ..RunnerConfig::default()
  };

  let initial_run_id = create_run(&store, &profile).await;
  run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    initial_run_id,
  )
  .await
  .expect("initial sync");
  let mirror_path = runner_config.repo_base_dir.join(profile.id.to_string());
  let physical_guard =
    myoxus_infrastructure::git_sync::acquire_profile_mirror(&runner_config.repo_base_dir, profile.id)
      .await
      .expect("runner released physical mirror ownership after native work");
  assert_eq!(
    physical_guard.mirror_path(),
    std::fs::canonicalize(&runner_config.repo_base_dir)
      .expect("canonical repo base")
      .join(profile.id.to_string())
  );
  assert!(
    physical_guard.lock_path().is_file(),
    "runner must use the stable profile lock file"
  );
  drop(physical_guard);
  add_recovery_state(&git_repo, &mirror_path, REPO_PATH);
  // Model a production adapter's real commit identity. The older harness used
  // a synthetic OID which forced the loader down its full-scan fallback and
  // therefore could not detect the delta-as-state regression.
  let materialized_oid = git_repo.adopt_materialized_head_as_remote(&mirror_path);
  sqlx::query(
    "UPDATE git_sync_runs
     SET commit_before = $2, commit_after = $2, observed_remote_oid = $2
     WHERE id = $1",
  )
  .bind(initial_run_id)
  .bind(&materialized_oid)
  .execute(&pool)
  .await
  .expect("record real harness commit identity");
  let recovery_before = mirror_recovery_snapshot(&git_repo, &mirror_path);
  assert_eq!(
    recovery_before.stashes.len(),
    1,
    "fixture must include an existing stash"
  );
  assert!(
    recovery_before.files.contains_key("recovery-untracked.txt"),
    "fixture must include untracked recovery content"
  );
  let clone_count_before = git_repo.clone_count();
  let fetch_count_before = git_repo.fetch_count();
  let probe_count_before = git_repo.source_probe_count();
  let commit_count_before = git_repo.commit_count();
  let state_counts_before: (i64, i64, i64, i64) = sqlx::query_as(
    "SELECT
       (SELECT COUNT(*)::bigint FROM git_sync_document_bindings WHERE profile_id = $1),
       (SELECT COUNT(*)::bigint
        FROM git_sync_document_bindings binding WHERE binding.baseline_content_hash IS NOT NULL AND binding.profile_id = $1),
       (SELECT COUNT(*)::bigint FROM git_sync_file_bindings WHERE profile_id = $1),
       (SELECT COUNT(*)::bigint FROM git_sync_file_baselines WHERE profile_id = $1)",
  )
  .bind(profile.id)
  .fetch_one(&pool)
  .await
  .expect("binding and baseline counts before denial");
  let file_identity_before: (Uuid, Uuid, String, String, bool, String, String) = sqlx::query_as(
    "SELECT binding.id, baseline.id, binding.blob_key, binding.repo_path,
            binding.tombstoned, binding.content_hash, baseline.content_hash
     FROM git_sync_file_bindings binding
     JOIN git_sync_file_baselines baseline
       ON baseline.profile_id = binding.profile_id
      AND baseline.repo_path = binding.repo_path
     WHERE binding.profile_id = $1 AND binding.repo_path = $2",
  )
  .bind(profile.id)
  .bind(REPO_PATH)
  .fetch_one(&pool)
  .await
  .expect("stable file binding identity before denial");

  git_repo.fail_next_fetch(GitError::Auth("controlled token rejection".to_string()));
  let denied_run_id = create_run(&store, &profile).await;
  let denied = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    denied_run_id,
  )
  .await
  .expect_err("authentication denial must fail the run");
  assert!(!denied.is_retryable(), "authentication denial must be terminal");
  assert_eq!(denied.to_error_class(), myoxus_domain::git_sync::ErrorClass::GitAuth);
  assert_eq!(git_repo.clone_count(), clone_count_before, "denial must never re-clone");
  assert_eq!(
    git_repo.fetch_count(),
    fetch_count_before + 1,
    "one denied fetch is the only remote attempt"
  );
  assert_eq!(
    git_repo.source_probe_count(),
    probe_count_before,
    "denied fetch must stop before source probing"
  );
  assert_eq!(git_repo.commit_count(), commit_count_before, "denial must not commit");
  assert_eq!(
    mirror_recovery_snapshot(&git_repo, &mirror_path),
    recovery_before,
    "denial must preserve HEAD, index, tracked/untracked content and stashes"
  );
  let denied_run: (String, Option<String>) =
    sqlx::query_as("SELECT status, error_class FROM git_sync_runs WHERE id = $1")
      .bind(denied_run_id)
      .fetch_one(&pool)
      .await
      .expect("denied run state");
  assert_eq!(denied_run.0, "Failed");
  assert_eq!(denied_run.1.as_deref(), Some("GitAuth"));
  let state_counts_after: (i64, i64, i64, i64) = sqlx::query_as(
    "SELECT
       (SELECT COUNT(*)::bigint FROM git_sync_document_bindings WHERE profile_id = $1),
       (SELECT COUNT(*)::bigint
        FROM git_sync_document_bindings binding WHERE binding.baseline_content_hash IS NOT NULL AND binding.profile_id = $1),
       (SELECT COUNT(*)::bigint FROM git_sync_file_bindings WHERE profile_id = $1),
       (SELECT COUNT(*)::bigint FROM git_sync_file_baselines WHERE profile_id = $1)",
  )
  .bind(profile.id)
  .fetch_one(&pool)
  .await
  .expect("binding and baseline counts after denial");
  assert_eq!(
    state_counts_after, state_counts_before,
    "denial must not change normal persisted state"
  );

  run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    denied_run_id,
  )
  .await
  .expect_err("terminal replay must be rejected");
  assert_eq!(
    git_repo.fetch_count(),
    fetch_count_before + 1,
    "terminal replay must perform no Git I/O"
  );
  assert_eq!(
    git_repo.clone_count(),
    clone_count_before,
    "terminal replay must not clone"
  );

  let encrypted = crypto::encrypt(
    &app_config.crypto.private_key,
    json!({ "username": "runner-test", "token": "replacement-token" })
      .to_string()
      .as_bytes(),
  )
  .expect("encrypt replacement credential");
  let rotated_profile = store
    .upsert_profile_with_credential(&profile, "runner-test-replacement", &encrypted)
    .await
    .expect("rotate profile credential");
  assert_ne!(
    rotated_profile.credential_id, profile.credential_id,
    "rotation must replace credential identity"
  );

  let recovery_run_id = create_run(&store, &rotated_profile).await;
  let recovered = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    recovery_run_id,
  )
  .await
  .expect("rotated credential must permit a fresh run");
  assert_eq!(recovered["status"], "Completed");
  assert_eq!(
    git_repo.clone_count(),
    clone_count_before,
    "recovery must fetch the existing mirror"
  );

  let noop_run_id = create_run(&store, &rotated_profile).await;
  let noop = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    noop_run_id,
  )
  .await
  .expect("immediate no-op run");
  assert_eq!(noop["status"], "Completed");
  assert_eq!(noop["docsCreated"], 0);
  assert_eq!(noop["docsUpdated"], 0);
  assert_eq!(noop["docsDeleted"], 0);
  assert_eq!(noop["filesPulled"], 0);
  assert_eq!(noop["filesPushed"], 0);
  assert_eq!(noop["filesDeleted"], 0);
  assert_eq!(
    git_repo.clone_count(),
    clone_count_before,
    "no-op must retain mirror identity"
  );
  let file_identity_after: (Uuid, Uuid, String, String, bool, String, String) = sqlx::query_as(
    "SELECT binding.id, baseline.id, binding.blob_key, binding.repo_path,
            binding.tombstoned, binding.content_hash, baseline.content_hash
     FROM git_sync_file_bindings binding
     JOIN git_sync_file_baselines baseline
       ON baseline.profile_id = binding.profile_id
      AND baseline.repo_path = binding.repo_path
     WHERE binding.profile_id = $1 AND binding.repo_path = $2",
  )
  .bind(profile.id)
  .bind(REPO_PATH)
  .fetch_one(&pool)
  .await
  .expect("stable file binding identity after recovery and no-op");
  assert_eq!(
    file_identity_after, file_identity_before,
    "recovery and an unchanged source must preserve binding/baseline identity and active state"
  );

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn source_probe_denial_preserves_recovery_state_and_transient_fetch_retries_same_run() {
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let git_repo = HarnessGitRepo::with_file(REPO_PATH, PNG_BYTES);
  let blob_storage = MemoryBlobStorage::default();
  let locks = locking::new_locks();
  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/source-observation.git",
    None,
  )
  .await;
  let runner_config = RunnerConfig {
    overview_service: overview_state.workspace_overview_service(),
    repo_base_dir: repo_dir.path().join("repos"),
    crypto_key: app_config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    mime_allowlist_admin: vec!["image/png".to_string()],
    mime_validation_mode: "strict".to_string(),
    ..RunnerConfig::default()
  };

  let initial_run_id = create_run(&store, &profile).await;
  run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    initial_run_id,
  )
  .await
  .expect("initial sync");
  let mirror_path = runner_config.repo_base_dir.join(profile.id.to_string());
  add_recovery_state(&git_repo, &mirror_path, REPO_PATH);
  let recovery_before = mirror_recovery_snapshot(&git_repo, &mirror_path);
  let clone_count_before = git_repo.clone_count();

  git_repo.fail_next_source_probe(GitError::Auth("controlled source probe rejection".to_string()));
  let denied_run_id = create_run(&store, &profile).await;
  let denied = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    denied_run_id,
  )
  .await
  .expect_err("source probe denial must fail");
  assert_eq!(denied.to_error_class(), myoxus_domain::git_sync::ErrorClass::GitAuth);
  assert_eq!(
    git_repo.clone_count(),
    clone_count_before,
    "probe denial must not clone"
  );
  assert_eq!(
    mirror_recovery_snapshot(&git_repo, &mirror_path),
    recovery_before,
    "probe denial must happen before stash/reset/checkout"
  );

  git_repo.fail_next_fetch(GitError::Network("controlled transient fetch failure".to_string()));
  let retry_run_id = create_run(&store, &profile).await;
  let transient = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    retry_run_id,
  )
  .await
  .expect_err("transient fetch must release the run for retry");
  assert!(transient.is_retryable());
  assert_eq!(
    store.get_run(retry_run_id).await.expect("retry run").status,
    RunStatus::Pending
  );
  let recovered = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    retry_run_id,
  )
  .await
  .expect("same run must complete after the transient transport recovers");
  assert_eq!(recovered["status"], "Completed");
  assert_eq!(
    git_repo.clone_count(),
    clone_count_before,
    "transient recovery must not clone"
  );

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn runner_releases_transient_failure_for_one_exact_retry() {
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let git_repo = HarnessGitRepo::default().fail_next_clones(1);
  let blob_storage = MemoryBlobStorage::default();
  let locks = locking::new_locks();
  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/retry-run.git",
    None,
  )
  .await;
  let run_id = create_run(&store, &profile).await;
  let runner_config = RunnerConfig {
    overview_service: overview_state.workspace_overview_service(),
    repo_base_dir: repo_dir.path().join("repos"),
    crypto_key: app_config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    ..RunnerConfig::default()
  };

  let first_error = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    run_id,
  )
  .await
  .expect_err("injected network failure must be retryable");
  assert!(first_error.is_retryable());
  let released = store.get_run(run_id).await.expect("released run");
  assert_eq!(
    released.status,
    RunStatus::Pending,
    "retryable attempt must atomically release Running back to Pending"
  );
  let canonical_mirror = runner_config.repo_base_dir.join(profile.id.to_string());
  assert!(
    !canonical_mirror.exists(),
    "failed first clone must never leave a partial canonical mirror"
  );
  let staging_profile = runner_config
    .repo_base_dir
    .join(".staging")
    .join(profile.id.to_string());
  let failed_staging = std::fs::read_dir(&staging_profile)
    .expect("failed staging profile directory")
    .collect::<Result<Vec<_>, _>>()
    .expect("failed staging entries");
  assert_eq!(failed_staging.len(), 1, "failed attempt remains uniquely inspectable");
  assert!(failed_staging[0].path().join("ownership.json").is_file());

  let second = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &git_repo,
    profile.id,
    run_id,
  )
  .await
  .expect("second delivery must claim and complete the same run");
  assert_eq!(second["status"], "Completed");
  assert_eq!(git_repo.clone_count(), 2);
  assert!(
    canonical_mirror.join(".git").is_dir(),
    "retry publishes one complete mirror"
  );
  assert_eq!(
    std::fs::read_dir(&staging_profile)
      .expect("staging profile after retry")
      .count(),
    1,
    "successful retry removes only its own staging container"
  );
  let completed = store.get_run(run_id).await.expect("completed retry run");
  assert_eq!(completed.status, RunStatus::Completed);
  assert!(completed.error_message.is_none());
  assert!(completed.error_class.is_none());
  assert_eq!(
    completed.job_id, released.job_id,
    "retry must preserve queue correlation"
  );

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn runner_applies_disk_preflight_before_git_io_and_honors_profile_override() {
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let git_repo = HarnessGitRepo::default();
  let blob_storage = MemoryBlobStorage::default();
  let locks = locking::new_locks();
  let repo_base_dir = repo_dir.path().join("repos");
  tokio::fs::create_dir_all(&repo_base_dir).await.expect("repo base dir");
  tokio::fs::write(repo_base_dir.join("existing-mirror.bin"), vec![7_u8; 2 * 1024 * 1024])
    .await
    .expect("inflate repo base dir");

  let blocked_profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/disk-blocked.git",
    None,
  )
  .await;
  let blocked_config = RunnerConfig {
    overview_service: overview_state.workspace_overview_service(),
    repo_base_dir: repo_base_dir.clone(),
    static_policy: app_config.git_sync.clone(),
    crypto_key: app_config.crypto.private_key.clone(),
    max_mirror_storage_mb: 1,
    min_free_disk_mb: 0,
    mime_validation_mode: "strict".to_string(),
    ..RunnerConfig::default()
  };
  let blocked_run_id = create_run(&store, &blocked_profile).await;
  let blocked = run_sync_with_git_repo(
    &pool,
    &blocked_config,
    &locks,
    &blob_storage,
    &git_repo,
    blocked_profile.id,
    blocked_run_id,
  )
  .await
  .expect_err("global mirror limit must block runner");
  assert!(
    blocked.to_string().contains("storage limit exceeded"),
    "disk error must mention storage limit: {blocked}"
  );
  assert_eq!(
    git_repo.clone_count(),
    0,
    "global disk preflight failure must happen before clone/fetch"
  );

  let override_profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    helpers::create_workspace(&pool, admin_id).await,
    admin_id,
    "https://example.test/myoxus/disk-override.git",
    Some(0),
  )
  .await;
  let override_run_id = create_run(&store, &override_profile).await;
  let override_result = run_sync_with_git_repo(
    &pool,
    &blocked_config,
    &locks,
    &blob_storage,
    &git_repo,
    override_profile.id,
    override_run_id,
  )
  .await
  .expect("profile override 0 must disable mirror-size limit for this profile");
  assert_eq!(override_result["status"], "Completed");
  assert_eq!(git_repo.clone_count(), 1, "override run must reach clone/fetch");

  let min_free_profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    helpers::create_workspace(&pool, admin_id).await,
    admin_id,
    "https://example.test/myoxus/min-free.git",
    Some(0),
  )
  .await;
  let min_free_config = RunnerConfig {
    overview_service: overview_state.workspace_overview_service(),
    repo_base_dir,
    static_policy: app_config.git_sync.clone(),
    crypto_key: app_config.crypto.private_key.clone(),
    max_mirror_storage_mb: 0,
    min_free_disk_mb: 1_000_000_000,
    mime_validation_mode: "strict".to_string(),
    ..RunnerConfig::default()
  };
  let min_free_run_id = create_run(&store, &min_free_profile).await;
  let min_free = run_sync_with_git_repo(
    &pool,
    &min_free_config,
    &locks,
    &blob_storage,
    &git_repo,
    min_free_profile.id,
    min_free_run_id,
  )
  .await
  .expect_err("unreachable min_free_disk_mb must block runner");
  assert!(
    min_free.to_string().contains("insufficient free disk space"),
    "disk error must mention free space: {min_free}"
  );
  assert_eq!(
    git_repo.clone_count(),
    1,
    "min-free preflight failure must not perform another clone/fetch"
  );

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn dko08_single_wave_content_only_cutover_removes_excluded_kinds_updates_referrers_and_fences_pull_only() {
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let outbound_ws = helpers::create_workspace(&pool, admin_id).await;
  let pull_ws = helpers::create_workspace(&pool, admin_id).await;
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let locks = locking::new_locks();
  let blob_storage = MemoryBlobStorage::default();

  // ── Part A: Outbound (Bidirectional) single-wave cutover ──────────────────
  let outbound_repo_url = format!("https://example.test/myoxus/dko08-outbound-{outbound_ws}.git");
  let outbound_profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    outbound_ws,
    admin_id,
    &outbound_repo_url,
    None,
  )
  .await;

  let content_id = seed_myoxus_doc(&pool, outbound_ws, admin_id, "Referrer", "placeholder").await;
  let tmpl_id = seed_myoxus_doc(&pool, outbound_ws, admin_id, "Template Doc", "Template body").await;
  let guide_id = seed_myoxus_doc(&pool, outbound_ws, admin_id, "Guide Doc", "Guide body").await;
  let overview_id = seed_myoxus_doc(
    &pool,
    outbound_ws,
    admin_id,
    "Workspace Overview Intro",
    "Root Overview Introduction Prose",
  )
  .await;
  let row_id = seed_myoxus_doc(&pool, outbound_ws, admin_id, "Row Doc", "Row body").await;

  for (doc_id, ext, kind) in [
    (content_id, "Dko08Referrer1", "content"),
    (tmpl_id, "Dko08Template1", "template"),
    (guide_id, "Dko08Guide1", "guide"),
    (overview_id, "Dko08Overview1", "overview"),
    (row_id, "Dko08Row1", "database_row"),
  ] {
    let mut tx = pool.begin().await.expect("begin doc_kind tx");
    if kind == "template" {
      sqlx::query("INSERT INTO document_template_state (doc_id, state, source) VALUES ($1, 'managed', 'document')")
        .bind(doc_id)
        .execute(&mut *tx)
        .await
        .expect("insert template state");
    } else if kind == "guide" {
      sqlx::query("SET LOCAL myoxus.guide_classification_write = 'on'")
        .execute(&mut *tx)
        .await
        .expect("enable guide classification context");
    }
    sqlx::query(
      "UPDATE docs SET external_id = $2, doc_kind = $3, updated_at = now() - interval '10 minutes' WHERE id = $1",
    )
    .bind(doc_id)
    .bind(ext)
    .bind(kind)
    .execute(&mut *tx)
    .await
    .expect("set doc_kind and aged updated_at");
    sqlx::query("UPDATE doc_snapshots SET updated_at = now() - interval '10 minutes' WHERE doc_id = $1")
      .bind(doc_id)
      .execute(&mut *tx)
      .await
      .expect("age doc snapshot");
    tx.commit().await.expect("commit doc_kind tx");
  }
  sqlx::query(
    "INSERT INTO workspace_overview_documents (workspace_id, folder_id, doc_id)
     VALUES ($1, NULL, $2)",
  )
  .bind(outbound_ws)
  .bind(overview_id)
  .execute(&pool)
  .await
  .expect("register root overview introduction");

  // Put native Myoxus references in `Referrer` pointing to both `template` and `overview`.
  let mut ref_builder = yjs::YjsDocumentBuilder::new("Referrer");
  let mut tmpl_seg = yjs::YjsTextSegment::plain(" ");
  tmpl_seg.reference = Some(yjs::MarkdownDocumentReference {
    page_id: "Dko08Template1".to_string(),
    title: Some("Template Link".to_string()),
    description: None,
    params: None,
  });
  let mut overview_seg = yjs::YjsTextSegment::plain(" ");
  overview_seg.reference = Some(yjs::MarkdownDocumentReference {
    page_id: "Dko08Overview1".to_string(),
    title: Some("Overview Link".to_string()),
    description: None,
    params: None,
  });
  ref_builder.push_paragraph(&[
    yjs::YjsTextSegment::plain("See "),
    tmpl_seg,
    yjs::YjsTextSegment::plain(" and "),
    overview_seg,
  ]);
  sqlx::query(
    "UPDATE doc_snapshots
     SET payload = $2, last_sequence = last_sequence + 1, updated_at = now() - interval '10 minutes'
     WHERE doc_id = $1",
  )
  .bind(content_id)
  .bind(ref_builder.encode())
  .execute(&pool)
  .await
  .expect("install referrer payload");

  // Pre-seed previous Completed run AFTER all aged doc timestamps so an incremental
  // delta run without `force_full_projection` would skip re-projecting `Referrer`.
  let prev_run_id = Uuid::new_v4();
  let baseline_oid = "1111111111111111111111111111111111111111";
  sqlx::query(
    "INSERT INTO git_sync_runs
       (id, profile_id, direction, trigger_source, status, started_at, finished_at, commit_before, commit_after, observed_remote_oid)
     VALUES ($1, $2, 'Bidirectional', 'Manual', 'Completed', now() - interval '1 minute', now() - interval '30 seconds', $3, $3, $3)",
  )
  .bind(prev_run_id)
  .bind(outbound_profile.id)
  .bind(baseline_oid)
  .execute(&pool)
  .await
  .expect("seed previous completed run");

  // Seed pre-cutover active bindings, baselines, remote files, and manifest for all 5 docs.
  let stale_referrer_body = "See [Template Link](template-doc.md) and [Overview Link](workspace-overview-intro.md)\n";
  let entries = [
    (content_id, "Referrer", "content/referrer.md", stale_referrer_body),
    (tmpl_id, "Template Doc", "content/template-doc.md", "Template body\n"),
    (guide_id, "Guide Doc", "content/guide-doc.md", "Guide body\n"),
    (
      overview_id,
      "Workspace Overview Intro",
      "content/workspace-overview-intro.md",
      "Root Overview Introduction Prose\n",
    ),
    (row_id, "Row Doc", "content/row-doc.md", "Row body\n"),
  ];
  let mut remote_files: Vec<(String, Vec<u8>)> = Vec::new();
  let mut manifest_docs = Vec::new();
  let mut binding_ids_by_doc = std::collections::HashMap::new();
  for (doc_id, title, repo_path, body) in entries {
    let binding_id = Uuid::new_v4();
    let sync_id = Uuid::new_v4();
    let hash = content_hash(body);
    binding_ids_by_doc.insert(doc_id, binding_id);
    sqlx::query(
      "INSERT INTO git_sync_document_bindings
         (id, profile_id, workspace_id, doc_id, sync_id, repo_path, last_commit_oid, content_hash, structure_hash, tombstone,
          baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at, baseline_captured_at)
       VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, false, $8, $7, now() - interval '10 minutes', now() - interval '1 minute')",
    )
    .bind(binding_id)
    .bind(outbound_profile.id)
    .bind(outbound_ws)
    .bind(doc_id)
    .bind(sync_id)
    .bind(repo_path)
    .bind(baseline_oid)
    .bind(&hash)
    .bind(projection::structure_hash(repo_path, title))
    .execute(&pool)
    .await
    .expect("seed pre-cutover binding");
    let fm = export::ExportFrontmatter {
      sync_id,
      doc_id,
      workspace_id: outbound_ws,
      title: title.to_string(),
    };
    remote_files.push((
      repo_path.to_string(),
      export::compose_markdown_file(&fm, body).into_bytes(),
    ));
    manifest_docs.push(export::GitSyncManifestDocument {
      doc_id,
      repo_path: repo_path.to_string(),
      title: title.to_string(),
      content_hash: hash,
      organizer_entry_id: None,
      organizer_folder_ids: vec![],
      source_format: None,
    });
  }
  let pre_manifest = export::GitSyncManifest::new(outbound_ws, "rev-0".to_string(), vec![], manifest_docs);
  remote_files.push((
    outbound_profile.manifest_path.clone(),
    pre_manifest.to_json().expect("manifest json").into_bytes(),
  ));
  let file_refs: Vec<(&str, &[u8])> = remote_files.iter().map(|(p, b)| (p.as_str(), b.as_slice())).collect();
  let outbound_repo = HarnessGitRepo::with_files(&file_refs);
  let outbound_dir = TempDir::new().expect("outbound tempdir");
  let outbound_cfg = RunnerConfig {
    overview_service: overview_state.workspace_overview_service(),
    repo_base_dir: outbound_dir.path().join("repos"),
    server_origin: "https://myoxus.test".to_string(),
    crypto_key: app_config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    mime_validation_mode: "strict".to_string(),
    ..RunnerConfig::default()
  };

  let cutover_run_id = create_run(&store, &outbound_profile).await;
  let cutover_res = run_sync_with_git_repo(
    &pool,
    &outbound_cfg,
    &locks,
    &blob_storage,
    &outbound_repo,
    outbound_profile.id,
    cutover_run_id,
  )
  .await
  .expect("single-wave outbound cutover must succeed");
  assert_eq!(cutover_res["status"], "Completed");
  assert_eq!(cutover_res["conflictsFound"], 0);

  // 1. All 4 non-content files removed from Git in one wave.
  for removed in [
    "content/template-doc.md",
    "content/guide-doc.md",
    "content/workspace-overview-intro.md",
    "content/row-doc.md",
  ] {
    assert!(
      outbound_repo.remote_text(removed).is_none(),
      "excluded file {removed} must be deleted from Git in the cutover wave"
    );
  }
  // 2. All 4 excluded bindings tombstoned; content binding remains active.
  for (doc_id, expected_tombstone) in [
    (content_id, false),
    (tmpl_id, true),
    (guide_id, true),
    (overview_id, true),
    (row_id, true),
  ] {
    let tomb: bool = sqlx::query_scalar("SELECT tombstone FROM git_sync_document_bindings WHERE id = $1")
      .bind(binding_ids_by_doc[&doc_id])
      .fetch_one(&pool)
      .await
      .expect("read binding tombstone");
    assert_eq!(tomb, expected_tombstone, "unexpected tombstone state for doc {doc_id}");
  }
  // 3. Manifest contains ONLY `Referrer`; none of the 4 excluded kinds appear.
  let manifest_after: export::GitSyncManifest = serde_json::from_str(
    &outbound_repo
      .remote_text(&outbound_profile.manifest_path)
      .expect("manifest present"),
  )
  .expect("parse manifest");
  let manifest_doc_ids: Vec<Uuid> = manifest_after.documents.iter().map(|d| d.doc_id).collect();
  assert_eq!(manifest_doc_ids, vec![content_id]);
  // 4. README.md retains the overview intro prose and lists Referrer without duplicating excluded docs.
  let readme_path = manifest_after
    .overview
    .as_ref()
    .expect("root overview generated")
    .repo_path
    .as_str();
  let readme = outbound_repo.remote_text(readme_path).expect("README.md text");
  assert!(
    readme.contains("Root Overview Introduction Prose"),
    "README.md must retain overview intro prose: {readme}"
  );
  assert!(readme.contains("Referrer"), "README.md must list ordinary content doc");
  for excluded_title in ["Template Doc", "Guide Doc", "Workspace Overview Intro", "Row Doc"] {
    assert!(
      !readme.contains(excluded_title),
      "README.md table must not duplicate excluded doc `{excluded_title}`: {readme}"
    );
  }
  // 5. Unchanged referrer was re-projected via `force_full_projection`: zero stale relative links!
  let reprojected = outbound_repo
    .remote_text("content/referrer.md")
    .expect("referrer file retained");
  assert!(
    !reprojected.contains("template-doc.md"),
    "stale relative link to removed template must be cleared: {reprojected}"
  );
  assert!(
    !reprojected.contains("workspace-overview-intro.md"),
    "stale relative link to removed standalone overview file must be cleared: {reprojected}"
  );
  assert!(
    reprojected.contains(&format!("https://myoxus.test/workspace/{outbound_ws}/Dko08Overview1")),
    "authorized overview reference must resolve to canonical workspace URL: {reprojected}"
  );
  // 6. `force_full_projection` cleared atomically in `commit_post_push`.
  let reloaded_profile = store.get_profile(outbound_profile.id).await.expect("reload profile");
  assert!(
    !reloaded_profile.force_full_projection,
    "force_full_projection must be cleared atomically after cutover completes"
  );

  // ── Part B: Pull-only (GitToMyoxus) cutover via Detach + FileScopeExclusion ──
  let pull_repo_url = format!("https://example.test/myoxus/dko08-pull-{pull_ws}.git");
  let mut pull_profile = create_test_profile(&pool, &store, &app_config, pull_ws, admin_id, &pull_repo_url, None).await;
  sqlx::query("UPDATE git_sync_profiles SET sync_direction = 'GitToMyoxus' WHERE id = $1")
    .bind(pull_profile.id)
    .execute(&pool)
    .await
    .expect("switch profile to GitToMyoxus");
  pull_profile = store.get_profile(pull_profile.id).await.expect("reload pull profile");

  let pull_tmpl_id = seed_myoxus_doc(&pool, pull_ws, admin_id, "Pull Template", "Pull template body").await;
  {
    let mut tx = pool.begin().await.expect("begin pull template tx");
    sqlx::query("INSERT INTO document_template_state (doc_id, state, source) VALUES ($1, 'managed', 'document')")
      .bind(pull_tmpl_id)
      .execute(&mut *tx)
      .await
      .expect("insert pull template state");
    sqlx::query("UPDATE docs SET doc_kind = 'template' WHERE id = $1")
      .bind(pull_tmpl_id)
      .execute(&mut *tx)
      .await
      .expect("mark template");
    tx.commit().await.expect("commit pull template tx");
  }
  let pull_binding_id = Uuid::new_v4();
  let pull_sync_id = Uuid::new_v4();
  let pull_body = "Pull template body\n";
  let pull_hash = content_hash(pull_body);
  sqlx::query(
    "INSERT INTO git_sync_document_bindings
       (id, profile_id, workspace_id, doc_id, sync_id, repo_path, last_commit_oid, content_hash, structure_hash, tombstone,
        baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at, baseline_captured_at)
     VALUES ($1, $2, $3, $4, $5, 'content/pull-template.md', $6, $7, $8, false, $7, $6, now(), now())",
  )
  .bind(pull_binding_id)
  .bind(pull_profile.id)
  .bind(pull_ws)
  .bind(pull_tmpl_id)
  .bind(pull_sync_id)
  .bind(baseline_oid)
  .bind(&pull_hash)
  .bind(projection::structure_hash("content/pull-template.md", "Pull Template"))
  .execute(&pool)
  .await
  .expect("seed pull template binding");
  let pull_fm = export::ExportFrontmatter {
    sync_id: pull_sync_id,
    doc_id: pull_tmpl_id,
    workspace_id: pull_ws,
    title: "Pull Template".to_string(),
  };
  let pull_file = export::compose_markdown_file(&pull_fm, pull_body).into_bytes();
  let pull_repo = HarnessGitRepo::with_files(&[("content/pull-template.md", &pull_file)]);
  let pull_dir = TempDir::new().expect("pull tempdir");
  let pull_cfg = RunnerConfig {
    overview_service: overview_state.workspace_overview_service(),
    repo_base_dir: pull_dir.path().join("repos"),
    crypto_key: app_config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    mime_validation_mode: "strict".to_string(),
    ..RunnerConfig::default()
  };

  for attempt in 1..=2 {
    let pull_run_id = create_run(&store, &pull_profile).await;
    let res = run_sync_with_git_repo(
      &pool,
      &pull_cfg,
      &locks,
      &blob_storage,
      &pull_repo,
      pull_profile.id,
      pull_run_id,
    )
    .await
    .expect("pull-only cutover run must succeed without loop or duplicate import");
    assert_eq!(res["status"], "Completed", "attempt {attempt}");
    assert_eq!(res["docsCreated"], 0, "attempt {attempt}: must not re-import duplicate");
    assert_eq!(res["conflictsFound"], 0, "attempt {attempt}: must not create conflict");
  }
  let pull_tomb: bool = sqlx::query_scalar("SELECT tombstone FROM git_sync_document_bindings WHERE id = $1")
    .bind(pull_binding_id)
    .fetch_one(&pool)
    .await
    .expect("read pull tombstone");
  assert!(pull_tomb, "pull-only excluded binding must be tombstoned");
  let exclusions = store.scope_exclusions(pull_profile.id).await.expect("scope exclusions");
  assert!(
    exclusions
      .iter()
      .any(|fence| !fence.is_directory && fence.repo_path.as_str() == "content/pull-template.md"),
    "pull-only cutover must insert a file-level scope exclusion: {exclusions:?}"
  );
  let pull_content_count: i64 = sqlx::query_scalar(
    "SELECT COUNT(*)::bigint FROM docs WHERE workspace_id = $1 AND doc_kind = 'content' AND deleted_at IS NULL",
  )
  .bind(pull_ws)
  .fetch_one(&pool)
  .await
  .expect("count content docs");
  assert_eq!(
    pull_content_count, 0,
    "excluded template must never re-import as content doc"
  );
  assert!(
    pull_repo.remote_text("content/pull-template.md").is_some(),
    "pull-only profile must leave remote file untouched"
  );

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

// ── GSB-08: Causal multi-cycle bidirectional hierarchy regression suite ──────

async fn gsb08_runner_setup(
  prefix: &str,
) -> (
  sqlx::PgPool,
  Uuid,
  Uuid,
  SqlxGitSyncStore,
  GitSyncProfile,
  TempDir,
  RunnerConfig,
  OrganizerService<DocService>,
) {
  let (_app, pool, auth_store, overview_state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;
  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_url = format!("https://example.test/myoxus/{prefix}-{workspace_id}.git");
  let profile = create_test_profile(&pool, &store, &app_config, workspace_id, admin_id, &repo_url, None).await;
  let temp = TempDir::new().expect("mirror tempdir");
  let runner_config = RunnerConfig {
    overview_service: overview_state.workspace_overview_service(),
    repo_base_dir: temp.path().join("repos"),
    server_origin: "https://myoxus.test".to_string(),
    crypto_key: app_config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    mime_validation_mode: "strict".to_string(),
    ..RunnerConfig::default()
  };
  let organizer = OrganizerService::new(DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))));
  (
    pool,
    admin_id,
    workspace_id,
    store,
    profile,
    temp,
    runner_config,
    organizer,
  )
}

fn gsb08_flatten_rows(
  nodes: &[myoxus_application::organizer::OrganizerSnapshotNode],
) -> Vec<myoxus_application::organizer::OrganizerRow> {
  fn visit(
    nodes: &[myoxus_application::organizer::OrganizerSnapshotNode],
    out: &mut Vec<myoxus_application::organizer::OrganizerRow>,
  ) {
    for node in nodes {
      out.push(node.row.clone());
      visit(&node.children, out);
    }
  }
  let mut out = Vec::new();
  visit(nodes, &mut out);
  out
}

async fn gsb08_folder_names_for_doc(
  organizer: &OrganizerService<DocService>,
  pool: &sqlx::PgPool,
  workspace_id: Uuid,
  doc_id: Uuid,
) -> Option<Vec<String>> {
  let external_id: String = sqlx::query_scalar("SELECT external_id FROM docs WHERE id = $1")
    .bind(doc_id)
    .fetch_one(pool)
    .await
    .expect("read external_id");
  let snapshot = organizer.snapshot(workspace_id).await.expect("organizer snapshot");
  let rows = gsb08_flatten_rows(&snapshot.roots);
  let folder_by_id: HashMap<&str, (&str, Option<&str>)> = rows
    .iter()
    .filter(|row| row.is_folder())
    .map(|row| (row.id.as_str(), (row.data.as_str(), row.parent_id.as_deref())))
    .collect();
  let link = rows.iter().find(|row| !row.is_folder() && row.data == external_id)?;
  let mut chain = Vec::new();
  let mut cur = link.parent_id.as_deref();
  while let Some(folder_id) = cur {
    let Some((name, parent)) = folder_by_id.get(folder_id) else {
      break;
    };
    chain.push((*name).to_string());
    cur = *parent;
  }
  chain.reverse();
  Some(chain)
}

/// GSB-08 Scenarios 1 & 4:
/// - Nested Git import (`content/Team/Sub/Alpha.md` plain + `content/Team/Other/Beta.md`
///   with frontmatter and cross-folder relative links) creates Organizer hierarchy + links +
///   broadcasts on Run 1.
/// - Run 2 & Run 3 are exact 0-commit no-ops preserving exact paths and casing.
/// - Creating a new Myoxus document inside imported `Team` folder exports it under
///   `content/Team/` without creating a duplicate `content/team/` directory.
#[tokio::test]
async fn gsb08_nested_git_import_preserves_hierarchy_casing_and_outbound_folder_spelling() {
  let (pool, admin_id, workspace_id, store, profile, _temp, runner_config, organizer) =
    gsb08_runner_setup("gsb08-nested").await;
  let locks = locking::new_locks();
  let blob_storage = MemoryBlobStorage::default();

  let beta_doc_id = Uuid::new_v4();
  let beta_sync_id = Uuid::new_v4();
  let beta_fm = export::ExportFrontmatter {
    sync_id: beta_sync_id,
    doc_id: beta_doc_id,
    workspace_id,
    title: "Beta".to_string(),
  };
  let beta_file = export::compose_markdown_file(&beta_fm, "# Beta\n\nSee [Alpha Link](../Sub/Alpha.md).\n");
  let alpha_file = "# Alpha\n\nSee [Beta Link](../Other/Beta.md).\n";

  let repo = HarnessGitRepo::with_files(&[
    ("content/Team/Sub/Alpha.md", alpha_file.as_bytes()),
    ("content/Team/Other/Beta.md", beta_file.as_bytes()),
  ]);

  let run1_id = create_run(&store, &profile).await;
  let run1 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run1_id)
    .await
    .expect("run 1 nested import");
  assert_eq!(run1["status"], "Completed");
  assert_eq!(run1["docsCreated"], 2);
  assert_eq!(run1["conflictsFound"], 0);
  assert!(
    run1["foldersSynced"].as_i64().unwrap_or(0) >= 3,
    "expected Team/Sub/Other folders synced: {run1}"
  );

  let bindings = store.get_bindings_by_profile(profile.id).await.expect("bindings");
  let alpha_binding = bindings
    .iter()
    .find(|b| b.repo_path == "content/Team/Sub/Alpha.md")
    .expect("Alpha binding preserves exact path and casing");
  let beta_binding = bindings
    .iter()
    .find(|b| b.repo_path == "content/Team/Other/Beta.md")
    .expect("Beta binding preserves exact path and casing");

  assert_eq!(
    gsb08_folder_names_for_doc(&organizer, &pool, workspace_id, alpha_binding.doc_id).await,
    Some(vec!["Team".to_string(), "Sub".to_string()])
  );
  assert_eq!(
    gsb08_folder_names_for_doc(&organizer, &pool, workspace_id, beta_binding.doc_id).await,
    Some(vec!["Team".to_string(), "Other".to_string()])
  );

  // Verify Organizer broadcast outbox row was emitted atomically.
  let organizer_key = format!("db${workspace_id}$folders");
  let organizer_doc_id: Uuid = sqlx::query_scalar("SELECT id FROM docs WHERE workspace_id = $1 AND external_id = $2")
    .bind(workspace_id)
    .bind(&organizer_key)
    .fetch_one(&pool)
    .await
    .expect("organizer doc row");
  let org_broadcasts: i64 = sqlx::query_scalar(
    "SELECT COUNT(*)::bigint FROM outbox_events
     WHERE event_type = 'workspace_doc_broadcast'
       AND aggregate_id = $1
       AND payload->>'workspaceId' = $2",
  )
  .bind(organizer_doc_id.to_string())
  .bind(workspace_id.to_string())
  .fetch_one(&pool)
  .await
  .expect("count organizer broadcasts");
  assert!(
    org_broadcasts >= 1,
    "inbound Organizer mutation must emit workspace_doc_broadcast"
  );

  // Verify manifest records exact folder `repo_dir` casing and overview paths.
  let manifest: export::GitSyncManifest =
    serde_json::from_str(&repo.remote_text(&profile.manifest_path).expect("manifest present")).expect("parse manifest");
  assert!(
    manifest
      .folders
      .iter()
      .any(|f| f.repo_dir.as_deref() == Some("Team/Sub")),
    "manifest must preserve repo_dir Team/Sub: {:?}",
    manifest.folders
  );
  assert!(
    repo.remote_text("content/Team/Sub/Alpha.md").is_some(),
    "Git path must stay nested with exact casing"
  );
  assert!(
    repo.remote_text("content/alpha.md").is_none(),
    "nested file must never be flattened to content/alpha.md"
  );

  // Run 2 & Run 3 must be exact 0-commit no-ops.
  let commits_after_run1 = repo.commit_count();
  for attempt in 2..=3 {
    let run_id = create_run(&store, &profile).await;
    let res = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run_id)
      .await
      .expect("subsequent noop run");
    assert_eq!(res["status"], "Completed", "run {attempt}");
    assert_eq!(res["docsCreated"], 0, "run {attempt}");
    assert_eq!(res["docsUpdated"], 0, "run {attempt}");
    assert_eq!(res["conflictsFound"], 0, "run {attempt}");
    assert_eq!(
      repo.commit_count(),
      commits_after_run1,
      "run {attempt} must be an exact 0-commit no-op"
    );
    assert!(repo.remote_text("content/Team/Sub/Alpha.md").is_some());
    assert!(repo.remote_text("content/Team/Other/Beta.md").is_some());
  }

  // Scenario 4: create a new Myoxus doc inside the imported `Team` folder.
  let team_snap = organizer.snapshot(workspace_id).await.expect("snapshot");
  let team_folder_id = gsb08_flatten_rows(&team_snap.roots)
    .into_iter()
    .find(|row| row.is_folder() && row.data == "Team" && row.parent_id.is_none())
    .expect("imported Team folder")
    .id;
  let gamma_id = seed_myoxus_doc(&pool, workspace_id, admin_id, "Gamma Notes", "# Gamma Notes\n\nBody.\n").await;
  let gamma_ext: String = sqlx::query_scalar("SELECT external_id FROM docs WHERE id = $1")
    .bind(gamma_id)
    .fetch_one(&pool)
    .await
    .expect("gamma external_id");
  organizer
    .create_link(
      workspace_id,
      CreateOrganizerLink {
        id: "gamma-link".to_string(),
        parent_id: team_folder_id,
        link_type: OrganizerLinkType::Doc,
        target_id: gamma_ext,
        target_workspace_id: None,
        index: None,
      },
    )
    .await
    .expect("link gamma inside Team");

  let run4_id = create_run(&store, &profile).await;
  let run4 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run4_id)
    .await
    .expect("run 4 outbound doc inside imported Team folder");
  assert_eq!(run4["status"], "Completed");
  assert_eq!(run4["docsCreated"], 1);
  assert!(
    repo.remote_text("content/Team/gamma-notes.md").is_some(),
    "new doc inside Team must export under content/Team/ preserving folder casing"
  );
  let has_lowercase_team = repo
    .files
    .lock()
    .expect("files")
    .keys()
    .any(|k| k.starts_with("content/team/"));
  assert!(
    !has_lowercase_team,
    "must not create duplicate lowercase content/team/ directory"
  );

  // Follow-up run converges to 0 commits.
  let commits_after_run4 = repo.commit_count();
  let run5_id = create_run(&store, &profile).await;
  let run5 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run5_id)
    .await
    .expect("run 5 noop");
  assert_eq!(run5["status"], "Completed");
  assert_eq!(repo.commit_count(), commits_after_run4);

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

/// GSB-08 Scenario 2:
/// Upgraded pre-1131 binding (`baseline_myoxus_path = NULL`, doc at Organizer root while
/// `repo_path = content/Legacy/Note.md`) heals Organizer placement into `Legacy` on Run 1
/// without modifying Git; Run 2 is a 0-commit no-op.
#[tokio::test]
async fn gsb08_pre_1131_binding_heals_organizer_without_touching_git() {
  let (pool, admin_id, workspace_id, store, profile, _temp, runner_config, organizer) =
    gsb08_runner_setup("gsb08-pre1131").await;
  let locks = locking::new_locks();
  let blob_storage = MemoryBlobStorage::default();

  let body = "# Note\n\nLegacy content.\n";
  let doc_id = seed_myoxus_doc(&pool, workspace_id, admin_id, "Note", body).await;
  let snapshot_payload: Vec<u8> = sqlx::query_scalar("SELECT payload FROM doc_snapshots WHERE doc_id = $1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("read seeded snapshot");
  let projected_body = yjs_to_markdown(&snapshot_payload)
    .expect("project seeded snapshot")
    .expect("markdown result")
    .markdown;
  let binding_id = Uuid::new_v4();
  let sync_id = Uuid::new_v4();
  let hash = content_hash(&projected_body);
  let baseline_oid = "0".repeat(40);
  // Seed pre-1131 binding: baseline_repo_path set, baseline_myoxus_path NULL, doc at Organizer root.
  sqlx::query(
    "INSERT INTO git_sync_document_bindings
       (id, profile_id, workspace_id, doc_id, sync_id, repo_path, last_commit_oid, content_hash, structure_hash,
        tombstone, baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at, baseline_captured_at,
        baseline_repo_path, baseline_myoxus_path)
     VALUES ($1, $2, $3, $4, $5, 'content/Legacy/Note.md', $6, $7, $8, false, $7, $6, now(), now(),
             'content/Legacy/Note.md', NULL)",
  )
  .bind(binding_id)
  .bind(profile.id)
  .bind(workspace_id)
  .bind(doc_id)
  .bind(sync_id)
  .bind(&baseline_oid)
  .bind(&hash)
  .bind(projection::structure_hash("content/Legacy/Note.md", "Note"))
  .execute(&pool)
  .await
  .expect("seed pre-1131 binding");

  let fm = export::ExportFrontmatter {
    sync_id,
    doc_id,
    workspace_id,
    title: "Note".to_string(),
  };
  let git_file = export::compose_markdown_file(&fm, &projected_body);
  let repo = HarnessGitRepo::with_files(&[("content/Legacy/Note.md", git_file.as_bytes())]);

  let run1_id = create_run(&store, &profile).await;
  let run1 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run1_id)
    .await
    .expect("run 1 pre-1131 heal");
  assert_eq!(run1["status"], "Completed");
  assert_eq!(run1["conflictsFound"], 0);
  assert!(
    repo.remote_text("content/Legacy/Note.md").is_some(),
    "Git file must remain at content/Legacy/Note.md (never flattened)"
  );
  assert!(
    repo.remote_text("content/note.md").is_none(),
    "Git file must not be pushed to root"
  );
  assert_eq!(
    gsb08_folder_names_for_doc(&organizer, &pool, workspace_id, doc_id).await,
    Some(vec!["Legacy".to_string()]),
    "pre-1131 heal must place document into Legacy Organizer folder"
  );
  let healed_binding = store.get_binding(binding_id).await.expect("reload binding");
  assert_eq!(healed_binding.repo_path, "content/Legacy/Note.md");
  assert!(
    healed_binding.baseline_myoxus_path.is_some(),
    "baseline_myoxus_path must be seeded after heal"
  );

  let commits_after_heal = repo.commit_count();
  let run2_id = create_run(&store, &profile).await;
  let run2 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run2_id)
    .await
    .expect("run 2 noop");
  assert_eq!(run2["status"], "Completed");
  assert_eq!(repo.commit_count(), commits_after_heal, "run 2 must be 0-commit no-op");

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

/// GSB-08 Scenario 3:
/// A browser-edited document with pending `doc_updates` pulled from Git cleanly supersedes
/// stale `doc_updates` (no resurrected old text) and emits a `doc_updated` search outbox event.
#[tokio::test]
async fn gsb08_git_pull_supersedes_pending_browser_doc_updates_and_emits_search_outbox() {
  let (pool, admin_id, workspace_id, store, profile, _temp, runner_config, _organizer) =
    gsb08_runner_setup("gsb08-browser-updates").await;
  let locks = locking::new_locks();
  let blob_storage = MemoryBlobStorage::default();

  let doc_id = helpers::create_doc(&pool, workspace_id, admin_id).await;
  sqlx::query("UPDATE docs SET title = 'Draft' WHERE id = $1")
    .bind(doc_id)
    .execute(&pool)
    .await
    .expect("set title");
  let mut builder = yjs::YjsDocumentBuilder::new("Draft");
  builder.push_paragraph(&[yjs::YjsTextSegment::plain("Initial compacted v1")]);
  let snapshot = builder.encode_state();
  let sv = builder.state_vector();
  builder.push_paragraph(&[yjs::YjsTextSegment::plain("Stale browser pending update")]);
  let pending_update = builder.encode_diff(&sv);

  sqlx::query(
    "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at)
     VALUES ($1, $2, $3, 1, now())
     ON CONFLICT (doc_id) DO UPDATE SET payload = EXCLUDED.payload, last_sequence = 1, updated_at = now()",
  )
  .bind(doc_id)
  .bind(workspace_id)
  .bind(&snapshot)
  .execute(&pool)
  .await
  .expect("seed snapshot");
  sqlx::query(
    "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence)
     VALUES ($1, $2, $3, 2)",
  )
  .bind(doc_id)
  .bind(workspace_id)
  .bind(&pending_update)
  .execute(&pool)
  .await
  .expect("seed pending browser doc_update");

  let repo = HarnessGitRepo::with_files(&[]);

  // Run 1 pushes merged (snapshot + pending browser update) to Git without compacting doc_updates.
  let run1_id = create_run(&store, &profile).await;
  let run1 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run1_id)
    .await
    .expect("run 1 outbound push");
  assert_eq!(run1["status"], "Completed");
  let binding = store
    .get_bindings_by_profile(profile.id)
    .await
    .expect("bindings")
    .into_iter()
    .find(|b| b.doc_id == doc_id)
    .expect("draft binding");
  let pending_before: i64 = sqlx::query_scalar("SELECT COUNT(*)::bigint FROM doc_updates WHERE doc_id = $1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("count pending before");
  assert_eq!(pending_before, 1, "pending browser update still present before pull");

  // Clear outbox before Run 2 so we prove Run 2 specifically emits doc_updated.
  sqlx::query("DELETE FROM outbox_events WHERE aggregate_id = $1 AND event_type = 'doc_updated'")
    .bind(doc_id.to_string())
    .execute(&pool)
    .await
    .expect("clear prior outbox");

  // Git edits the document to authoritative v2.
  let fm = export::ExportFrontmatter {
    sync_id: binding.sync_id,
    doc_id,
    workspace_id,
    title: "Draft".to_string(),
  };
  let git_v2 = export::compose_markdown_file(&fm, "# Draft\n\nAuthoritative Git v2 only.\n");
  repo.set_remote_file(&binding.repo_path, git_v2.as_bytes());

  let run2_id = create_run(&store, &profile).await;
  let run2 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run2_id)
    .await
    .expect("run 2 pull supersedes pending updates");
  assert_eq!(run2["status"], "Completed");
  assert_eq!(run2["docsUpdated"], 1);
  assert_eq!(run2["conflictsFound"], 0);

  let pending_after: i64 = sqlx::query_scalar("SELECT COUNT(*)::bigint FROM doc_updates WHERE doc_id = $1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("count pending after");
  assert_eq!(
    pending_after, 0,
    "replace_document_snapshot_in_tx must supersede stale doc_updates"
  );

  // Re-reading via loader (merging snapshot + any remaining updates) must not resurrect stale text.
  let loaded = loader::load_myoxus_docs(&pool, workspace_id)
    .await
    .expect("reload docs");
  let payload: Vec<u8> = sqlx::query_scalar("SELECT payload FROM doc_snapshots WHERE doc_id = $1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("snapshot");
  let md = yjs_to_markdown(&payload)
    .expect("decode yjs")
    .expect("markdown")
    .markdown;
  assert!(md.contains("Authoritative Git v2 only"), "got: {md}");
  assert!(
    !md.contains("Stale browser pending update"),
    "stale browser update must never resurrect: {md}"
  );
  assert!(loaded.docs.iter().any(|d| d.doc_id == doc_id));

  let search_outbox: i64 = sqlx::query_scalar(
    "SELECT COUNT(*)::bigint FROM outbox_events WHERE aggregate_id = $1 AND event_type = 'doc_updated'",
  )
  .bind(doc_id.to_string())
  .fetch_one(&pool)
  .await
  .expect("count search outbox");
  assert!(
    search_outbox >= 1,
    "pulling Git update must emit transactional doc_updated search outbox event"
  );

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

/// GSB-08 Scenario 5:
/// Git-side move (`content/Team/Sub/Alpha.md` -> `content/Archive/Alpha.md`, both without
/// and with body edit) moves the Organizer link, converges cross-folder referrer links, and
/// settles to a 0-commit no-op.
#[tokio::test]
async fn gsb08_git_side_move_updates_organizer_and_converges_cross_folder_referrer_links() {
  let (pool, admin_id, workspace_id, store, profile, _temp, runner_config, organizer) =
    gsb08_runner_setup("gsb08-git-move").await;
  let locks = locking::new_locks();
  let blob_storage = MemoryBlobStorage::default();

  let repo = HarnessGitRepo::with_files(&[
    ("content/Team/Sub/Alpha.md", b"# Alpha\n\nAlpha initial.\n"),
    (
      "content/Team/Other/Beta.md",
      b"# Beta\n\nLink to [Alpha](../Sub/Alpha.md).\n",
    ),
  ]);

  let run1_id = create_run(&store, &profile).await;
  let run1 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run1_id)
    .await
    .expect("run 1 import");
  assert_eq!(run1["status"], "Completed");

  let bindings = store.get_bindings_by_profile(profile.id).await.expect("bindings");
  let alpha_doc_id = bindings
    .iter()
    .find(|b| b.repo_path == "content/Team/Sub/Alpha.md")
    .expect("alpha binding")
    .doc_id;
  let alpha_raw = repo.remote_bytes("content/Team/Sub/Alpha.md").expect("alpha bytes");

  // Part A: pure Git move without body edit.
  repo.remove_remote_file("content/Team/Sub/Alpha.md");
  repo.set_remote_file("content/Archive/Alpha.md", &alpha_raw);

  let run2_id = create_run(&store, &profile).await;
  let run2 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run2_id)
    .await
    .expect("run 2 git move without body edit");
  assert_eq!(run2["status"], "Completed");
  assert_eq!(run2["conflictsFound"], 0);
  assert_eq!(
    gsb08_folder_names_for_doc(&organizer, &pool, workspace_id, alpha_doc_id).await,
    Some(vec!["Archive".to_string()]),
    "Organizer link must move into Archive"
  );
  let beta_after_move = repo.remote_text("content/Team/Other/Beta.md").expect("beta present");
  assert!(
    beta_after_move.contains("../../Archive/Alpha.md"),
    "cross-folder referrer link must converge to ../../Archive/Alpha.md: {beta_after_move}"
  );

  let commits_after_run2 = repo.commit_count();
  let run3_id = create_run(&store, &profile).await;
  let run3 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run3_id)
    .await
    .expect("run 3 noop");
  assert_eq!(run3["status"], "Completed");
  assert_eq!(repo.commit_count(), commits_after_run2, "run 3 must be 0-commit no-op");

  // Part B: Git move WITH body edit (`PullAndMoveInMyoxus`).
  let alpha_binding = store
    .get_bindings_by_profile(profile.id)
    .await
    .expect("bindings")
    .into_iter()
    .find(|b| b.doc_id == alpha_doc_id)
    .expect("alpha binding");
  let fm = export::ExportFrontmatter {
    sync_id: alpha_binding.sync_id,
    doc_id: alpha_doc_id,
    workspace_id,
    title: "Alpha".to_string(),
  };
  let edited = export::compose_markdown_file(&fm, "# Alpha\n\nAlpha updated in Done.\n");
  repo.remove_remote_file("content/Archive/Alpha.md");
  repo.set_remote_file("content/Done/Alpha.md", edited.as_bytes());

  let run4_id = create_run(&store, &profile).await;
  let run4 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run4_id)
    .await
    .expect("run 4 pull and move");
  assert_eq!(run4["status"], "Completed");
  assert_eq!(run4["conflictsFound"], 0);
  assert_eq!(
    gsb08_folder_names_for_doc(&organizer, &pool, workspace_id, alpha_doc_id).await,
    Some(vec!["Done".to_string()])
  );
  let alpha_payload: Vec<u8> = sqlx::query_scalar("SELECT payload FROM doc_snapshots WHERE doc_id = $1")
    .bind(alpha_doc_id)
    .fetch_one(&pool)
    .await
    .expect("alpha snapshot");
  let alpha_md = yjs_to_markdown(&alpha_payload).expect("yjs").expect("md").markdown;
  assert!(alpha_md.contains("Alpha updated in Done"), "got: {alpha_md}");
  let beta_after_done = repo.remote_text("content/Team/Other/Beta.md").expect("beta present");
  assert!(
    beta_after_done.contains("../../Done/Alpha.md"),
    "cross-folder referrer link must converge to ../../Done/Alpha.md: {beta_after_done}"
  );

  let commits_after_run4 = repo.commit_count();
  let run5_id = create_run(&store, &profile).await;
  let run5 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run5_id)
    .await
    .expect("run 5 noop");
  assert_eq!(run5["status"], "Completed");
  assert_eq!(repo.commit_count(), commits_after_run4, "run 5 must be 0-commit no-op");

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

/// GSB-08 Scenarios 6 & 7:
/// - Bilateral move creates `RenameVsRename` conflict with both paths; `ManualMerge` is
///   rejected; both `GitWins` and `MyoxusWins` converge to a 0-commit no-op.
/// - Move-vs-edit creates `RenameVsModify` conflict; resolution converges cleanly.
#[tokio::test]
async fn gsb08_structural_conflicts_rename_vs_rename_and_rename_vs_modify_converge() {
  use myoxus_api::git_sync_engine::conflicts::{
    ConflictResolutionContext, ConflictResolutionError, resolve_document_conflict_with_prepared_git_repo,
  };
  use myoxus_application::organizer::UpdateOrganizerLink;
  use myoxus_domain::git_sync::{ConflictResolution, ConflictType};

  let (pool, admin_id, workspace_id, store, profile, _temp, runner_config, organizer) =
    gsb08_runner_setup("gsb08-conflicts").await;
  let locks = locking::new_locks();
  let blob_storage = MemoryBlobStorage::default();

  let repo = HarnessGitRepo::with_files(&[
    ("content/Start/DocA.md", b"# DocA\n\nBody A.\n"),
    ("content/Start/DocB.md", b"# DocB\n\nBody B.\n"),
    ("content/Start/DocC.md", b"# DocC\n\nBody C.\n"),
  ]);
  let run1_id = create_run(&store, &profile).await;
  let run1 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run1_id)
    .await
    .expect("run 1 baseline import");
  assert_eq!(run1["status"], "Completed");

  let bindings = store.get_bindings_by_profile(profile.id).await.expect("bindings");
  let doc_a = bindings
    .iter()
    .find(|b| b.repo_path == "content/Start/DocA.md")
    .expect("DocA")
    .clone();
  let doc_b = bindings
    .iter()
    .find(|b| b.repo_path == "content/Start/DocB.md")
    .expect("DocB")
    .clone();
  let doc_c = bindings
    .iter()
    .find(|b| b.repo_path == "content/Start/DocC.md")
    .expect("DocC")
    .clone();

  // Create target folders in Organizer for Myoxus-side moves.
  for (id, name) in [
    ("myoxus-dest-a", "MyoxusDestA"),
    ("myoxus-dest-b", "MyoxusDestB"),
    ("myoxus-dest-c", "MyoxusDestC"),
  ] {
    organizer
      .create_folder(
        workspace_id,
        CreateOrganizerFolder {
          id: id.to_string(),
          parent_id: None,
          name: name.to_string(),
          index: None,
        },
      )
      .await
      .expect("create folder");
  }
  let move_doc_in_organizer = |doc_id: Uuid, target_folder: &'static str| {
    let organizer = organizer.clone();
    let pool = pool.clone();
    async move {
      let ext: String = sqlx::query_scalar("SELECT external_id FROM docs WHERE id = $1")
        .bind(doc_id)
        .fetch_one(&pool)
        .await
        .expect("ext");
      let snap = organizer.snapshot(workspace_id).await.expect("snap");
      let link_id = gsb08_flatten_rows(&snap.roots)
        .into_iter()
        .find(|r| !r.is_folder() && r.data == ext)
        .expect("doc link")
        .id;
      organizer
        .update_link(
          workspace_id,
          &link_id,
          UpdateOrganizerLink {
            parent_id: Some(target_folder.to_string()),
            ..UpdateOrganizerLink::default()
          },
        )
        .await
        .expect("move link");
    }
  };

  // DocA: bilateral move -> RenameVsRename (will resolve GitWins)
  move_doc_in_organizer(doc_a.doc_id, "myoxus-dest-a").await;
  let bytes_a = repo.remote_bytes("content/Start/DocA.md").expect("DocA bytes");
  repo.remove_remote_file("content/Start/DocA.md");
  repo.set_remote_file("content/GitDestA/DocA.md", &bytes_a);

  // DocB: bilateral move -> RenameVsRename (will resolve MyoxusWins)
  move_doc_in_organizer(doc_b.doc_id, "myoxus-dest-b").await;
  let bytes_b = repo.remote_bytes("content/Start/DocB.md").expect("DocB bytes");
  repo.remove_remote_file("content/Start/DocB.md");
  repo.set_remote_file("content/GitDestB/DocB.md", &bytes_b);

  // DocC: Myoxus move + Git content edit -> RenameVsModify (will resolve GitWins)
  move_doc_in_organizer(doc_c.doc_id, "myoxus-dest-c").await;
  let fm_c = export::ExportFrontmatter {
    sync_id: doc_c.sync_id,
    doc_id: doc_c.doc_id,
    workspace_id,
    title: "DocC".to_string(),
  };
  let edited_c = export::compose_markdown_file(&fm_c, "# DocC\n\nGit edited C.\n");
  repo.set_remote_file("content/Start/DocC.md", edited_c.as_bytes());

  let run2_id = create_run(&store, &profile).await;
  let run2 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run2_id)
    .await
    .expect("run 2 detects structural conflicts");
  assert_eq!(run2["status"], "Completed");
  assert_eq!(run2["conflictsFound"], 3);

  let open_conflicts = store
    .get_conflicts_by_profile(profile.id, true)
    .await
    .expect("open conflicts");
  let conflict_a = open_conflicts
    .iter()
    .find(|c| c.doc_id == doc_a.doc_id)
    .expect("conflict A");
  let conflict_b = open_conflicts
    .iter()
    .find(|c| c.doc_id == doc_b.doc_id)
    .expect("conflict B");
  let conflict_c = open_conflicts
    .iter()
    .find(|c| c.doc_id == doc_c.doc_id)
    .expect("conflict C");

  assert_eq!(conflict_a.conflict_type, ConflictType::RenameVsRename);
  assert_eq!(conflict_a.git_repo_path.as_deref(), Some("content/GitDestA/DocA.md"));
  assert_eq!(
    conflict_a.myoxus_repo_path.as_deref(),
    Some("content/myoxusdesta/doca.md")
  );
  assert_eq!(conflict_b.conflict_type, ConflictType::RenameVsRename);
  assert_eq!(conflict_c.conflict_type, ConflictType::RenameVsModify);

  let res_ctx = ConflictResolutionContext {
    store: &store,
    profile: &profile,
    resolved_by: admin_id,
    blob_storage: Some(&blob_storage),
    config: None,
    policy: None,
    locks: None,
    lock_redis: None,
  };

  // ManualMerge must be rejected on pure RenameVsRename.
  let manual_err = resolve_document_conflict_with_prepared_git_repo(
    &res_ctx,
    conflict_a,
    ConflictResolution::ManualMerge,
    Some("# Merged".to_string()),
    None,
    None,
  )
  .await;
  assert!(
    matches!(manual_err, Err(ConflictResolutionError::InvalidResolution(_))),
    "ManualMerge must be rejected on RenameVsRename: {manual_err:?}"
  );

  // Resolve DocA -> GitWins, DocB -> MyoxusWins, DocC -> GitWins.
  resolve_document_conflict_with_prepared_git_repo(&res_ctx, conflict_a, ConflictResolution::GitWins, None, None, None)
    .await
    .expect("resolve DocA GitWins");
  resolve_document_conflict_with_prepared_git_repo(
    &res_ctx,
    conflict_b,
    ConflictResolution::MyoxusWins,
    None,
    None,
    None,
  )
  .await
  .expect("resolve DocB MyoxusWins");
  resolve_document_conflict_with_prepared_git_repo(&res_ctx, conflict_c, ConflictResolution::GitWins, None, None, None)
    .await
    .expect("resolve DocC GitWins");

  // Verify immediate atomic Organizer & snapshot effects.
  assert_eq!(
    gsb08_folder_names_for_doc(&organizer, &pool, workspace_id, doc_a.doc_id).await,
    Some(vec!["GitDestA".to_string()])
  );
  assert_eq!(
    gsb08_folder_names_for_doc(&organizer, &pool, workspace_id, doc_c.doc_id).await,
    Some(vec!["Start".to_string()])
  );
  let snap_c: Vec<u8> = sqlx::query_scalar("SELECT payload FROM doc_snapshots WHERE doc_id = $1")
    .bind(doc_c.doc_id)
    .fetch_one(&pool)
    .await
    .expect("snap C");
  assert!(
    yjs_to_markdown(&snap_c)
      .expect("yjs")
      .expect("md")
      .markdown
      .contains("Git edited C")
  );

  // Run 3 pushes DocB's MyoxusWins move to Git and deletes GitDestB/DocB.md.
  let run3_id = create_run(&store, &profile).await;
  let run3 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run3_id)
    .await
    .expect("run 3 converge resolutions");
  assert_eq!(run3["status"], "Completed");
  assert_eq!(run3["conflictsFound"], 0);
  assert!(repo.remote_text("content/GitDestA/DocA.md").is_some());
  assert!(repo.remote_text("content/myoxusdestb/docb.md").is_some());
  assert!(
    repo.remote_text("content/GitDestB/DocB.md").is_none(),
    "MyoxusWins must remove conflicting Git path"
  );
  assert!(repo.remote_text("content/Start/DocC.md").is_some());

  // Run 4 must be an exact 0-commit no-op.
  let commits_after_run3 = repo.commit_count();
  let files_before_run4: std::collections::BTreeMap<String, Vec<u8>> = repo
    .files
    .lock()
    .expect("files")
    .iter()
    .map(|(k, v)| (k.clone(), v.clone()))
    .collect();
  let run4_id = create_run(&store, &profile).await;
  let run4 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run4_id)
    .await
    .expect("run 4 noop");
  let files_after_run4: std::collections::BTreeMap<String, Vec<u8>> = repo
    .files
    .lock()
    .expect("files")
    .iter()
    .map(|(k, v)| (k.clone(), v.clone()))
    .collect();
  let changed_keys: Vec<String> = files_before_run4
    .keys()
    .chain(files_after_run4.keys())
    .filter(|k| files_before_run4.get(*k) != files_after_run4.get(*k))
    .cloned()
    .collect();
  assert_eq!(run4["status"], "Completed");
  assert_eq!(run4["conflictsFound"], 0);
  assert_eq!(
    repo.commit_count(),
    commits_after_run3,
    "run 4 must be 0-commit no-op; run4={run4}; changed_keys={changed_keys:?}"
  );

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

/// GSB-08 Scenario 8:
/// `DeleteInMyoxus` removes the doc, Organizer link, active `meta.pages` entry, and emits
/// search outbox cleanup; empty Git-owned folder prunes while folders holding an overview
/// intro, template, database link, scope fence, or remaining partial-session items survive.
#[tokio::test]
async fn gsb08_delete_in_myoxus_cleans_artifacts_and_guards_protected_folders() {
  let (pool, admin_id, workspace_id, store, profile, _temp, mut runner_config, organizer) =
    gsb08_runner_setup("gsb08-delete-prune").await;
  let locks = locking::new_locks();
  let blob_storage = MemoryBlobStorage::default();

  let repo = HarnessGitRepo::with_files(&[
    ("content/EmptyGitOwned/PruneMe.md", b"# PruneMe\n\nGone soon.\n"),
    ("content/OverviewFolder/DocOv.md", b"# DocOv\n\nBody.\n"),
    ("content/TemplateFolder/DocTmpl.md", b"# DocTmpl\n\nBody.\n"),
    ("content/DatabaseFolder/DocDb.md", b"# DocDb\n\nBody.\n"),
    ("content/FenceFolder/DocFence.md", b"# DocFence\n\nBody.\n"),
    ("content/PartialFolder/DocPart.md", b"# DocPart\n\nBody.\n"),
    ("content/KeepFolder/Stay.md", b"# Stay\n\nStays.\n"),
  ]);

  let run1_id = create_run(&store, &profile).await;
  let run1 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run1_id)
    .await
    .expect("run 1 import all folders");
  assert_eq!(run1["status"], "Completed");

  let bindings = store.get_bindings_by_profile(profile.id).await.expect("bindings");
  let prune_doc_id = bindings
    .iter()
    .find(|b| b.repo_path == "content/EmptyGitOwned/PruneMe.md")
    .expect("prune binding")
    .doc_id;
  let prune_ext: String = sqlx::query_scalar("SELECT external_id FROM docs WHERE id = $1")
    .bind(prune_doc_id)
    .fetch_one(&pool)
    .await
    .expect("prune ext");

  let snap = organizer.snapshot(workspace_id).await.expect("organizer snapshot");
  let snap_rows = gsb08_flatten_rows(&snap.roots);
  let folder_id_by_name = |name: &str| -> String {
    snap_rows
      .iter()
      .find(|r| r.is_folder() && r.data == name)
      .unwrap_or_else(|| panic!("folder {name} missing"))
      .id
      .clone()
  };
  let ov_folder_id = folder_id_by_name("OverviewFolder");
  let tmpl_folder_id = folder_id_by_name("TemplateFolder");
  let db_folder_id = folder_id_by_name("DatabaseFolder");

  // Guard 1: non-empty overview intro on OverviewFolder.
  let ov_doc_id = seed_myoxus_doc(&pool, workspace_id, admin_id, "Folder Intro", "Real intro prose.").await;
  sqlx::query("UPDATE docs SET doc_kind = 'overview' WHERE id = $1")
    .bind(ov_doc_id)
    .execute(&pool)
    .await
    .expect("mark overview");
  sqlx::query(
    "INSERT INTO workspace_overview_documents (workspace_id, folder_id, doc_id, doc_kind)
     VALUES ($1, $2, $3, 'overview')",
  )
  .bind(workspace_id)
  .bind(&ov_folder_id)
  .bind(ov_doc_id)
  .execute(&pool)
  .await
  .expect("register folder overview");

  // Guard 2: template document linked inside TemplateFolder.
  let tmpl_doc_id = seed_myoxus_doc(&pool, workspace_id, admin_id, "My Template", "Template text.").await;
  {
    let mut tx = pool.begin().await.expect("tx");
    sqlx::query("INSERT INTO document_template_state (doc_id, state, source) VALUES ($1, 'managed', 'document')")
      .bind(tmpl_doc_id)
      .execute(&mut *tx)
      .await
      .expect("template state");
    sqlx::query("UPDATE docs SET doc_kind = 'template' WHERE id = $1")
      .bind(tmpl_doc_id)
      .execute(&mut *tx)
      .await
      .expect("template kind");
    tx.commit().await.expect("commit");
  }
  let tmpl_ext: String = sqlx::query_scalar("SELECT external_id FROM docs WHERE id = $1")
    .bind(tmpl_doc_id)
    .fetch_one(&pool)
    .await
    .expect("tmpl ext");
  organizer
    .create_link(
      workspace_id,
      CreateOrganizerLink {
        id: "tmpl-link".to_string(),
        parent_id: tmpl_folder_id,
        link_type: OrganizerLinkType::Doc,
        target_id: tmpl_ext,
        target_workspace_id: None,
        index: None,
      },
    )
    .await
    .expect("link template");

  // Guard 3: Database link inside DatabaseFolder.
  organizer
    .create_link(
      workspace_id,
      CreateOrganizerLink {
        id: "db-link".to_string(),
        parent_id: db_folder_id,
        link_type: OrganizerLinkType::Database,
        target_id: Uuid::new_v4().to_string(),
        target_workspace_id: None,
        index: None,
      },
    )
    .await
    .expect("link database");

  // Guard 4: scope exclusion fence under FenceFolder.
  store
    .add_scope_exclusion(myoxus_infrastructure::git_sync::NewScopeExclusion {
      profile_id: profile.id,
      repo_path: "content/FenceFolder/Delegated",
      is_directory: true,
      destination_profile_id: None,
      originating_operation_id: Uuid::new_v4(),
      expected_scope_revision: 0,
    })
    .await
    .expect("add scope fence");

  // Part A: partial-session guard (`max_docs_per_sync = 1` -> `partial_has_more == true`):
  // delete DocPart and edit Stay so multiple actions exist and wave 1 has_more = true.
  repo.remove_remote_file("content/PartialFolder/DocPart.md");
  let stay_binding = bindings
    .iter()
    .find(|b| b.repo_path == "content/KeepFolder/Stay.md")
    .expect("stay");
  let stay_fm = export::ExportFrontmatter {
    sync_id: stay_binding.sync_id,
    doc_id: stay_binding.doc_id,
    workspace_id,
    title: "Stay".to_string(),
  };
  repo.set_remote_file(
    "content/KeepFolder/Stay.md",
    export::compose_markdown_file(&stay_fm, "# Stay\n\nStay v2.\n").as_bytes(),
  );
  runner_config.max_docs_per_sync = 1;
  let partial_run_id = create_run(&store, &profile).await;
  let partial_res = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &repo,
    profile.id,
    partial_run_id,
  )
  .await
  .expect("partial wave 1");
  assert_eq!(partial_res["status"], "Completed");
  assert_eq!(partial_res["partialHasMore"], true);
  let snap_during_partial = organizer.snapshot(workspace_id).await.expect("snap during partial");
  let partial_rows = gsb08_flatten_rows(&snap_during_partial.roots);
  assert!(
    partial_rows.iter().any(|r| r.is_folder() && r.data == "PartialFolder"),
    "PartialFolder must NOT be pruned while partial_has_more == true"
  );

  // Finish the partial session, then run full-capacity delete of all 5 remaining test docs.
  runner_config.max_docs_per_sync = 100;
  let finish_partial_id = create_run(&store, &profile).await;
  run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &repo,
    profile.id,
    finish_partial_id,
  )
  .await
  .expect("finish partial session");

  sqlx::query("DELETE FROM outbox_events WHERE aggregate_id = $1 AND event_type = 'doc_updated'")
    .bind(prune_doc_id.to_string())
    .execute(&pool)
    .await
    .expect("clear outbox");

  for path in [
    "content/EmptyGitOwned/PruneMe.md",
    "content/OverviewFolder/DocOv.md",
    "content/TemplateFolder/DocTmpl.md",
    "content/DatabaseFolder/DocDb.md",
    "content/FenceFolder/DocFence.md",
  ] {
    repo.remove_remote_file(path);
  }

  let delete_run_id = create_run(&store, &profile).await;
  let delete_res = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &repo,
    profile.id,
    delete_run_id,
  )
  .await
  .expect("delete in myoxus run");
  assert_eq!(delete_res["status"], "Completed");
  assert_eq!(delete_res["docsDeleted"], 5);

  // Verify doc trashed, Organizer link removed, meta.pages trashed, search outbox emitted.
  let deleted_at: Option<chrono::DateTime<Utc>> = sqlx::query_scalar("SELECT deleted_at FROM docs WHERE id = $1")
    .bind(prune_doc_id)
    .fetch_one(&pool)
    .await
    .expect("deleted_at");
  assert!(deleted_at.is_some(), "deleted doc must have deleted_at set");

  let root_doc_bytes = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())))
    .load_full_doc(workspace_id, workspace_id)
    .await
    .expect("load workspace root");
  let root_meta = yjs::extract_workspace_root_metadata(&root_doc_bytes).expect("extract root meta");
  if let Some(page) = root_meta.pages.iter().find(|p| p.id == prune_ext) {
    assert!(page.is_trashed, "meta.pages entry must be marked trashed");
  }

  let outbox_count: i64 = sqlx::query_scalar(
    "SELECT COUNT(*)::bigint FROM outbox_events WHERE aggregate_id = $1 AND event_type = 'doc_updated'",
  )
  .bind(prune_doc_id.to_string())
  .fetch_one(&pool)
  .await
  .expect("search outbox on delete");
  assert!(outbox_count >= 1, "DeleteInMyoxus must emit doc_updated search outbox");

  let snap_after = organizer.snapshot(workspace_id).await.expect("snap after delete");
  let snap_after_rows = gsb08_flatten_rows(&snap_after.roots);
  let has_folder = |name: &str| snap_after_rows.iter().any(|r| r.is_folder() && r.data == name);
  assert!(
    !snap_after_rows.iter().any(|r| !r.is_folder() && r.data == prune_ext),
    "deleted doc Organizer link must be removed"
  );
  assert!(!has_folder("EmptyGitOwned"), "empty Git-owned folder must be pruned");
  assert!(has_folder("OverviewFolder"), "folder with overview intro must survive");
  assert!(has_folder("TemplateFolder"), "folder with template doc must survive");
  assert!(has_folder("DatabaseFolder"), "folder with database link must survive");
  assert!(has_folder("FenceFolder"), "folder with scope fence must survive");

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

/// GSB-08 Scenario 9:
/// Ambiguous sibling folder slugs fail closed with `AmbiguousFolder` diagnostic rather than
/// silently flattening the inbound document to workspace root.
#[tokio::test]
async fn gsb08_ambiguous_sibling_folder_slug_fails_closed_with_diagnostic() {
  use myoxus_domain::git_sync::GitSyncFileDiagnosticKind;

  let (pool, admin_id, workspace_id, store, profile, _temp, runner_config, organizer) =
    gsb08_runner_setup("gsb08-ambiguous").await;
  let locks = locking::new_locks();
  let blob_storage = MemoryBlobStorage::default();

  for (id, name) in [("folder-a", "Team Alpha"), ("folder-b", "team-alpha")] {
    organizer
      .create_folder(
        workspace_id,
        CreateOrganizerFolder {
          id: id.to_string(),
          parent_id: None,
          name: name.to_string(),
          index: None,
        },
      )
      .await
      .expect("create ambiguous sibling folder");
  }

  let repo = HarnessGitRepo::with_files(&[("content/team-alpha/Note.md", b"# Note\n\nShould not flatten.\n")]);
  let run1_id = create_run(&store, &profile).await;
  let run1 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run1_id)
    .await
    .expect("ambiguous folder run completes fail-closed");
  assert_eq!(run1["status"], "Completed");
  assert_eq!(
    run1["docsCreated"], 0,
    "ambiguous folder document must NOT be imported/flattened"
  );

  let persisted_run = store
    .get_runs_by_profile(profile.id, 10)
    .await
    .expect("runs")
    .into_iter()
    .find(|r| r.id == run1_id)
    .expect("persisted run");
  assert!(
    persisted_run
      .file_diagnostics
      .iter()
      .any(|d| d.kind == GitSyncFileDiagnosticKind::AmbiguousFolder && d.repo_path == "content/team-alpha/Note.md"),
    "expected AmbiguousFolder diagnostic: {:?}",
    persisted_run.file_diagnostics
  );
  let doc_count: i64 = sqlx::query_scalar(
    "SELECT COUNT(*)::bigint FROM docs WHERE workspace_id = $1 AND doc_kind = 'content' AND deleted_at IS NULL",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("count docs");
  assert_eq!(doc_count, 0, "no document should be silently flattened to root");

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

/// GSB-10: Bidirectional `myoxus:attachment` Markdown roundtrip.
///
/// Proves: Myoxus page inside a nested folder containing PDF + DOCX
/// `myoxus:attachment` blocks -> Run 1 pushes `.md` with readable relative
/// attachment links + files under `content/assets/` -> Run 2 is 0-commit no-op
/// -> Git text edit + inline prose link pull in Run 3 preserves both native
/// `myoxus:attachment` blocks and their blob keys -> Run 4 is 0-commit no-op.
#[tokio::test]
async fn gsb10_markdown_attachment_blocks_roundtrip_bidirectionally_with_readable_asset_paths() {
  use myoxus_application::ports::blob::BlobKey;
  use sha2::{Digest, Sha256};
  use std::io::Write;
  use yrs::{Doc, Map, ReadTxn, Transact, Update, updates::decoder::Decode};

  let (pool, admin_id, workspace_id, store, profile, _temp, mut runner_config, organizer) =
    gsb08_runner_setup("gsb10-attachments").await;
  runner_config.mime_allowlist_admin = vec![
    "application/pdf".to_string(),
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document".to_string(),
  ];
  runner_config.mime_validation_mode = "strict".to_string();
  let locks = locking::new_locks();
  let blob_storage = MemoryBlobStorage::default();

  // Build valid PDF and minimal OOXML DOCX payloads so MIME magic detection passes strictly.
  let pdf_bytes: Vec<u8> = b"%PDF-1.4\n1 0 obj << /Type /Catalog >> endobj\n%%EOF\n".to_vec();
  let docx_bytes: Vec<u8> = {
    let cursor = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(cursor);
    let opts = zip::write::SimpleFileOptions::default();
    zip.start_file("[Content_Types].xml", opts).unwrap();
    zip
      .write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#,
      )
      .unwrap();
    zip.start_file("word/document.xml", opts).unwrap();
    zip
      .write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Brief</w:t></w:r></w:p></w:body></w:document>"#,
      )
      .unwrap();
    zip.finish().unwrap().into_inner()
  };

  let pdf_key = "att-quarterly-pdf";
  let docx_key = "att-design-docx";
  let docx_mime = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
  for (key, mime, bytes) in [
    (pdf_key, "application/pdf", &pdf_bytes),
    (docx_key, docx_mime, &docx_bytes),
  ] {
    let storage_key = BlobKey::parse(key).unwrap().storage_key(workspace_id);
    blob_storage.put(&storage_key, bytes);
    let checksum = hex::encode(Sha256::digest(bytes));
    sqlx::query(
      "INSERT INTO blobs (workspace_id, key, size, mime, status, checksum) VALUES ($1, $2, $3, $4, 'completed', $5)",
    )
    .bind(workspace_id)
    .bind(key)
    .bind(bytes.len() as i64)
    .bind(mime)
    .bind(&checksum)
    .execute(&pool)
    .await
    .expect("seed attachment blob metadata");
  }

  let folder = organizer
    .create_folder(
      workspace_id,
      CreateOrganizerFolder {
        id: "folder-projects".to_string(),
        parent_id: None,
        name: "Projects".to_string(),
        index: None,
      },
    )
    .await
    .expect("create folder");
  let doc_id = seed_myoxus_doc(&pool, workspace_id, admin_id, "Spec", "").await;
  organizer
    .create_link(
      workspace_id,
      CreateOrganizerLink {
        id: "link-spec".to_string(),
        parent_id: folder.id.clone(),
        link_type: OrganizerLinkType::Doc,
        target_id: doc_id.to_string(),
        target_workspace_id: None,
        index: None,
      },
    )
    .await
    .expect("place doc in folder");
  let mut body = yjs::YjsDocumentBuilder::new("Spec");
  let mut intro = yjs::YjsTextSegment::default();
  intro.text = "Initial project overview.".to_string();
  body.push_paragraph(&[intro]);
  body.push_file(
    pdf_key,
    "Quarterly Report.pdf",
    "application/pdf",
    pdf_bytes.len() as i64,
  );
  body.push_file(docx_key, "Design Brief.docx", docx_mime, docx_bytes.len() as i64);
  sqlx::query(
    "UPDATE doc_snapshots SET payload = $3, last_sequence = last_sequence + 1, updated_at = now()
      WHERE workspace_id = $1 AND doc_id = $2",
  )
  .bind(workspace_id)
  .bind(doc_id)
  .bind(body.encode())
  .execute(&pool)
  .await
  .expect("store attachment snapshot");

  let repo = HarnessGitRepo::with_files(&[]);

  // Run 1: Push Markdown + both attachment files under readable `content/assets/` paths.
  let run1_id = create_run(&store, &profile).await;
  let run1 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run1_id)
    .await
    .expect("run 1 push");
  assert_eq!(run1["status"], "Completed");
  assert_eq!(run1["docsCreated"], 1);
  assert_eq!(run1["filesPushed"], 2);

  let pushed_md =
    String::from_utf8(repo.remote_bytes("content/projects/spec.md").expect("pushed spec.md")).expect("utf8 md");
  assert!(
    pushed_md.contains(r#"[Quarterly Report.pdf](../assets/quarterly-report.pdf "myoxus-attachment")"#),
    "expected relative PDF attachment link in:\n{pushed_md}"
  );
  assert!(
    pushed_md.contains(r#"[Design Brief.docx](../assets/design-brief.docx "myoxus-attachment")"#),
    "expected relative DOCX attachment link in:\n{pushed_md}"
  );
  assert_eq!(
    repo.remote_bytes("content/assets/quarterly-report.pdf").as_deref(),
    Some(pdf_bytes.as_slice())
  );
  assert_eq!(
    repo.remote_bytes("content/assets/design-brief.docx").as_deref(),
    Some(docx_bytes.as_slice())
  );

  // Run 2: Exact 0-commit no-op.
  let commits_after_r1 = repo.commit_count();
  let run2_id = create_run(&store, &profile).await;
  let run2 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run2_id)
    .await
    .expect("run 2 noop");
  assert_eq!(run2["status"], "Completed");
  assert_eq!(repo.commit_count(), commits_after_r1, "Run 2 must be a 0-commit no-op");

  // Edit prose in Git (adding an inline prose link to the PDF too) while keeping both standalone attachments.
  let edited_md = pushed_md.replace(
    "Initial project overview.",
    "Updated in Git — see [inline ref](../assets/quarterly-report.pdf) for details.",
  );
  repo.set_remote_file("content/projects/spec.md", edited_md.as_bytes());

  // Run 3: Pull Git text edit without losing either `myoxus:attachment` block or its blob key.
  let run3_id = create_run(&store, &profile).await;
  let run3 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run3_id)
    .await
    .expect("run 3 pull");
  assert_eq!(run3["status"], "Completed");
  assert_eq!(run3["docsUpdated"], 1);

  let updated_snapshot: Vec<u8> =
    sqlx::query_scalar("SELECT payload FROM doc_snapshots WHERE workspace_id = $1 AND doc_id = $2")
      .bind(workspace_id)
      .bind(doc_id)
      .fetch_one(&pool)
      .await
      .expect("updated snapshot");
  let ydoc = Doc::new();
  let blocks = ydoc.get_or_insert_map("blocks");
  {
    let mut txn = ydoc.transact_mut();
    txn.apply_update(Update::decode_v1(&updated_snapshot).unwrap()).unwrap();
  }
  let txn = ydoc.transact();
  let mut restored_attachments = Vec::new();
  for (_, value) in blocks.iter(&txn) {
    let yrs::Out::YMap(block) = value else { continue };
    let flavour = match block.get(&txn, "sys:flavour") {
      Some(yrs::Out::Any(yrs::Any::String(s))) => s.to_string(),
      _ => continue,
    };
    if flavour == "myoxus:attachment" {
      let get_str = |k: &str| match block.get(&txn, k) {
        Some(yrs::Out::Any(yrs::Any::String(s))) => s.to_string(),
        _ => String::new(),
      };
      let size = match block.get(&txn, "prop:size") {
        Some(yrs::Out::Any(yrs::Any::Number(v))) => v.as_f64().map(|n| n as i64).unwrap_or(-1),
        Some(yrs::Out::Any(yrs::Any::BigInt(v))) => v,
        _ => -1,
      };
      let embed = match block.get(&txn, "prop:embed") {
        Some(yrs::Out::Any(yrs::Any::Bool(v))) => v,
        _ => true,
      };
      restored_attachments.push((
        get_str("prop:sourceId"),
        get_str("prop:name"),
        get_str("prop:type"),
        size,
        embed,
      ));
    }
  }
  restored_attachments.sort();
  assert_eq!(
    restored_attachments,
    vec![
      (
        docx_key.to_string(),
        "Design Brief.docx".to_string(),
        docx_mime.to_string(),
        docx_bytes.len() as i64,
        false,
      ),
      (
        pdf_key.to_string(),
        "Quarterly Report.pdf".to_string(),
        "application/pdf".to_string(),
        pdf_bytes.len() as i64,
        false,
      ),
    ],
    "both native myoxus:attachment blocks and blob keys must survive Git prose edit pull"
  );
  let extracted = yjs::extract_text_from_yjs(&updated_snapshot).expect("extract updated");
  assert!(
    extracted
      .markdown
      .contains("Updated in Git — see [inline ref](../assets/quarterly-report.pdf) for details."),
    "inline prose link must stay prose: {}",
    extracted.markdown
  );

  // Run 4: Next run is an exact 0-commit no-op.
  let commits_after_r3 = repo.commit_count();
  let run4_id = create_run(&store, &profile).await;
  let run4 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run4_id)
    .await
    .expect("run 4 noop");
  assert_eq!(run4["status"], "Completed");
  assert_eq!(repo.commit_count(), commits_after_r3, "Run 4 must be a 0-commit no-op");

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

async fn build_test_office_bytes(
  pool: &sqlx::PgPool,
  title: &str,
  body_line: &str,
  format: myoxus_application::docx::OfficeExportFormat,
) -> Vec<u8> {
  let mut builder = yjs::YjsDocumentBuilder::new(title);
  builder.push_paragraph(&[yjs::YjsTextSegment::plain(body_line)]);
  let snapshot = builder.encode_state();
  let captured =
    myoxus_application::docx::capture_export_source_from_payload(Uuid::new_v4(), Uuid::new_v4(), title, &snapshot)
      .expect("capture office test fixture");
  let blob_store = myoxus_infrastructure::blob::SqlxBlobStore::new(pool.clone());
  let export_source = myoxus_application::docx::resolve_export_assets_with_ports(
    captured,
    &blob_store,
    &MemoryBlobStorage::default(),
    false,
    myoxus_application::docx::ExportReferencePresentation::default(),
  )
  .await
  .expect("resolve empty office test assets");
  let fonts = myoxus_application::docx::ExportFonts {
    assets: Vec::new(),
    body: "Inter".to_string(),
    heading: "Inter".to_string(),
    mono: "JetBrains Mono".to_string(),
    visuals: None,
    typography: std::collections::BTreeMap::new(),
    table_fill: None,
    table_ink: None,
    table_rule: None,
    colors: std::collections::BTreeMap::new(),
  };
  match format {
    myoxus_application::docx::OfficeExportFormat::Docx => {
      myoxus_application::docx::encode_export(export_source, fonts)
        .expect("encode test docx")
        .bytes
    }
    myoxus_application::docx::OfficeExportFormat::Odt => {
      myoxus_application::docx::encode_odt_export(export_source, fonts)
        .expect("encode test odt")
        .bytes
    }
  }
}

fn build_test_edgeless_snapshot(title: &str, slide_heading: &str) -> Vec<u8> {
  let mut builder = yjs::edgeless::EdgelessDocumentBuilder::new(title);
  let frame_id = builder.add_frame(yjs::edgeless::EdgelessFrameSpec {
    id: None,
    title: "Slide 1".to_string(),
    bound: yjs::edgeless::EdgelessBound::new(0.0, 0.0, 960.0, 540.0),
    background: "#ffffff".to_string(),
    notes: None,
    hidden: false,
    slide_layout: None,
    transition: None,
    locked_by_self: false,
    deck_role: None,
    morph_key: None,
  });
  builder.add_edgeless_text(
    Some(&frame_id),
    yjs::edgeless::EdgelessTextSpec {
      id: None,
      bound: yjs::edgeless::EdgelessBound::new(40.0, 40.0, 600.0, 100.0),
      blocks: vec![yjs::edgeless::EdgelessRichBlock::Paragraph {
        kind: "text".to_string(),
        segments: vec![yjs::YjsTextSegment::plain(slide_heading)],
        text_align: None,
      }],
      ..yjs::edgeless::EdgelessTextSpec::default()
    },
  );
  builder.encode_update_v1()
}

fn build_test_pptx_bytes(title: &str, slide_heading: &str) -> Vec<u8> {
  let snapshot = build_test_edgeless_snapshot(title, slide_heading);
  let deck = yjs::edgeless::read_edgeless_deck(&snapshot).expect("read test deck");
  let captured = myoxus_application::pptx::CapturedPptx {
    title: title.to_string(),
    deck,
  };
  myoxus_application::pptx::encode_export(
    &captured,
    &std::collections::BTreeMap::new(),
    &myoxus_application::pptx::PptxExportFonts::default(),
    None,
  )
  .expect("encode test pptx")
  .bytes
}

#[tokio::test]
async fn runner_syncs_docx_and_odt_bidirectionally_in_nested_folders_with_conflict_resolution() {
  use myoxus_api::git_sync_engine::conflicts::{
    ConflictResolutionContext, ConflictResolutionError, resolve_document_conflict_with_prepared_git_repo,
  };
  use myoxus_application::docx::OfficeExportFormat;
  use myoxus_domain::git_sync::{ConflictResolution, GitSyncSourceFormat};

  let (_app, pool, auth_store, state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;

  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let repo = HarnessGitRepo::default();
  let blob_storage = MemoryBlobStorage::default();
  let locks = locking::new_locks();
  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/office-roundtrip.git",
    None,
  )
  .await;
  let runner_config = RunnerConfig {
    overview_service: state.workspace_overview_service(),
    repo_base_dir: repo_dir.path().join("repos"),
    crypto_key: app_config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    mime_allowlist_admin: app_config.git_sync.mime_allowlist_admin.clone(),
    mime_blocklist_admin: app_config.git_sync.mime_blocklist_admin.clone(),
    mime_validation_mode: "strict".to_string(),
    ..RunnerConfig::default()
  };

  let docx_v1 = build_test_office_bytes(
    &pool,
    "Roadmap",
    "Initial roadmap paragraph v1",
    OfficeExportFormat::Docx,
  )
  .await;
  let odt_v1 = build_test_office_bytes(&pool, "Meeting Notes", "Initial ODT notes v1", OfficeExportFormat::Odt).await;
  repo.set_remote_file("content/Specs/Q1/Roadmap.docx", &docx_v1);
  repo.set_remote_file("content/Specs/Notes.odt", &odt_v1);

  // Run 1: Import .docx and .odt into exact Organizer folders.
  let run1_id = create_run(&store, &profile).await;
  let run1 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run1_id)
    .await
    .expect("run 1 office import");
  assert_eq!(run1["status"], "Completed");
  assert_eq!(run1["docsCreated"], 2);
  assert_eq!(run1["conflictsFound"], 0);

  let bindings = store.get_bindings_by_profile(profile.id).await.expect("bindings");
  let docx_binding = bindings
    .iter()
    .find(|b| b.repo_path == "content/Specs/Q1/Roadmap.docx")
    .expect("docx binding");
  let odt_binding = bindings
    .iter()
    .find(|b| b.repo_path == "content/Specs/Notes.odt")
    .expect("odt binding");
  assert_eq!(docx_binding.source_format, GitSyncSourceFormat::Docx);
  assert_eq!(odt_binding.source_format, GitSyncSourceFormat::Odt);
  assert!(
    doc_markdown(&pool, docx_binding.doc_id)
      .await
      .contains("Initial roadmap paragraph v1")
  );
  assert!(
    doc_markdown(&pool, odt_binding.doc_id)
      .await
      .contains("Initial ODT notes v1")
  );

  let doc_service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
  let org = OrganizerService::new(doc_service.clone())
    .snapshot(workspace_id)
    .await
    .expect("organizer snapshot");
  let proj = myoxus_application::git_sync::projection::project_organizer(
    &org,
    &std::collections::HashMap::from([
      (docx_binding.doc_id.to_string(), docx_binding.doc_id),
      (odt_binding.doc_id.to_string(), odt_binding.doc_id),
    ]),
  );
  assert_eq!(proj.documents[&docx_binding.doc_id].folder_names, vec!["Specs", "Q1"]);
  assert_eq!(proj.documents[&odt_binding.doc_id].folder_names, vec!["Specs"]);

  // Run 2: Exact 0-commit no-op.
  let commits_after_r1 = repo.commit_count();
  let run2_id = create_run(&store, &profile).await;
  let run2 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run2_id)
    .await
    .expect("run 2 office noop");
  assert_eq!(run2["docsCreated"], 0);
  assert_eq!(run2["docsUpdated"], 0);
  assert_eq!(run2["conflictsFound"], 0);
  assert_eq!(repo.commit_count(), commits_after_r1, "Run 2 must be a 0-commit no-op");

  // Edit both docs in Myoxus -> Run 3 pushes valid decodable .docx and .odt back to Git.
  update_myoxus_doc(
    &pool,
    workspace_id,
    docx_binding.doc_id,
    "Roadmap",
    "Myoxus edited roadmap v2",
  )
  .await;
  update_myoxus_doc(
    &pool,
    workspace_id,
    odt_binding.doc_id,
    "Meeting Notes",
    "Myoxus edited ODT v2",
  )
  .await;
  let run3_id = create_run(&store, &profile).await;
  let run3 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run3_id)
    .await
    .expect("run 3 office push");
  assert_eq!(run3["docsUpdated"], 2);
  assert_eq!(run3["conflictsFound"], 0);
  let pushed_docx = repo.remote_bytes("content/Specs/Q1/Roadmap.docx").expect("pushed docx");
  let pushed_odt = repo.remote_bytes("content/Specs/Notes.odt").expect("pushed odt");
  let decoded_docx = myoxus_application::docx::prepare_office_with_visuals(&pushed_docx, "Roadmap.docx", None, None)
    .expect("decode pushed docx");
  let decoded_odt = myoxus_application::docx::prepare_office_with_visuals(&pushed_odt, "Notes.odt", None, None)
    .expect("decode pushed odt");
  assert!(
    yjs::extract_text_from_yjs(decoded_docx.snapshot())
      .unwrap()
      .markdown
      .contains("Myoxus edited roadmap v2")
  );
  assert!(
    yjs::extract_text_from_yjs(decoded_odt.snapshot())
      .unwrap()
      .markdown
      .contains("Myoxus edited ODT v2")
  );

  // Run 4: Post-push exact 0-commit no-op.
  let commits_after_r3 = repo.commit_count();
  let run4_id = create_run(&store, &profile).await;
  let run4 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run4_id)
    .await
    .expect("run 4 office noop");
  assert_eq!(run4["docsUpdated"], 0);
  assert_eq!(repo.commit_count(), commits_after_r3, "Run 4 must be a 0-commit no-op");

  // Edit .docx in Git -> Run 5 updates the SAME doc_id preserving Organizer folder.
  let docx_v3 = build_test_office_bytes(&pool, "Roadmap", "Git edited roadmap v3", OfficeExportFormat::Docx).await;
  repo.set_remote_file("content/Specs/Q1/Roadmap.docx", &docx_v3);
  let run5_id = create_run(&store, &profile).await;
  let run5 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run5_id)
    .await
    .expect("run 5 office pull");
  assert_eq!(run5["docsUpdated"], 1);
  assert_eq!(run5["docsCreated"], 0);
  assert!(
    doc_markdown(&pool, docx_binding.doc_id)
      .await
      .contains("Git edited roadmap v3")
  );

  // Bilateral edits -> Conflict (ManualMerge rejected, GitWins converges cleanly).
  update_myoxus_doc(
    &pool,
    workspace_id,
    docx_binding.doc_id,
    "Roadmap",
    "Myoxus conflict branch",
  )
  .await;
  let docx_git_conflict =
    build_test_office_bytes(&pool, "Roadmap", "Git conflict branch", OfficeExportFormat::Docx).await;
  repo.set_remote_file("content/Specs/Q1/Roadmap.docx", &docx_git_conflict);
  let run6_id = create_run(&store, &profile).await;
  let run6 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run6_id)
    .await
    .expect("run 6 conflict");
  assert_eq!(run6["conflictsFound"], 1);
  let conflicts = store
    .get_conflicts_by_profile(profile.id, false)
    .await
    .expect("open conflicts");
  assert_eq!(conflicts.len(), 1);
  assert_eq!(conflicts[0].source_format, GitSyncSourceFormat::Docx);

  let res_ctx = ConflictResolutionContext {
    store: &store,
    profile: &profile,
    resolved_by: admin_id,
    blob_storage: Some(&blob_storage),
    config: None,
    policy: None,
    locks: None,
    lock_redis: None,
  };
  let manual_err = resolve_document_conflict_with_prepared_git_repo(
    &res_ctx,
    &conflicts[0],
    ConflictResolution::ManualMerge,
    Some("merged".to_string()),
    Some(&repo),
    Some(&repo.remote_oid()),
  )
  .await;
  assert!(matches!(manual_err, Err(ConflictResolutionError::InvalidResolution(_))));

  resolve_document_conflict_with_prepared_git_repo(
    &res_ctx,
    &conflicts[0],
    ConflictResolution::GitWins,
    None,
    Some(&repo),
    Some(&repo.remote_oid()),
  )
  .await
  .expect("resolve docx conflict with GitWins");
  assert!(
    doc_markdown(&pool, docx_binding.doc_id)
      .await
      .contains("Git conflict branch")
  );

  // Run 7 after GitWins: zero document updates/conflicts, remote .docx untouched
  // (derived overview README may refresh its `Updated` timestamp once after DB resolution).
  let run7_id = create_run(&store, &profile).await;
  let run7 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run7_id)
    .await
    .expect("run 7 post-GitWins converge");
  assert_eq!(run7["conflictsFound"], 0);
  assert_eq!(run7["docsUpdated"], 0);
  assert_eq!(run7["docsCreated"], 0);
  assert_eq!(
    repo.remote_bytes("content/Specs/Q1/Roadmap.docx").as_deref(),
    Some(docx_git_conflict.as_slice()),
    "GitWins must leave remote .docx bytes untouched"
  );
  let commits_after_r7 = repo.commit_count();
  let run7b_id = create_run(&store, &profile).await;
  let run7b = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &repo,
    profile.id,
    run7b_id,
  )
  .await
  .expect("run 7b post-GitWins noop");
  assert_eq!(run7b["conflictsFound"], 0);
  assert_eq!(run7b["docsUpdated"], 0);
  assert_eq!(
    repo.commit_count(),
    commits_after_r7,
    "subsequent run must be a 0-commit no-op"
  );

  // Second bilateral conflict resolved with MyoxusWins -> next run pushes Myoxus version.
  update_myoxus_doc(
    &pool,
    workspace_id,
    docx_binding.doc_id,
    "Roadmap",
    "Myoxus winning content",
  )
  .await;
  let docx_git_loser = build_test_office_bytes(&pool, "Roadmap", "Git losing content", OfficeExportFormat::Docx).await;
  repo.set_remote_file("content/Specs/Q1/Roadmap.docx", &docx_git_loser);
  let run8_id = create_run(&store, &profile).await;
  let run8 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run8_id)
    .await
    .expect("run 8 second conflict");
  assert_eq!(run8["conflictsFound"], 1);
  let conflicts2 = store
    .get_conflicts_by_profile(profile.id, false)
    .await
    .expect("open conflicts 2");
  assert_eq!(conflicts2.len(), 1);
  resolve_document_conflict_with_prepared_git_repo(
    &res_ctx,
    &conflicts2[0],
    ConflictResolution::MyoxusWins,
    None,
    Some(&repo),
    Some(&repo.remote_oid()),
  )
  .await
  .expect("resolve docx conflict with MyoxusWins");

  let run9_id = create_run(&store, &profile).await;
  let run9 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run9_id)
    .await
    .expect("run 9 push after MyoxusWins");
  assert_eq!(run9["docsUpdated"], 1);
  assert_eq!(run9["conflictsFound"], 0);
  let winning_docx = repo
    .remote_bytes("content/Specs/Q1/Roadmap.docx")
    .expect("winning docx");
  let decoded_win = myoxus_application::docx::prepare_office_with_visuals(&winning_docx, "Roadmap.docx", None, None)
    .expect("decode winning docx");
  assert!(
    yjs::extract_text_from_yjs(decoded_win.snapshot())
      .unwrap()
      .markdown
      .contains("Myoxus winning content")
  );

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn runner_syncs_pptx_edgeless_presentation_bidirectionally_under_convert_all() {
  use myoxus_domain::git_sync::{GitSyncSourceFormat, OfficeSyncMode};

  let (_app, pool, auth_store, state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;

  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let repo = HarnessGitRepo::default();
  let blob_storage = MemoryBlobStorage::default();
  let locks = locking::new_locks();
  let mut profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/pptx-roundtrip.git",
    None,
  )
  .await;
  profile.office_sync_mode = Some(OfficeSyncMode::ConvertAll);
  store.update_profile(&profile).await.expect("enable ConvertAll");

  let runner_config = RunnerConfig {
    overview_service: state.workspace_overview_service(),
    repo_base_dir: repo_dir.path().join("repos"),
    crypto_key: app_config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    mime_allowlist_admin: app_config.git_sync.mime_allowlist_admin.clone(),
    mime_blocklist_admin: app_config.git_sync.mime_blocklist_admin.clone(),
    mime_validation_mode: "strict".to_string(),
    ..RunnerConfig::default()
  };

  let pptx_v1 = build_test_pptx_bytes("Launch Deck", "Slide One Original");
  repo.set_remote_file("content/Decks/Launch.pptx", &pptx_v1);

  // Run 1: Import .pptx under ConvertAll -> Edgeless presentation in Organizer folder ["Decks"].
  let run1_id = create_run(&store, &profile).await;
  let run1 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run1_id)
    .await
    .expect("run 1 pptx import");
  assert_eq!(run1["status"], "Completed");
  assert_eq!(run1["docsCreated"], 1);
  assert_eq!(run1["conflictsFound"], 0);

  let bindings = store.get_bindings_by_profile(profile.id).await.expect("bindings");
  let pptx_binding = bindings
    .iter()
    .find(|b| b.repo_path == "content/Decks/Launch.pptx")
    .expect("pptx binding");
  assert_eq!(pptx_binding.source_format, GitSyncSourceFormat::Pptx);

  let primary_mode: Option<String> =
    sqlx::query_scalar("SELECT primary_mode FROM document_presentation_state WHERE doc_id = $1")
      .bind(pptx_binding.doc_id)
      .fetch_optional(&pool)
      .await
      .expect("presentation mode query")
      .flatten();
  assert_eq!(primary_mode.as_deref(), Some("presentation"));

  let doc_service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
  let org = OrganizerService::new(doc_service)
    .snapshot(workspace_id)
    .await
    .expect("organizer snapshot");
  let proj = myoxus_application::git_sync::projection::project_organizer(
    &org,
    &std::collections::HashMap::from([(pptx_binding.doc_id.to_string(), pptx_binding.doc_id)]),
  );
  assert_eq!(proj.documents[&pptx_binding.doc_id].folder_names, vec!["Decks"]);

  // Run 2: Exact 0-commit no-op.
  let commits_after_r1 = repo.commit_count();
  let run2_id = create_run(&store, &profile).await;
  let run2 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run2_id)
    .await
    .expect("run 2 pptx noop");
  assert_eq!(run2["docsUpdated"], 0);
  assert_eq!(run2["docsCreated"], 0);
  assert_eq!(repo.commit_count(), commits_after_r1, "Run 2 must be a 0-commit no-op");

  // Edit slide in Myoxus -> Run 3 exports valid .pptx back to Git.
  let updated_payload = build_test_edgeless_snapshot("Launch Deck", "Slide One Updated In Myoxus");
  sqlx::query("UPDATE doc_snapshots SET payload = $3, updated_at = now() WHERE workspace_id = $1 AND doc_id = $2")
    .bind(workspace_id)
    .bind(pptx_binding.doc_id)
    .bind(&updated_payload)
    .execute(&pool)
    .await
    .expect("update pptx snapshot");
  sqlx::query("UPDATE docs SET updated_at = now() WHERE id = $1")
    .bind(pptx_binding.doc_id)
    .execute(&pool)
    .await
    .expect("touch pptx doc");

  let run3_id = create_run(&store, &profile).await;
  let run3 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run3_id)
    .await
    .expect("run 3 pptx push");
  assert_eq!(run3["docsUpdated"], 1);
  assert_eq!(run3["conflictsFound"], 0);
  let pushed_pptx = repo.remote_bytes("content/Decks/Launch.pptx").expect("pushed pptx");
  let decoded_pptx =
    myoxus_application::pptx::prepare_pptx(&pushed_pptx, "Launch.pptx", &[]).expect("decode pushed pptx");
  let decoded_deck = yjs::edgeless::read_edgeless_deck(decoded_pptx.snapshot()).expect("read decoded deck");
  assert_eq!(decoded_deck.frames.len(), 1);
  let deck_json = serde_json::to_string(&decoded_deck).expect("serialize deck");
  assert!(
    deck_json.contains("Slide One Updated In Myoxus"),
    "exported PPTX must carry updated slide text: {deck_json}"
  );

  // Run 4: Post-push exact 0-commit no-op.
  let commits_after_r3 = repo.commit_count();
  let run4_id = create_run(&store, &profile).await;
  let run4 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run4_id)
    .await
    .expect("run 4 pptx noop");
  assert_eq!(run4["docsUpdated"], 0);
  assert_eq!(repo.commit_count(), commits_after_r3, "Run 4 must be a 0-commit no-op");

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

/// Build a minimal valid PDF 1.4 containing literal searchable ASCII text so
/// `pdf-extract` inside `SubprocessContextParser` parses it cleanly.
fn build_searchable_test_pdf(text: &str) -> Vec<u8> {
  let escaped = text.replace('\\', "\\\\").replace('(', "\\(").replace(')', "\\)");
  let stream = format!("BT /F1 12 Tf 100 700 Td ({escaped}) Tj ET");
  let objects = vec![
    "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_string(),
    "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_string(),
    "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>\nendobj\n".to_string(),
    format!(
      "4 0 obj\n<< /Length {} >>\nstream\n{}\nendstream\nendobj\n",
      stream.len(),
      stream
    ),
    "5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_string(),
  ];
  let mut buf = b"%PDF-1.4\n".to_vec();
  let mut offsets = Vec::with_capacity(objects.len());
  for obj in &objects {
    offsets.push(buf.len());
    buf.extend_from_slice(obj.as_bytes());
  }
  let xref_offset = buf.len();
  buf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
  for offset in offsets {
    buf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
  }
  buf.extend_from_slice(
    format!(
      "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
      objects.len() + 1
    )
    .as_bytes(),
  );
  buf
}

fn inspect_attachment_block_props(yjs_payload: &[u8]) -> (String, String, bool, Option<String>) {
  use yrs::updates::decoder::Decode;
  use yrs::{Any, Doc, Map, Out, Transact, Update};

  let doc = Doc::new();
  let blocks = doc.get_or_insert_map("blocks");
  {
    let mut txn = doc.transact_mut();
    txn
      .apply_update(Update::decode_v1(yjs_payload).expect("decode yjs"))
      .expect("apply yjs");
  }
  let txn = doc.transact();
  for (_, value) in blocks.iter(&txn) {
    let Out::YMap(block) = value else {
      continue;
    };
    let flavour = match block.get(&txn, "sys:flavour") {
      Some(Out::Any(Any::String(s))) => s.to_string(),
      _ => continue,
    };
    if flavour != "myoxus:attachment" {
      continue;
    }
    let source_id = match block.get(&txn, "prop:sourceId") {
      Some(Out::Any(Any::String(s))) => s.to_string(),
      _ => String::new(),
    };
    let mime = match block.get(&txn, "prop:type") {
      Some(Out::Any(Any::String(s))) => s.to_string(),
      _ => String::new(),
    };
    let embed = matches!(block.get(&txn, "prop:embed"), Some(Out::Any(Any::Bool(true))));
    let style = match block.get(&txn, "prop:style") {
      Some(Out::Any(Any::String(s))) => Some(s.to_string()),
      _ => None,
    };
    return (source_id, mime, embed, style);
  }
  panic!("expected a myoxus:attachment block in snapshot");
}

#[tokio::test]
async fn runner_syncs_binary_document_attachment_pages_search_companion_notes_and_assets_isolation() {
  use myoxus_api::git_sync_engine::conflicts::{
    ConflictResolutionContext, ConflictResolutionError, resolve_document_conflict_with_prepared_git_repo,
  };
  use myoxus_application::ports::BlobWriteRequest;
  use myoxus_application::search::SearchIndexJobPayload;
  use myoxus_domain::git_sync::{ConflictResolution, GitSyncSourceFormat};
  use myoxus_domain::repositories::{PageRequest, SearchPageRequest, SearchRepository, SearchSortBy, SortDirection};
  use myoxus_infrastructure::search::SqlxSearchRepository;

  // Guarantee the `server` binary is compiled so `SubprocessContextParser` can
  // spawn `--git-sync-search-text-parse` for PDF text extraction in tests.
  let server_bin = std::path::PathBuf::from(env!("CARGO_BIN_EXE_server"));
  assert!(server_bin.is_file(), "server binary must exist for subprocess parser");

  let (_app, pool, auth_store, state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;

  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let repo = HarnessGitRepo::default();
  let blob_storage = MemoryBlobStorage::default();
  let locks = locking::new_locks();
  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/binary-doc-roundtrip.git",
    None,
  )
  .await;

  let runner_config = RunnerConfig {
    overview_service: state.workspace_overview_service(),
    repo_base_dir: repo_dir.path().join("repos"),
    crypto_key: app_config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    mime_allowlist_admin: app_config.git_sync.mime_allowlist_admin.clone(),
    mime_blocklist_admin: app_config.git_sync.mime_blocklist_admin.clone(),
    mime_validation_mode: "strict".to_string(),
    ..RunnerConfig::default()
  };

  let pdf_v1 = build_searchable_test_pdf("QuarterlyRevenueAlpha2026");
  let xlsx_bytes = b"PK\x03\x04minimal-xlsx-payload".to_vec();
  let mp3_bytes = b"ID3\x03\x00\x00\x00\x00\x00\x0fTIT2\x00\x00\x00\x05\x00\x00\x00Demo".to_vec();
  let csv_bytes = b"region,metric\nEMEA,SearchableCsvToken99\n".to_vec();
  let txt_bytes = b"Operational notes SearchablePlainTextToken77\n".to_vec();
  let pptx_bytes = build_test_pptx_bytes("Default Mode Deck", "Attachment Card Slide");
  // Minimal valid 1x1 PNG
  let png_bytes: Vec<u8> = vec![
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00,
    0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49,
    0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0,
    0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
  ];

  repo.set_remote_file("content/Finance/Report.pdf", &pdf_v1);
  repo.set_remote_file("content/Finance/Budget.xlsx", &xlsx_bytes);
  repo.set_remote_file("content/Media/Briefing.mp3", &mp3_bytes);
  repo.set_remote_file("content/Data/Metrics.csv", &csv_bytes);
  repo.set_remote_file("content/Data/Notes.txt", &txt_bytes);
  // Default `ConvertDocumentsOnly` must import `.pptx` as a lossless binary_document Attachment Page.
  repo.set_remote_file("content/Decks/Summary.pptx", &pptx_bytes);
  // `assets/**` and `.md`-referenced files must remain in `git_sync_file_bindings`.
  repo.set_remote_file("content/assets/logo.png", &png_bytes);
  repo.set_remote_file("content/Guide.md", b"# Guide\n\n![Diagram](diagram.png)\n");
  repo.set_remote_file("content/diagram.png", &png_bytes);

  // Run 1: Import everything.
  let run1_id = create_run(&store, &profile).await;
  let run1 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run1_id)
    .await
    .expect("run 1 binary_document import");
  assert_eq!(run1["status"], "Completed");
  assert_eq!(run1["docsCreated"], 7); // 6 binary_documents + Guide.md
  assert_eq!(run1["conflictsFound"], 0);

  let bindings = store.get_bindings_by_profile(profile.id).await.expect("doc bindings");
  let find_doc = |path: &str| {
    bindings
      .iter()
      .find(|b| b.repo_path == path && !b.tombstone)
      .unwrap_or_else(|| panic!("expected active binding for {path}"))
      .clone()
  };

  let pdf_b = find_doc("content/Finance/Report.pdf");
  let xlsx_b = find_doc("content/Finance/Budget.xlsx");
  let mp3_b = find_doc("content/Media/Briefing.mp3");
  let csv_b = find_doc("content/Data/Metrics.csv");
  let txt_b = find_doc("content/Data/Notes.txt");
  let pptx_b = find_doc("content/Decks/Summary.pptx");
  for b in [&pdf_b, &xlsx_b, &mp3_b, &csv_b, &txt_b, &pptx_b] {
    assert_eq!(b.source_format, GitSyncSourceFormat::BinaryDocument);
    assert!(
      b.source_blob_key.is_some(),
      "source_blob_key must be populated for {}",
      b.repo_path
    );
  }

  // Verify `assets/logo.png` and `.md`-referenced `diagram.png` stayed in `git_sync_file_bindings`.
  let file_bindings = store
    .get_file_bindings_by_profile(profile.id)
    .await
    .expect("file bindings");
  assert!(
    file_bindings
      .iter()
      .any(|f| f.repo_path == "content/assets/logo.png" && !f.tombstoned)
  );
  assert!(
    file_bindings
      .iter()
      .any(|f| f.repo_path == "content/diagram.png" && !f.tombstoned)
  );
  assert!(!bindings.iter().any(|b| b.repo_path == "content/assets/logo.png"));
  assert!(!bindings.iter().any(|b| b.repo_path == "content/diagram.png"));

  // Verify exact native embed & style properties for each Attachment Page.
  let doc_service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
  let (_, pdf_mime, pdf_embed, pdf_style) =
    inspect_attachment_block_props(&doc_service.load_full_doc(workspace_id, pdf_b.doc_id).await.unwrap());
  assert_eq!(pdf_mime, "application/pdf");
  assert!(pdf_embed);
  assert_eq!(pdf_style.as_deref(), Some("pdf"));

  let (_, _, xlsx_embed, xlsx_style) =
    inspect_attachment_block_props(&doc_service.load_full_doc(workspace_id, xlsx_b.doc_id).await.unwrap());
  assert!(!xlsx_embed, ".xlsx must use attachment card (embed=false)");
  assert_eq!(xlsx_style, None);

  let (_, mp3_mime, mp3_embed, mp3_style) =
    inspect_attachment_block_props(&doc_service.load_full_doc(workspace_id, mp3_b.doc_id).await.unwrap());
  assert!(mp3_mime.starts_with("audio/"), "audio MIME normalized: {mp3_mime}");
  assert!(mp3_embed);
  assert_eq!(mp3_style, None);

  let (_, _, csv_embed, csv_style) =
    inspect_attachment_block_props(&doc_service.load_full_doc(workspace_id, csv_b.doc_id).await.unwrap());
  assert!(csv_embed);
  assert_eq!(csv_style, None);

  let (_, _, txt_embed, txt_style) =
    inspect_attachment_block_props(&doc_service.load_full_doc(workspace_id, txt_b.doc_id).await.unwrap());
  assert!(txt_embed);
  assert_eq!(txt_style, None);

  let (_, _, pptx_embed, pptx_style) =
    inspect_attachment_block_props(&doc_service.load_full_doc(workspace_id, pptx_b.doc_id).await.unwrap());
  assert!(
    !pptx_embed,
    ".pptx in ConvertDocumentsOnly default must use embed=false card"
  );
  assert_eq!(pptx_style, None);

  // Verify Organizer folder placements match nested Git directories.
  let org = OrganizerService::new(doc_service.clone())
    .snapshot(workspace_id)
    .await
    .expect("organizer snapshot");
  let id_map = bindings
    .iter()
    .map(|b| (b.doc_id.to_string(), b.doc_id))
    .collect::<std::collections::HashMap<_, _>>();
  let proj = myoxus_application::git_sync::projection::project_organizer(&org, &id_map);
  assert_eq!(proj.documents[&pdf_b.doc_id].folder_names, vec!["Finance"]);
  assert_eq!(proj.documents[&mp3_b.doc_id].folder_names, vec!["Media"]);
  assert_eq!(proj.documents[&csv_b.doc_id].folder_names, vec!["Data"]);
  assert_eq!(proj.documents[&pptx_b.doc_id].folder_names, vec!["Decks"]);

  // Verify full-text search via SearchIndexerService + SqlxSearchRepository for .pdf, .csv, .txt.
  struct NoopSearchQueue;
  #[async_trait::async_trait]
  impl myoxus_application::worker::WorkQueuePort for NoopSearchQueue {
    async fn add_job(
      &self,
      _queue: &str,
      _job_name: &str,
      _data: serde_json::Value,
      _max_attempts: Option<u32>,
      _delay_ms: Option<i64>,
    ) -> myoxus_application::auth::AuthResult<String> {
      Ok(Uuid::new_v4().to_string())
    }
  }
  let search_repo = Arc::new(SqlxSearchRepository::new(pool.clone()));
  let search_indexer = myoxus_application::search::SearchIndexerService::new(
    Arc::new(NoopSearchQueue),
    search_repo.clone(),
    Arc::new(doc_service.clone()),
  );
  for doc_id in [pdf_b.doc_id, csv_b.doc_id, txt_b.doc_id] {
    search_indexer
      .process_payload(SearchIndexJobPayload::DeferredSnapshot { workspace_id, doc_id })
      .await
      .expect("index binary_document page");
  }
  for (token, expected_doc) in [
    ("QuarterlyRevenueAlpha2026", pdf_b.doc_id),
    ("SearchableCsvToken99", csv_b.doc_id),
    ("SearchablePlainTextToken77", txt_b.doc_id),
  ] {
    let hits = search_repo
      .search_docs(SearchPageRequest {
        workspace_id,
        query: token.to_string(),
        language: None,
        page: PageRequest { limit: 10, offset: 0 },
        sort_by: SearchSortBy::Relevance,
        sort_direction: SortDirection::Desc,
      })
      .await
      .expect("search docs");
    assert!(
      hits.iter().any(|hit| hit.doc_id == expected_doc),
      "expected SearchService hit for token '{token}' on doc {expected_doc}, got {hits:?}"
    );
  }
  // Ensure extracted PDF text did NOT pollute the Yjs document body.
  let pdf_yjs_text = yjs::extract_text_from_yjs(&doc_service.load_full_doc(workspace_id, pdf_b.doc_id).await.unwrap())
    .unwrap()
    .markdown;
  assert!(!pdf_yjs_text.contains("QuarterlyRevenueAlpha2026"));

  // Run 2: Exact 0-commit no-op.
  let commits_after_r1 = repo.commit_count();
  let run2_id = create_run(&store, &profile).await;
  let run2 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run2_id)
    .await
    .expect("run 2 binary_document noop");
  assert_eq!(run2["docsCreated"], 0);
  assert_eq!(run2["docsUpdated"], 0);
  assert_eq!(repo.commit_count(), commits_after_r1, "Run 2 must be a 0-commit no-op");

  // User adds companion note on the PDF page, then Git updates Report.pdf -> companion note must survive!
  let existing_pdf_yjs = doc_service.load_full_doc(workspace_id, pdf_b.doc_id).await.unwrap();
  let with_companion_note = {
    let mut builder = yjs::YjsDocumentBuilder::new("Report");
    builder.push_file_with_embed(
      pdf_b.source_blob_key.as_deref().unwrap(),
      "Report.pdf",
      "application/pdf",
      pdf_v1.len() as i64,
      true,
      Some("pdf"),
    );
    builder.push_paragraph(&[yjs::YjsTextSegment::plain(
      "Companion note: verified by CFO before board meeting.",
    )]);
    let _ = existing_pdf_yjs;
    builder.encode()
  };
  update_myoxus_payload(&pool, workspace_id, pdf_b.doc_id, with_companion_note).await;

  let pdf_v2 = build_searchable_test_pdf("UpdatedRevenueBeta2026");
  repo.set_remote_file("content/Finance/Report.pdf", &pdf_v2);

  let run3_id = create_run(&store, &profile).await;
  let run3 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run3_id)
    .await
    .expect("run 3 git pdf update");
  assert_eq!(run3["docsUpdated"], 1);
  assert_eq!(run3["conflictsFound"], 0);
  let after_r3_payload = doc_service.load_full_doc(workspace_id, pdf_b.doc_id).await.unwrap();
  let after_r3_text = yjs::extract_text_from_yjs(&after_r3_payload).unwrap().markdown;
  assert!(
    after_r3_text.contains("Companion note: verified by CFO before board meeting."),
    "companion note must survive inbound Git PDF update: {after_r3_text}"
  );
  let pdf_b_r3 = store.get_binding(pdf_b.id).await.expect("reloaded pdf binding");
  assert_eq!(
    pdf_b_r3.content_hash.as_deref(),
    Some(file_hash(&pdf_v2).as_str()),
    "binding hash updated to v2"
  );

  // Run 4: Post-pull 0-commit no-op.
  let commits_after_r3 = repo.commit_count();
  let run4_id = create_run(&store, &profile).await;
  let run4 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run4_id)
    .await
    .expect("run 4 post-pull noop");
  assert_eq!(run4["docsUpdated"], 0);
  assert_eq!(repo.commit_count(), commits_after_r3);

  // Replace attachment blob in Myoxus AND rename page -> pushes raw v3 PDF & moves path retaining `.pdf`.
  let pdf_v3 = build_searchable_test_pdf("ReplacedInMyoxusGamma2026");
  let v3_blob_key = format!("user-upload-{}", Uuid::new_v4().simple());
  let v3_hash = file_hash(&pdf_v3);
  let v3_storage_key = myoxus_application::ports::blob::BlobKey::parse(&v3_blob_key)
    .unwrap()
    .storage_key(workspace_id);
  blob_storage
    .write_blob(BlobWriteRequest {
      key: v3_storage_key,
      body: bytes::Bytes::from(pdf_v3.clone()),
      content_type: Some("application/pdf".to_string()),
    })
    .await
    .expect("write v3 blob");
  sqlx::query(
    "INSERT INTO blobs (workspace_id, key, mime, size, checksum, status)
     VALUES ($1, $2, 'application/pdf', $3, $4, 'completed')",
  )
  .bind(workspace_id)
  .bind(&v3_blob_key)
  .bind(pdf_v3.len() as i64)
  .bind(&v3_hash)
  .execute(&pool)
  .await
  .expect("insert v3 blob row");

  let replaced_yjs = yjs::attachment_page::patch_bound_attachment_in_yjs(
    &after_r3_payload,
    pdf_b_r3.source_blob_key.as_deref(),
    false,
    "Final Report",
    &yjs::attachment_page::AttachmentBlockSpec {
      source_id: &v3_blob_key,
      name: "final-report.pdf",
      mime: "application/pdf",
      size: pdf_v3.len() as i64,
      embed: true,
      style: Some("pdf"),
    },
  )
  .expect("patch attachment to v3");
  sqlx::query("UPDATE docs SET title = 'Final Report', updated_at = now() WHERE id = $1")
    .bind(pdf_b.doc_id)
    .execute(&pool)
    .await
    .expect("rename pdf doc");
  update_myoxus_payload(&pool, workspace_id, pdf_b.doc_id, replaced_yjs).await;

  let run5_id = create_run(&store, &profile).await;
  let run5 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run5_id)
    .await
    .expect("run 5 push replaced pdf + rename");
  assert_eq!(run5["docsUpdated"], 1);
  assert_eq!(run5["conflictsFound"], 0);
  assert!(
    repo.remote_bytes("content/Finance/Report.pdf").is_none(),
    "old PDF path must be vacated after rename"
  );
  assert_eq!(
    repo.remote_bytes("content/Finance/final-report.pdf").as_deref(),
    Some(pdf_v3.as_slice()),
    "moved PDF path must retain .pdf extension and exact raw v3 bytes"
  );
  let v3_extracted: Option<String> =
    sqlx::query_scalar("SELECT extracted_search_text FROM blobs WHERE workspace_id = $1 AND key = $2")
      .bind(workspace_id)
      .bind(&v3_blob_key)
      .fetch_one(&pool)
      .await
      .expect("query v3 extracted_search_text");
  assert!(
    v3_extracted
      .as_deref()
      .is_some_and(|t| t.contains("ReplacedInMyoxusGamma2026")),
    "outbound replacement blob must populate blobs.extracted_search_text, got {v3_extracted:?}"
  );

  // Run 6: Post-push exact 0-commit no-op.
  let commits_after_r5 = repo.commit_count();
  let run6_id = create_run(&store, &profile).await;
  let run6 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run6_id)
    .await
    .expect("run 6 post-push noop");
  assert_eq!(run6["docsUpdated"], 0);
  assert_eq!(repo.commit_count(), commits_after_r5);

  // Bilateral edit on binary_document -> ManualMerge rejected, GitWins preserves companion note.
  let pdf_v4_git = build_searchable_test_pdf("GitWinningPdfDelta2026");
  repo.set_remote_file("content/Finance/final-report.pdf", &pdf_v4_git);

  let pdf_v5_myoxus = build_searchable_test_pdf("MyoxusCompetingPdfEpsilon2026");
  let v5_blob_key = format!("user-upload-{}", Uuid::new_v4().simple());
  let v5_hash = file_hash(&pdf_v5_myoxus);
  blob_storage
    .write_blob(BlobWriteRequest {
      key: myoxus_application::ports::blob::BlobKey::parse(&v5_blob_key)
        .unwrap()
        .storage_key(workspace_id),
      body: bytes::Bytes::from(pdf_v5_myoxus.clone()),
      content_type: Some("application/pdf".to_string()),
    })
    .await
    .expect("write v5 blob");
  sqlx::query(
    "INSERT INTO blobs (workspace_id, key, mime, size, checksum, status)
     VALUES ($1, $2, 'application/pdf', $3, $4, 'completed')",
  )
  .bind(workspace_id)
  .bind(&v5_blob_key)
  .bind(pdf_v5_myoxus.len() as i64)
  .bind(&v5_hash)
  .execute(&pool)
  .await
  .expect("insert v5 blob row");
  let current_yjs = doc_service.load_full_doc(workspace_id, pdf_b.doc_id).await.unwrap();
  let v5_yjs = yjs::attachment_page::patch_bound_attachment_in_yjs(
    &current_yjs,
    Some(&v3_blob_key),
    false,
    "Final Report",
    &yjs::attachment_page::AttachmentBlockSpec {
      source_id: &v5_blob_key,
      name: "final-report.pdf",
      mime: "application/pdf",
      size: pdf_v5_myoxus.len() as i64,
      embed: true,
      style: Some("pdf"),
    },
  )
  .expect("patch to v5");
  update_myoxus_payload(&pool, workspace_id, pdf_b.doc_id, v5_yjs).await;

  let run7_id = create_run(&store, &profile).await;
  let run7 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run7_id)
    .await
    .expect("run 7 conflict detection");
  assert_eq!(run7["conflictsFound"], 1);
  let open_conflicts = store
    .get_conflicts_by_profile(profile.id, false)
    .await
    .expect("open conflicts");
  assert_eq!(open_conflicts.len(), 1);
  assert_eq!(open_conflicts[0].source_format, GitSyncSourceFormat::BinaryDocument);

  let res_ctx = ConflictResolutionContext {
    store: &store,
    profile: &profile,
    resolved_by: admin_id,
    blob_storage: Some(&blob_storage),
    config: None,
    policy: None,
    locks: None,
    lock_redis: None,
  };
  let manual_err = resolve_document_conflict_with_prepared_git_repo(
    &res_ctx,
    &open_conflicts[0],
    ConflictResolution::ManualMerge,
    Some("# nope".to_string()),
    Some(&repo),
    Some(&repo.remote_oid()),
  )
  .await
  .expect_err("ManualMerge must be rejected for binary_document");
  assert!(matches!(manual_err, ConflictResolutionError::InvalidResolution(_)));

  resolve_document_conflict_with_prepared_git_repo(
    &res_ctx,
    &open_conflicts[0],
    ConflictResolution::GitWins,
    None,
    Some(&repo),
    Some(&repo.remote_oid()),
  )
  .await
  .expect("GitWins conflict resolution");

  let after_git_wins = doc_service.load_full_doc(workspace_id, pdf_b.doc_id).await.unwrap();
  assert!(
    yjs::extract_text_from_yjs(&after_git_wins)
      .unwrap()
      .markdown
      .contains("Companion note: verified by CFO before board meeting."),
    "GitWins must preserve companion notes on binary_document"
  );
  let after_git_wins_binding = store.get_binding(pdf_b.id).await.expect("binding after GitWins");
  assert_eq!(
    after_git_wins_binding.content_hash.as_deref(),
    Some(file_hash(&pdf_v4_git).as_str())
  );

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn runner_enforces_file_handling_policy_inheritance_and_override_lock() {
  use myoxus_application::git_sync::{
    GitAuth, GitConnectionErrorClass, GitSyncLifecycleError, GitSyncLifecycleService, GitSyncProfilePatch,
    UpdateGitSyncProfile,
  };
  use myoxus_domain::git_sync::{GitSyncSourceFormat, OfficeSyncMode, StandaloneFileMode};

  let (_app, pool, auth_store, state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;

  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let repo = HarnessGitRepo::default();
  let blob_storage = MemoryBlobStorage::default();
  let locks = locking::new_locks();
  let mut profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/policy-inheritance.git",
    None,
  )
  .await;
  assert_eq!(profile.office_sync_mode, None);
  assert_eq!(profile.standalone_file_mode, None);

  let config_overrides = Arc::new(tokio::sync::RwLock::new(
    myoxus_api::config_reload::ConfigOverrides::default(),
  ));
  let runner_config = RunnerConfig {
    overview_service: state.workspace_overview_service(),
    repo_base_dir: repo_dir.path().join("repos"),
    crypto_key: app_config.crypto.private_key.clone(),
    config_overrides: config_overrides.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    mime_validation_mode: "strict".to_string(),
    ..RunnerConfig::default()
  };

  // Phase 1: Inheriting profile follows live Admin defaults (`convert_all` + `documents_only`).
  {
    let mut ov = config_overrides.write().await;
    ov.overrides.insert(
      "git_sync.default_office_sync_mode".to_string(),
      serde_json::json!("convert_all"),
    );
    ov.overrides.insert(
      "git_sync.default_standalone_file_mode".to_string(),
      serde_json::json!("documents_only"),
    );
    ov.overrides.insert(
      "git_sync.allow_workspace_file_handling_override".to_string(),
      serde_json::json!(true),
    );
  }
  let deck1 = build_test_pptx_bytes("Deck One", "Slide Inherit");
  let pdf1 = build_searchable_test_pdf("PolicyPdfOne");
  let txt1 = b"plain text under documents_only stays file binding\n".to_vec();
  repo.set_remote_file("content/Decks/Deck1.pptx", &deck1);
  repo.set_remote_file("content/Reports/Report1.pdf", &pdf1);
  repo.set_remote_file("content/Data/Note1.txt", &txt1);

  let run1_id = create_run(&store, &profile).await;
  let run1 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run1_id)
    .await
    .expect("run 1 inheriting live admin defaults");
  assert_eq!(run1["status"], "Completed");

  let bindings1 = store.get_bindings_by_profile(profile.id).await.expect("bindings 1");
  let file_bindings1 = store
    .get_file_bindings_by_profile(profile.id)
    .await
    .expect("file bindings 1");
  let deck1_b = bindings1
    .iter()
    .find(|b| b.repo_path == "content/Decks/Deck1.pptx")
    .expect("Deck1.pptx bound as document under convert_all");
  assert_eq!(deck1_b.source_format, GitSyncSourceFormat::Pptx);
  let pdf1_b = bindings1
    .iter()
    .find(|b| b.repo_path == "content/Reports/Report1.pdf")
    .expect("Report1.pdf bound as binary_document under documents_only");
  assert_eq!(pdf1_b.source_format, GitSyncSourceFormat::BinaryDocument);
  assert!(
    file_bindings1
      .iter()
      .any(|f| f.repo_path == "content/Data/Note1.txt" && !f.tombstoned),
    "Note1.txt must remain in git_sync_file_bindings under documents_only"
  );

  // Phase 2a: Workspace override `office_sync_mode = AttachmentPage` takes effect
  // when allowed, importing new `.docx` as `BinaryDocument` while leaving
  // already-bound `Deck1.pptx` (`Pptx`) and `Report1.pdf` untouched.
  profile.office_sync_mode = Some(OfficeSyncMode::AttachmentPage);
  profile.standalone_file_mode = Some(StandaloneFileMode::AttachmentPages);
  store
    .update_profile(&profile)
    .await
    .expect("set workspace AttachmentPage override");

  let spec2 = build_test_office_bytes(
    &pool,
    "Spec Two",
    "Body Two",
    myoxus_application::docx::OfficeExportFormat::Docx,
  )
  .await;
  repo.set_remote_file("content/Specs/Spec2.docx", &spec2);

  let run2a_id = create_run(&store, &profile).await;
  let run2a = run_sync_with_git_repo(
    &pool,
    &runner_config,
    &locks,
    &blob_storage,
    &repo,
    profile.id,
    run2a_id,
  )
  .await
  .expect("run 2a workspace AttachmentPage override");
  assert_eq!(run2a["status"], "Completed");

  let bindings2a = store.get_bindings_by_profile(profile.id).await.expect("bindings 2a");
  assert_eq!(
    bindings2a
      .iter()
      .find(|b| b.id == deck1_b.id)
      .expect("deck1 still bound")
      .source_format,
    GitSyncSourceFormat::Pptx
  );
  assert_eq!(
    bindings2a
      .iter()
      .find(|b| b.id == pdf1_b.id)
      .expect("pdf1 still bound")
      .source_format,
    GitSyncSourceFormat::BinaryDocument
  );
  let spec2_b = bindings2a
    .iter()
    .find(|b| b.repo_path == "content/Specs/Spec2.docx")
    .expect("Spec2.docx bound as AttachmentPage");
  assert_eq!(spec2_b.source_format, GitSyncSourceFormat::BinaryDocument);

  // Phase 2b: Workspace override `standalone_file_mode = RawFiles` routes new
  // standalone `.pdf` into `git_sync_file_bindings` without touching existing docs.
  profile.standalone_file_mode = Some(StandaloneFileMode::RawFiles);
  store
    .update_profile(&profile)
    .await
    .expect("set workspace RawFiles override");

  let pdf2 = build_searchable_test_pdf("PolicyPdfTwo");
  repo.set_remote_file("content/Reports/Report2.pdf", &pdf2);

  let run2_id = create_run(&store, &profile).await;
  let run2 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run2_id)
    .await
    .expect("run 2b workspace RawFiles override");
  assert_eq!(run2["status"], "Completed");

  let file_bindings2 = store
    .get_file_bindings_by_profile(profile.id)
    .await
    .expect("file bindings 2");
  // New Report2.pdf honors workspace override `RawFiles` -> `git_sync_file_bindings`.
  assert!(
    file_bindings2
      .iter()
      .any(|f| f.repo_path == "content/Reports/Report2.pdf" && !f.tombstoned),
    "Report2.pdf must stay in file_bindings under RawFiles override"
  );

  // Phase 3: Locking `allow_workspace_file_handling_override = false` enforces Admin
  // defaults without failing existing profiles with stored overrides, rejects new
  // non-null overrides, and still allows reset to None & unrelated edits.
  {
    let mut ov = config_overrides.write().await;
    ov.overrides.insert(
      "git_sync.default_office_sync_mode".to_string(),
      serde_json::json!("convert_documents_only"),
    );
    ov.overrides.insert(
      "git_sync.default_standalone_file_mode".to_string(),
      serde_json::json!("attachment_pages"),
    );
    ov.overrides.insert(
      "git_sync.allow_workspace_file_handling_override".to_string(),
      serde_json::json!(false),
    );
  }
  let spec3 = build_test_office_bytes(
    &pool,
    "Spec Three",
    "Body Three",
    myoxus_application::docx::OfficeExportFormat::Docx,
  )
  .await;
  let pdf3 = build_searchable_test_pdf("PolicyPdfThree");
  repo.set_remote_file("content/Specs/Spec3.docx", &spec3);
  repo.set_remote_file("content/Reports/Report3.pdf", &pdf3);

  let run3_id = create_run(&store, &profile).await;
  let run3 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run3_id)
    .await
    .expect("run 3 locked admin policy must succeed without failing profile");
  assert_eq!(run3["status"], "Completed");

  let bindings3 = store.get_bindings_by_profile(profile.id).await.expect("bindings 3");
  assert_eq!(
    bindings3
      .iter()
      .find(|b| b.repo_path == "content/Specs/Spec3.docx")
      .expect("Spec3.docx bound as Docx under locked Admin default")
      .source_format,
    GitSyncSourceFormat::Docx
  );
  assert_eq!(
    bindings3
      .iter()
      .find(|b| b.repo_path == "content/Reports/Report3.pdf")
      .expect("Report3.pdf bound as BinaryDocument under locked Admin default")
      .source_format,
    GitSyncSourceFormat::BinaryDocument
  );

  // Verify lifecycle service rejects new non-null overrides when locked, allows reset
  // to None (`Some(None)`), and allows unrelated edits (`branch`).
  let locked_policy = myoxus_api::git_sync_engine::policy::resolve_git_sync_policy(
    &runner_config.static_policy,
    &config_overrides.read().await.overrides,
  )
  .expect("resolve locked git sync policy")
  .lifecycle_policy();
  let lifecycle = GitSyncLifecycleService::new(
    Arc::new(SqlxGitSyncStore::new(pool.clone())),
    Arc::new(HarnessGitRepo::default()),
  );
  let remote_auth = GitAuth::HttpsToken {
    username: "x-access-token".to_string(),
    token: "harness-token".to_string(),
  };
  let rejected = lifecycle
    .update(
      &locked_policy,
      UpdateGitSyncProfile {
        profile_id: profile.id,
        patch: GitSyncProfilePatch {
          office_sync_mode: Some(Some(OfficeSyncMode::ConvertAll)),
          ..GitSyncProfilePatch::default()
        },
        credential: None,
        remote_auth: remote_auth.clone(),
      },
    )
    .await
    .expect_err("locked policy must reject non-null override");
  assert!(
    matches!(
      rejected,
      GitSyncLifecycleError::Connection(ref failure) if failure.class == GitConnectionErrorClass::PolicyDenied
    ),
    "expected PolicyDenied error, got {rejected:?}"
  );

  // Unrelated edit succeeds even while stored overrides remain on the profile.
  lifecycle
    .update(
      &locked_policy,
      UpdateGitSyncProfile {
        profile_id: profile.id,
        patch: GitSyncProfilePatch {
          branch: Some("main".to_string()),
          ..GitSyncProfilePatch::default()
        },
        credential: None,
        remote_auth: remote_auth.clone(),
      },
    )
    .await
    .expect("unrelated edit allowed under locked file-handling policy");

  // Resetting overrides back to inherit (`Some(None)`) is always allowed under lock.
  let reset_profile = lifecycle
    .update(
      &locked_policy,
      UpdateGitSyncProfile {
        profile_id: profile.id,
        patch: GitSyncProfilePatch {
          office_sync_mode: Some(None),
          standalone_file_mode: Some(None),
          ..GitSyncProfilePatch::default()
        },
        credential: None,
        remote_auth,
      },
    )
    .await
    .expect("resetting overrides to inherit allowed under lock");
  assert_eq!(reset_profile.office_sync_mode, None);
  assert_eq!(reset_profile.standalone_file_mode, None);

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn runner_quarantines_encrypted_docx_mime_denied_broken_attachment_and_upgrades_legacy_file_binding() {
  use myoxus_domain::git_sync::{GitSyncFileDiagnosticKind, GitSyncSourceFormat};

  let (_app, pool, auth_store, state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;

  let app_config = AppConfig::load().expect("load app config");
  let store = SqlxGitSyncStore::new(pool.clone());
  let repo_dir = TempDir::new().expect("repo tempdir");
  let repo = HarnessGitRepo::default();
  let blob_storage = MemoryBlobStorage::default();
  let locks = locking::new_locks();
  let profile = create_test_profile(
    &pool,
    &store,
    &app_config,
    workspace_id,
    admin_id,
    "https://example.test/myoxus/quarantine-and-cutover.git",
    None,
  )
  .await;

  let runner_config = RunnerConfig {
    overview_service: state.workspace_overview_service(),
    repo_base_dir: repo_dir.path().join("repos"),
    crypto_key: app_config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    mime_allowlist_admin: app_config.git_sync.mime_allowlist_admin.clone(),
    mime_blocklist_admin: app_config.git_sync.mime_blocklist_admin.clone(),
    mime_validation_mode: "strict".to_string(),
    ..RunnerConfig::default()
  };

  let report_pdf = build_searchable_test_pdf("LegacyCutoverReport2026");
  let legacy_blob_key = format!("git-sync/{}/objects/{}", profile.id, file_hash(&report_pdf));
  let legacy_file_binding_id = seed_file_binding(
    &pool,
    &profile,
    &legacy_blob_key,
    "content/report.pdf",
    &report_pdf,
    false,
  )
  .await;
  seed_file_baseline(&pool, &profile, &legacy_blob_key, "content/report.pdf", &report_pdf).await;

  // Real password-protected `.docx` (OOXML Agile encrypted container inside OLE CFB).
  let plain_docx = build_test_office_bytes(
    &pool,
    "Locked Spec",
    "Top secret body",
    myoxus_application::docx::OfficeExportFormat::Docx,
  )
  .await;
  let locked_docx = wordcraft_docx::encrypt(&plain_docx, "top-secret-password").expect("encrypt docx");
  // Executable binary with MZ header -> `application/x-msdownload` blocked in strict mode.
  let mut exe_bytes = b"MZ\x90\x00\x03\x00\x00\x00\x04\x00\x00\x00\xff\xff\x00\x00".to_vec();
  exe_bytes.extend_from_slice(&[0u8; 64]);

  repo.set_remote_file("content/report.pdf", &report_pdf);
  repo.set_remote_file("content/locked.docx", &locked_docx);
  repo.set_remote_file("content/malware.exe", &exe_bytes);
  repo.set_remote_file("content/sibling.md", b"# Sibling\n\nStill syncs cleanly.\n");

  // Run 1: Quarantines encrypted `.docx` and strict-denied `.exe`, upgrades legacy
  // `content/report.pdf` file binding atomically, and syncs `content/sibling.md`.
  let run1_id = create_run(&store, &profile).await;
  let run1 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run1_id)
    .await
    .expect("run 1 quarantine & legacy upgrade");
  assert_eq!(run1["status"], "Completed");
  assert_eq!(run1["docsCreated"], 2); // sibling.md + upgraded report.pdf

  let stored_run1 = store.get_run(run1_id).await.expect("stored run 1");
  assert_eq!(
    stored_run1.files_denied, 1,
    "strict-blocked .exe increments files_denied"
  );
  assert!(
    stored_run1
      .file_diagnostics
      .iter()
      .any(|d| { d.repo_path == "content/locked.docx" && d.kind == GitSyncFileDiagnosticKind::PasswordProtected }),
    "expected PasswordProtected diagnostic for locked.docx, got {:?}",
    stored_run1.file_diagnostics
  );
  assert!(
    stored_run1
      .file_diagnostics
      .iter()
      .any(|d| d.repo_path == "content/malware.exe" && d.kind == GitSyncFileDiagnosticKind::MimeDenied),
    "expected MimeDenied diagnostic for malware.exe, got {:?}",
    stored_run1.file_diagnostics
  );

  // Verify legacy file binding tombstoned cleanly and promoted to document binding.
  let legacy_tombstoned: bool = sqlx::query_scalar("SELECT tombstoned FROM git_sync_file_bindings WHERE id = $1")
    .bind(legacy_file_binding_id)
    .fetch_one(&pool)
    .await
    .expect("query legacy file binding");
  assert!(legacy_tombstoned, "legacy file binding must be tombstoned atomically");

  let bindings = store.get_bindings_by_profile(profile.id).await.expect("doc bindings");
  assert!(
    bindings
      .iter()
      .any(|b| b.repo_path == "content/sibling.md" && b.source_format == GitSyncSourceFormat::Markdown)
  );
  let pdf_binding = bindings
    .iter()
    .find(|b| b.repo_path == "content/report.pdf" && !b.tombstone)
    .expect("upgraded report.pdf document binding");
  assert_eq!(pdf_binding.source_format, GitSyncSourceFormat::BinaryDocument);
  assert!(!bindings.iter().any(|b| b.repo_path == "content/locked.docx"));

  // Run 2: Remove the bound attachment block on `content/report.pdf` in Myoxus and
  // add a new sibling Markdown doc -> must fail closed for `report.pdf` with
  // `ConversionFailed` diagnostic, preserve Git `content/report.pdf` intact, and
  // still sync `content/sibling2.md`.
  let mut empty_note_builder = yjs::YjsDocumentBuilder::new("report");
  empty_note_builder.push_paragraph(&[yjs::YjsTextSegment::plain("User accidentally deleted the PDF block.")]);
  update_myoxus_payload(&pool, workspace_id, pdf_binding.doc_id, empty_note_builder.encode()).await;
  repo.set_remote_file("content/sibling2.md", b"# Sibling Two\n\nUnaffected.\n");

  let run2_id = create_run(&store, &profile).await;
  let run2 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run2_id)
    .await
    .expect("run 2 broken attachment quarantine");
  assert_eq!(run2["status"], "Completed");
  assert_eq!(
    repo.remote_bytes("content/report.pdf").as_deref(),
    Some(report_pdf.as_slice()),
    "Git binary must NOT be corrupted or deleted when attachment block is removed"
  );
  let stored_run2 = store.get_run(run2_id).await.expect("stored run 2");
  assert!(
    stored_run2
      .file_diagnostics
      .iter()
      .any(|d| d.repo_path == "content/report.pdf" && d.kind == GitSyncFileDiagnosticKind::ConversionFailed),
    "expected ConversionFailed diagnostic for removed attachment block, got {:?}",
    stored_run2.file_diagnostics
  );
  let bindings_r2 = store
    .get_bindings_by_profile(profile.id)
    .await
    .expect("doc bindings r2");
  assert!(
    bindings_r2
      .iter()
      .any(|b| b.repo_path == "content/sibling2.md" && !b.tombstone),
    "sibling2.md must still sync cleanly despite quarantined binary_document"
  );

  // Run 3: Block `application/pdf` in strict mode for ALREADY-BOUND `content/report.pdf`
  // -> must quarantine (`MimeDenied`), NOT trigger `DeleteInMyoxus`, and leave
  // the bound Myoxus document alive (`deleted_at IS NULL`).
  let mut strict_pdf_blocked_cfg = runner_config.clone();
  strict_pdf_blocked_cfg
    .mime_blocklist_admin
    .push("application/pdf".to_string());
  let run3_id = create_run(&store, &profile).await;
  let run3 = run_sync_with_git_repo(
    &pool,
    &strict_pdf_blocked_cfg,
    &locks,
    &blob_storage,
    &repo,
    profile.id,
    run3_id,
  )
  .await
  .expect("run 3 strict-blocked bound pdf quarantine");
  assert_eq!(run3["status"], "Completed");
  assert_eq!(
    run3["docsDeleted"], 0,
    "scan-time MIME denial on an already-bound doc must never trigger DeleteInMyoxus"
  );
  let pdf_doc_deleted: bool = sqlx::query_scalar("SELECT deleted_at IS NOT NULL FROM docs WHERE id = $1")
    .bind(pdf_binding.doc_id)
    .fetch_one(&pool)
    .await
    .expect("query bound pdf doc deletion state");
  assert!(
    !pdf_doc_deleted,
    "bound pdf document must remain active when MIME-denied"
  );

  // Also verify `myoxus-doc-pipeline` `docx` + `html` features are compiled into
  // `myoxus-api` by exercising subprocess search extraction on `.rtf` and `.html`.
  let rtf_bytes = br#"{\rtf1\ansi\deff0 {\fonttbl{\f0 Arial;}} UniqueRtfSearchToken2026 }"#;
  let rtf_extracted = myoxus_api::git_sync_engine::codecs::binary_document::extract_search_text_for_binary(
    "content/memo.rtf",
    "application/rtf",
    rtf_bytes,
  )
  .await;
  assert!(
    rtf_extracted
      .as_deref()
      .is_some_and(|text| text.contains("UniqueRtfSearchToken2026")),
    "expected RTF search text via subprocess parser, got {rtf_extracted:?}"
  );
  let html_bytes = b"<!doctype html><html><body><h1>UniqueHtmlSearchToken2026</h1></body></html>";
  let html_extracted = myoxus_api::git_sync_engine::codecs::binary_document::extract_search_text_for_binary(
    "content/page.html",
    "text/html",
    html_bytes,
  )
  .await;
  assert!(
    html_extracted
      .as_deref()
      .is_some_and(|text| text.contains("UniqueHtmlSearchToken2026")),
    "expected HTML search text via subprocess parser, got {html_extracted:?}"
  );

  helpers::cleanup_users(&pool, &[admin_id]).await;
}

// ─── GSH-06 Regression Tests 3, 4 & 5 ────────────────────────────────────────

#[tokio::test]
async fn runner_mixed_markdown_references_binary_bindings_and_null_external_id_converge() {
  use futures_util::FutureExt;
  use myoxus_domain::git_sync::GitSyncSourceFormat;

  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let (_app, pool, auth_store, state) = helpers::setup_app_with_state().await;
  cleanup_git_sync_policy(&pool).await;
  upsert_app_config(&pool, "git_sync.enabled", json!(true)).await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;

  let outcome = std::panic::AssertUnwindSafe(async {
    let app_config = AppConfig::load().expect("load app config");
    let store = SqlxGitSyncStore::new(pool.clone());
    let repo_dir = TempDir::new().expect("repo tempdir");
    let repo = HarnessGitRepo::default();
    let blob_storage = MemoryBlobStorage::default();
    let locks = locking::new_locks();
    let profile = create_test_profile(
      &pool,
      &store,
      &app_config,
      workspace_id,
      admin_id,
      &format!("https://example.test/myoxus/mixed-refs-binary-null-ext-{workspace_id}.git"),
      None,
    )
    .await;
    let runner_config = RunnerConfig {
      overview_service: state.workspace_overview_service(),
      repo_base_dir: repo_dir.path().join("repos"),
      crypto_key: app_config.crypto.private_key.clone(),
      min_free_disk_mb: 0,
      max_mirror_storage_mb: 0,
      mime_allowlist_admin: app_config.git_sync.mime_allowlist_admin.clone(),
      mime_blocklist_admin: app_config.git_sync.mime_blocklist_admin.clone(),
      mime_validation_mode: "strict".to_string(),
      ..RunnerConfig::default()
    };

    // 1) Markdown docs with native block reference (triggers `needs_native_targets == true`).
    let source_id = seed_myoxus_doc(&pool, workspace_id, admin_id, "Ref Source", "placeholder").await;
    let target_id = seed_myoxus_doc(&pool, workspace_id, admin_id, "Ref Target", "# Ref Target\n\nBody.\n").await;
    let unkeyed_id = seed_myoxus_doc(&pool, workspace_id, admin_id, "Unkeyed Note", "# Unkeyed Note\n\nNo ext id.\n").await;

    let target_ext = "MixedRefTargetExt1";
    sqlx::query("UPDATE docs SET external_id = $2 WHERE id = $1")
      .bind(source_id)
      .bind("MixedRefSourceExt1")
      .execute(&pool)
      .await
      .expect("set source external_id");
    sqlx::query("UPDATE docs SET external_id = $2 WHERE id = $1")
      .bind(target_id)
      .bind(target_ext)
      .execute(&pool)
      .await
      .expect("set target external_id");

    let mut target_builder = yjs::YjsDocumentBuilder::new("Ref Target");
    let target_block_id = target_builder.push_paragraph_under(&[yjs::YjsTextSegment::plain("Anchored target block.")], None);
    update_myoxus_payload(&pool, workspace_id, target_id, target_builder.encode()).await;

    let mut source_builder = yjs::YjsDocumentBuilder::new("Ref Source");
    let mut ref_seg = yjs::YjsTextSegment::plain(" ");
    ref_seg.reference = Some(yjs::MarkdownDocumentReference {
      page_id: target_ext.to_string(),
      title: Some("Ref Target".to_string()),
      description: None,
      params: Some(json!({ "mode": "page", "blockIds": [target_block_id.clone()] })),
    });
    source_builder.push_paragraph(&[ref_seg]);
    update_myoxus_payload(&pool, workspace_id, source_id, source_builder.encode()).await;

    // 2) Seed a real `.docx` and a real `.pdf` in Git.
    let docx_bytes = build_test_office_bytes(
      &pool,
      "Office Contract",
      "Canonical Office body.",
      myoxus_application::docx::OfficeExportFormat::Docx,
    )
    .await;
    let pdf_bytes = build_searchable_test_pdf("MixedWorkspacePdf2026");
    repo.set_remote_file("content/office-contract.docx", &docx_bytes);
    repo.set_remote_file("content/spec.pdf", &pdf_bytes);

    // Run 1: mixes Markdown references + external_id = NULL + .docx + .pdf without panic or asset duplication.
    let run1_id = create_run(&store, &profile).await;
    let run1 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run1_id)
      .await
      .expect("run 1 mixed workspace");
    assert_eq!(run1["status"], "Completed");
    assert_eq!(run1["docsCreated"], 5, "3 Myoxus md + 1 docx + 1 pdf");

    let bindings = store.get_bindings_by_profile(profile.id).await.expect("doc bindings");
    let docx_binding = bindings
      .iter()
      .find(|b| b.repo_path == "content/office-contract.docx" && !b.tombstone)
      .expect("docx binding");
    assert_eq!(docx_binding.source_format, GitSyncSourceFormat::Docx);
    let pdf_binding = bindings
      .iter()
      .find(|b| b.repo_path == "content/spec.pdf" && !b.tombstone)
      .expect("pdf binding");
    assert_eq!(pdf_binding.source_format, GitSyncSourceFormat::BinaryDocument);
    assert_eq!(pdf_binding.content_hash.as_deref(), Some(file_hash(&pdf_bytes).as_str()));
    let docx_baseline_r1: String =
      sqlx::query_scalar("SELECT baseline_content_hash FROM git_sync_document_bindings WHERE id = $1")
        .bind(docx_binding.id)
        .fetch_one(&pool)
        .await
        .expect("docx baseline r1");
    let pdf_baseline_r1: String =
      sqlx::query_scalar("SELECT baseline_content_hash FROM git_sync_document_bindings WHERE id = $1")
        .bind(pdf_binding.id)
        .fetch_one(&pool)
        .await
        .expect("pdf baseline r1");
    let source_exported_r1 = repo
      .remote_text("content/ref-source.md")
      .expect("exported Ref Source markdown");
    assert!(
      source_exported_r1.contains("ref-target.md#"),
      "block reference must resolve to target block fragment (proving needs_native_targets == true): {source_exported_r1}"
    );
    assert!(
      bindings.iter().any(|b| b.doc_id == unkeyed_id && !b.tombstone),
      "external_id = NULL document must still export cleanly"
    );

    // Zero assets/ duplication of the .pdf attachment blob.
    let file_bindings = store
      .get_file_bindings_by_profile(profile.id)
      .await
      .expect("file bindings");
    assert!(
      file_bindings.is_empty(),
      "non-Markdown Attachment Page blobs must never be duplicated into assets/ file bindings: {file_bindings:?}"
    );
    let remote_paths: Vec<String> = repo.files.lock().expect("files").keys().cloned().collect();
    assert!(
      !remote_paths.iter().any(|p| p.contains("/assets/") && p.ends_with(".pdf")),
      "PDF Attachment Page must not duplicate into assets/: {remote_paths:?}"
    );

    // Run 2 (unchanged): strictly 0 commits, 0 updates, 0 conflicts.
    let commits_after_r1 = repo.commit_count();
    let run2_id = create_run(&store, &profile).await;
    let run2 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run2_id)
      .await
      .expect("run 2 convergence");
    assert_eq!(run2["status"], "Completed");
    assert_eq!(run2["docsCreated"], 0);
    assert_eq!(run2["docsUpdated"], 0);
    assert_eq!(run2["docsDeleted"], 0);
    assert_eq!(run2["conflictsFound"], 0);
    assert_eq!(
      repo.commit_count(),
      commits_after_r1,
      "Run 2 must converge with 0 commits when mixed refs, binary bindings, and NULL external_id docs are unchanged"
    );

    // Run 3: edit ONLY the Markdown doc with references (re-triggers `needs_native_targets == true`
    // while .docx and .pdf are unchanged) -> neither .docx nor .pdf hash or asset binding changes.
    let mut source_v2 = yjs::YjsDocumentBuilder::new("Ref Source");
    let mut ref_seg2 = yjs::YjsTextSegment::plain(" ");
    ref_seg2.reference = Some(yjs::MarkdownDocumentReference {
      page_id: target_ext.to_string(),
      title: Some("Ref Target".to_string()),
      description: None,
      params: Some(json!({ "mode": "page", "blockIds": [target_block_id] })),
    });
    source_v2.push_paragraph(&[yjs::YjsTextSegment::plain("Updated link: "), ref_seg2]);
    update_myoxus_payload(&pool, workspace_id, source_id, source_v2.encode()).await;

    let run3_id = create_run(&store, &profile).await;
    let run3 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run3_id)
      .await
      .expect("run 3 incremental ref edit");
    assert_eq!(run3["status"], "Completed");
    assert_eq!(run3["docsUpdated"], 1, "only Ref Source should update, never .docx or .pdf");
    let docx_baseline_r3: String =
      sqlx::query_scalar("SELECT baseline_content_hash FROM git_sync_document_bindings WHERE id = $1")
        .bind(docx_binding.id)
        .fetch_one(&pool)
        .await
        .expect("docx baseline r3");
    let pdf_baseline_r3: String =
      sqlx::query_scalar("SELECT baseline_content_hash FROM git_sync_document_bindings WHERE id = $1")
        .bind(pdf_binding.id)
        .fetch_one(&pool)
        .await
        .expect("pdf baseline r3");
    assert_eq!(docx_baseline_r3, docx_baseline_r1, "docx baseline M_L hash must remain intact");
    assert_eq!(pdf_baseline_r3, pdf_baseline_r1, "pdf baseline M_L hash must remain intact");
    assert!(
      store
        .get_file_bindings_by_profile(profile.id)
        .await
        .expect("file bindings r3")
        .is_empty(),
      "incremental run with needs_native_targets must never duplicate binary blobs into assets/"
    );
    let commits_after_r3 = repo.commit_count();
    let run4_id = create_run(&store, &profile).await;
    let run4 = run_sync_with_git_repo(&pool, &runner_config, &locks, &blob_storage, &repo, profile.id, run4_id)
      .await
      .expect("run 4 post-edit convergence");
    assert_eq!(run4["docsUpdated"], 0);
    assert_eq!(repo.commit_count(), commits_after_r3);

    // Explicitly verify `capture_myoxus_docs_with_effective_paths` handles a row absent
    // from `external_ids` (legacy `external_id = NULL`) while `needs_native_targets == true`
    // alongside non-Markdown `.docx`/`.pdf` docs without panicking or leaking binary blobs
    // into `prepared.snapshots`.
    let mut loaded_direct = loader::load_myoxus_docs(&pool, workspace_id)
      .await
      .expect("load docs for unkeyed capture check");
    loaded_direct.reference_external_ids.remove(&unkeyed_id);
    for doc in &mut loaded_direct.docs {
      if doc.doc_id == source_id {
        doc.planned_repo_path = Some("content/ref-source.md".to_string());
      } else if doc.doc_id == target_id {
        doc.planned_repo_path = Some("content/ref-target.md".to_string());
      } else if doc.doc_id == unkeyed_id {
        doc.planned_repo_path = Some("content/unkeyed-note.md".to_string());
      } else if doc.doc_id == docx_binding.doc_id {
        doc.planned_repo_path = Some("content/office-contract.docx".to_string());
      } else if doc.doc_id == pdf_binding.doc_id {
        doc.planned_repo_path = Some("content/spec.pdf".to_string());
      }
    }
    let effective_paths: HashMap<Uuid, String> = loaded_direct
      .docs
      .iter()
      .filter_map(|d| d.planned_repo_path.as_ref().map(|p| (d.doc_id, p.clone())))
      .collect();
    let md_projection_ids: std::collections::HashSet<Uuid> =
      std::collections::HashSet::from([source_id, target_id, unkeyed_id]);
    let non_md_ids: std::collections::HashSet<Uuid> =
      std::collections::HashSet::from([docx_binding.doc_id, pdf_binding.doc_id]);
    let direct_captured = loader::capture_myoxus_docs_with_effective_paths(
      &pool,
      loader::CaptureProjectionInput {
        workspace_id,
        server_origin: "https://myoxus.test",
        docs: &loaded_direct.docs,
        authorized_documents: &loaded_direct.reference_documents,
        external_ids: &loaded_direct.reference_external_ids,
        projection_doc_ids: &md_projection_ids,
        non_markdown_doc_ids: &non_md_ids,
        unchanged_git_only_moved_doc_ids: &std::collections::HashSet::new(),
        effective_paths: &effective_paths,
      },
    )
    .await
    .expect("capture with unkeyed doc + needs_native_targets + non-markdown bindings");
    assert!(
      direct_captured
        .capture
        .snapshots
        .contains_key(&unkeyed_id.to_string()),
      "unkeyed doc must remain projectable via fallback UUID key"
    );
    for non_md_doc_id in [docx_binding.doc_id, pdf_binding.doc_id] {
      let key = loaded_direct
        .reference_external_ids
        .get(&non_md_doc_id)
        .cloned()
        .unwrap_or_else(|| non_md_doc_id.to_string());
      assert!(
        !direct_captured.capture.snapshots.contains_key(&key),
        "non-Markdown doc {non_md_doc_id} must be stripped from prepared.snapshots"
      );
    }
    let (direct_failures, direct_failed_ids, _, _) = loader::project_myoxus_docs_with_effective_paths(
      &mut loaded_direct.docs,
      loader::ProjectDocsInput {
        external_ids: &loaded_direct.reference_external_ids,
        captured: direct_captured.capture,
        selected: &direct_captured.selected,
        parallel_threshold: 10,
        asset_paths: &HashMap::new(),
        effective_paths: &effective_paths,
        baseline_paths: None,
        git_only_moved_doc_ids: &std::collections::HashSet::new(),
      },
    )
    .await
    .expect("project unkeyed + ref docs");
    assert_eq!((direct_failures, direct_failed_ids), (0, Vec::new()));
    let unkeyed_md = loaded_direct
      .docs
      .iter()
      .find(|d| d.doc_id == unkeyed_id)
      .and_then(|d| d.markdown.as_deref())
      .expect("projected markdown for unkeyed doc");
    assert!(unkeyed_md.contains("No ext id."), "{unkeyed_md}");
  })
  .catch_unwind()
  .await;

  cleanup_git_sync_policy(&pool).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}

#[tokio::test]
async fn runner_incremental_legacy_file_promotion_guard_and_pull_only_folder_casing() {
  use futures_util::FutureExt;
  use myoxus_domain::git_sync::{GitSyncSourceFormat, StandaloneFileMode};

  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let (_app, pool, auth_store, state) = helpers::setup_app_with_state().await;
  cleanup_git_sync_policy(&pool).await;
  upsert_app_config(&pool, "git_sync.enabled", json!(true)).await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;

  let outcome = std::panic::AssertUnwindSafe(async {
    let app_config = AppConfig::load().expect("load app config");
    let store = SqlxGitSyncStore::new(pool.clone());
    let repo_dir = TempDir::new().expect("repo tempdir");
    let repo = HarnessGitRepo::default();
    let blob_storage = MemoryBlobStorage::default();
    let locks = locking::new_locks();
    let mut profile = create_test_profile(
      &pool,
      &store,
      &app_config,
      workspace_id,
      admin_id,
      &format!("https://example.test/myoxus/legacy-guard-{workspace_id}.git"),
      None,
    )
    .await;
    // Start in GitToMyoxus + raw_files so Git `.md` files never contain Markdown links
    // to `diagrams/*.png` — ensuring `worktree_scan.superseded_file_bindings` genuinely
    // includes all 4 PNGs when we switch to `attachment_pages` for incremental Run 2.
    sqlx::query(
      "UPDATE git_sync_profiles
       SET sync_direction = 'GitToMyoxus', standalone_file_mode = 'raw_files'
       WHERE id = $1",
    )
    .bind(profile.id)
    .execute(&pool)
    .await
    .expect("set GitToMyoxus raw_files mode");
    profile.sync_direction = SyncDirection::GitToMyoxus;
    profile.standalone_file_mode = Some(StandaloneFileMode::RawFiles);

    let runner_config = RunnerConfig {
      overview_service: state.workspace_overview_service(),
      repo_base_dir: repo_dir.path().join("repos"),
      crypto_key: app_config.crypto.private_key.clone(),
      min_free_disk_mb: 0,
      max_mirror_storage_mb: 0,
      mime_allowlist_admin: app_config.git_sync.mime_allowlist_admin.clone(),
      mime_blocklist_admin: app_config.git_sync.mime_blocklist_admin.clone(),
      mime_validation_mode: "strict".to_string(),
      ..RunnerConfig::default()
    };

    // Part A: 3 legacy non-assets/ PNG file bindings referenced ONLY on the Myoxus side
    // (clean indexed, dirty=true, missing `document_blob_usage`), plus a 4th UNREFERENCED
    // legacy PNG (`unreferenced.png`) that MUST promote to `BinaryDocument` — proving
    // `superseded_file_bindings` actually fires in Run 2 and blocks only the 3 referenced ones.
    let mut png_clean = PNG_BYTES.to_vec();
    png_clean.extend_from_slice(b"CLEAN");
    let mut png_dirty = PNG_BYTES.to_vec();
    png_dirty.extend_from_slice(b"DIRTY");
    let mut png_missing = PNG_BYTES.to_vec();
    png_missing.extend_from_slice(b"MISSING");
    let mut png_unreferenced = PNG_BYTES.to_vec();
    png_unreferenced.extend_from_slice(b"UNREFERENCED");

    let referenced_cases = [
      (
        "content/diagrams/clean.png",
        "content/clean-ref.md",
        "Clean Ref",
        &png_clean,
      ),
      (
        "content/diagrams/dirty.png",
        "content/dirty-ref.md",
        "Dirty Ref",
        &png_dirty,
      ),
      (
        "content/diagrams/missing.png",
        "content/missing-ref.md",
        "Missing Ref",
        &png_missing,
      ),
    ];
    let mut legacy_blob_keys = Vec::new();
    let mut legacy_fb_ids = Vec::new();

    for (png_path, md_path, title, bytes) in referenced_cases {
      let hash = file_hash(bytes);
      let blob_key = blob_key_for_content(profile.id, &hash);
      blob_storage
        .write_blob(BlobWriteRequest {
          key: format!("{workspace_id}/{blob_key}"),
          body: Bytes::from(bytes.clone()),
          content_type: Some("image/png".to_string()),
        })
        .await
        .expect("seed legacy blob");
      sqlx::query(
        "INSERT INTO blobs (workspace_id, key, mime, size, checksum, status, created_at)
         VALUES ($1, $2, 'image/png', $3, $4, 'completed', now())",
      )
      .bind(workspace_id)
      .bind(&blob_key)
      .bind(bytes.len() as i64)
      .bind(&hash)
      .execute(&pool)
      .await
      .expect("register legacy blob");
      let fb_id = seed_file_binding(&pool, &profile, &blob_key, png_path, bytes, false).await;
      seed_file_baseline(&pool, &profile, &blob_key, png_path, bytes).await;
      repo.set_remote_file(png_path, bytes);
      repo.set_remote_file(
        md_path,
        format!("# {title}\n\nPlain Git markdown without image links.\n").as_bytes(),
      );
      legacy_blob_keys.push(blob_key);
      legacy_fb_ids.push(fb_id);
    }

    // 4th unreferenced legacy PNG — must promote once switched to `attachment_pages`.
    let unref_hash = file_hash(&png_unreferenced);
    let unref_blob_key = blob_key_for_content(profile.id, &unref_hash);
    blob_storage
      .write_blob(BlobWriteRequest {
        key: format!("{workspace_id}/{unref_blob_key}"),
        body: Bytes::from(png_unreferenced.clone()),
        content_type: Some("image/png".to_string()),
      })
      .await
      .expect("seed unreferenced blob");
    sqlx::query(
      "INSERT INTO blobs (workspace_id, key, mime, size, checksum, status, created_at)
       VALUES ($1, $2, 'image/png', $3, $4, 'completed', now())",
    )
    .bind(workspace_id)
    .bind(&unref_blob_key)
    .bind(png_unreferenced.len() as i64)
    .bind(&unref_hash)
    .execute(&pool)
    .await
    .expect("register unreferenced blob");
    let unref_fb_id = seed_file_binding(
      &pool,
      &profile,
      &unref_blob_key,
      "content/diagrams/unreferenced.png",
      &png_unreferenced,
      false,
    )
    .await;
    seed_file_baseline(
      &pool,
      &profile,
      &unref_blob_key,
      "content/diagrams/unreferenced.png",
      &png_unreferenced,
    )
    .await;
    repo.set_remote_file("content/diagrams/unreferenced.png", &png_unreferenced);
    repo.set_remote_file("content/trigger-doc.md", b"# Trigger Doc\n\nV1.\n");

    // Run 1 (`GitToMyoxus`, `raw_files`): imports the 4 plain Git `.md` docs with baselines.
    let run1_id = create_run(&store, &profile).await;
    let run1 = Box::pin(run_sync_with_git_repo(
      &pool,
      &runner_config,
      &locks,
      &blob_storage,
      &repo,
      profile.id,
      run1_id,
    ))
    .await
    .expect("run 1 initial pull");
    assert_eq!(run1["status"], "Completed");
    assert_eq!(run1["docsCreated"], 4);

    let bindings_r1 = store.get_bindings_by_profile(profile.id).await.expect("bindings r1");
    let find_doc = |path: &str| {
      bindings_r1
        .iter()
        .find(|b| b.repo_path == path && !b.tombstone)
        .unwrap_or_else(|| panic!("binding for {path}"))
        .doc_id
    };
    let ref_doc_ids = vec![
      find_doc("content/clean-ref.md"),
      find_doc("content/dirty-ref.md"),
      find_doc("content/missing-ref.md"),
    ];
    let trigger_doc_id = find_doc("content/trigger-doc.md");

    // Embed each legacy PNG blob key into its Myoxus Markdown document (Git `.md` stays plain!).
    for ((_, _, title, _), (doc_id, blob_key)) in referenced_cases
      .iter()
      .zip(ref_doc_ids.iter().zip(legacy_blob_keys.iter()))
    {
      let mut builder = yjs::YjsDocumentBuilder::new(title);
      builder.push_image(blob_key, "Diagram");
      update_myoxus_payload(&pool, workspace_id, *doc_id, builder.encode()).await;
    }

    // Run 1b (`GitToMyoxus`, still `raw_files`): advances `last_sync` past the Myoxus image
    // embeds so the 3 Markdown referrers are unchanged (`effective_updated_at <= last_sync`) on Run 2.
    let run1b_id = create_run(&store, &profile).await;
    let run1b = Box::pin(run_sync_with_git_repo(
      &pool,
      &runner_config,
      &locks,
      &blob_storage,
      &repo,
      profile.id,
      run1b_id,
    ))
    .await
    .expect("run 1b watermark advance");
    assert_eq!(run1b["status"], "Completed");

    // Switch to `attachment_pages` and edit ONLY `trigger_doc_id` on Myoxus, then seed fresh
    // `document_graph_index_state` rows so Run 2 projects ONLY `trigger_doc_id` (`== 1`), leaving
    // all 3 Markdown referrers unprojected while all 4 PNGs enter `superseded_file_bindings`.
    sqlx::query("UPDATE git_sync_profiles SET standalone_file_mode = 'attachment_pages' WHERE id = $1")
      .bind(profile.id)
      .execute(&pool)
      .await
      .expect("switch to attachment_pages");
    profile.standalone_file_mode = Some(StandaloneFileMode::AttachmentPages);

    update_myoxus_doc(&pool, workspace_id, trigger_doc_id, "Trigger Doc", "# Trigger\n\nV2.\n").await;

    let graph_inventory = loader::load_myoxus_docs(&pool, workspace_id)
      .await
      .expect("load graph freshness inventory");
    for doc_id in ref_doc_ids.iter().copied().chain(std::iter::once(trigger_doc_id)) {
      let updated_at = graph_inventory.effective_updated_at[&doc_id];
      sqlx::query(
        "INSERT INTO document_graph_index_state
           (workspace_id, doc_id, source_updated_at, indexed_at, stale_state, occurrence_count)
         VALUES ($1, $2, $3, now(), 'current', 0)
         ON CONFLICT (workspace_id, doc_id) DO UPDATE
           SET source_updated_at = EXCLUDED.source_updated_at,
               indexed_at = EXCLUDED.indexed_at,
               stale_state = 'current',
               occurrence_count = 0",
      )
      .bind(workspace_id)
      .bind(doc_id)
      .bind(updated_at)
      .execute(&pool)
      .await
      .expect("seed fresh document_graph_index_state");
    }

    // Prepare exact `document_blob_usage` states before incremental Run 2:
    // - doc 0 (clean): indexed, dirty = false, keys = ["<workspace_id>/<blob_key>"]
    // - doc 1 (dirty): dirty = true, keys = [] (must fall back to bounded Yjs scan)
    // - doc 2 (missing): row deleted completely (must fall back to bounded Yjs scan)
    sqlx::query(
      "INSERT INTO document_blob_usage (workspace_id, doc_id, keys, dirty, available_at)
       VALUES ($1, $2, $3, false, now())
       ON CONFLICT (workspace_id, doc_id) DO UPDATE SET keys = EXCLUDED.keys, dirty = false, available_at = now()",
    )
    .bind(workspace_id)
    .bind(ref_doc_ids[0])
    .bind(&vec![format!("{workspace_id}/{}", legacy_blob_keys[0])])
    .execute(&pool)
    .await
    .expect("seed clean document_blob_usage");

    sqlx::query(
      "INSERT INTO document_blob_usage (workspace_id, doc_id, keys, dirty, available_at)
       VALUES ($1, $2, $3, true, now())
       ON CONFLICT (workspace_id, doc_id) DO UPDATE SET keys = EXCLUDED.keys, dirty = true, available_at = now()",
    )
    .bind(workspace_id)
    .bind(ref_doc_ids[1])
    .bind(&Vec::<String>::new())
    .execute(&pool)
    .await
    .expect("seed dirty document_blob_usage");

    sqlx::query("DELETE FROM document_blob_usage WHERE workspace_id = $1 AND doc_id = $2")
      .bind(workspace_id)
      .bind(ref_doc_ids[2])
      .execute(&pool)
      .await
      .expect("delete document_blob_usage row");

    let run2_id = create_run(&store, &profile).await;
    let run2 = Box::pin(run_sync_with_git_repo(
      &pool,
      &runner_config,
      &locks,
      &blob_storage,
      &repo,
      profile.id,
      run2_id,
    ))
    .await
    .expect("run 2 incremental legacy guard");
    assert_eq!(run2["status"], "Completed");
    assert_eq!(
      run2["documentGraphDependenciesUsed"], true,
      "Run 2 must use fresh document graph dependencies so the 3 referrers remain unprojected"
    );
    assert_eq!(
      run2["projectedDocumentPayloads"], 1,
      "Run 2 must project only Trigger Doc (proving unprojected referrers hit document_blob_usage + Yjs fallback)"
    );

    // Causal proof: `unreferenced.png` DID promote via `superseded_file_bindings`, while all 3
    // referenced legacy PNGs (`clean`, `dirty`, `missing`) stayed blocked!
    let unref_tombstoned: bool = sqlx::query_scalar("SELECT tombstoned FROM git_sync_file_bindings WHERE id = $1")
      .bind(unref_fb_id)
      .fetch_one(&pool)
      .await
      .expect("check unreferenced legacy binding promoted");
    assert!(
      unref_tombstoned,
      "unreferenced legacy PNG must promote (proving superseded_file_bindings fired in Run 2)"
    );
    for (idx, fb_id) in legacy_fb_ids.iter().enumerate() {
      let tombstoned: bool = sqlx::query_scalar("SELECT tombstoned FROM git_sync_file_bindings WHERE id = $1")
        .bind(*fb_id)
        .fetch_one(&pool)
        .await
        .expect("check legacy binding r2");
      assert!(
        !tombstoned,
        "legacy referenced file binding #{idx} must stay blocked from promotion during incremental sync"
      );
    }
    let doc_bindings = store.get_bindings_by_profile(profile.id).await.expect("doc bindings");
    let promoted_paths: Vec<&str> = doc_bindings
      .iter()
      .filter(|b| b.source_format == GitSyncSourceFormat::BinaryDocument && !b.tombstone)
      .map(|b| b.repo_path.as_str())
      .collect();
    assert_eq!(
      promoted_paths,
      vec!["content/diagrams/unreferenced.png"],
      "ONLY unreferenced.png may promote to BinaryDocument; referenced legacy PNGs must stay blocked"
    );

    // Part B: GitToMyoxus pull-only multi-cycle mixed-case folder convergence with renamed leaf folder.
    let pull_ws = helpers::create_workspace(&pool, admin_id).await;
    let pull_repo = HarnessGitRepo::default();
    let mut pull_profile = create_test_profile(
      &pool,
      &store,
      &app_config,
      pull_ws,
      admin_id,
      &format!("https://example.test/myoxus/pull-only-casing-{pull_ws}.git"),
      None,
    )
    .await;
    sqlx::query("UPDATE git_sync_profiles SET sync_direction = 'GitToMyoxus' WHERE id = $1")
      .bind(pull_profile.id)
      .execute(&pool)
      .await
      .expect("set GitToMyoxus");
    pull_profile.sync_direction = SyncDirection::GitToMyoxus;

    pull_repo.set_remote_file(
      "content/Engineering/Platform/RunBooks/alpha.md",
      b"# Alpha\n\nAlpha runbook.\n",
    );
    pull_repo.set_remote_file(
      "content/Engineering/Platform/RunBooks/beta.md",
      b"# Beta\n\nBeta runbook.\n",
    );

    // Pull cycle 1: initial import creates Engineering -> Platform -> RunBooks.
    let p1_id = create_run(&store, &pull_profile).await;
    let p1 = run_sync_with_git_repo(
      &pool,
      &runner_config,
      &locks,
      &blob_storage,
      &pull_repo,
      pull_profile.id,
      p1_id,
    )
    .await
    .expect("pull cycle 1");
    assert_eq!(p1["status"], "Completed");
    assert_eq!(p1["docsCreated"], 2);
    assert_eq!(p1["conflictsFound"], 0);

    // Pull cycle 2 (unchanged): converges cleanly with 0 updates / 0 conflicts.
    let p2_id = create_run(&store, &pull_profile).await;
    let p2 = run_sync_with_git_repo(
      &pool,
      &runner_config,
      &locks,
      &blob_storage,
      &pull_repo,
      pull_profile.id,
      p2_id,
    )
    .await
    .expect("pull cycle 2 unchanged");
    assert_eq!(p2["docsCreated"], 0);
    assert_eq!(p2["docsUpdated"], 0);
    assert_eq!(p2["conflictsFound"], 0);

    // Rename leaf folder in Git: RunBooks -> PlayBooks while keeping Engineering/Platform.
    let alpha_bytes = pull_repo
      .files
      .lock()
      .expect("files")
      .remove("content/Engineering/Platform/RunBooks/alpha.md")
      .expect("alpha bytes");
    let beta_bytes = pull_repo
      .files
      .lock()
      .expect("files")
      .remove("content/Engineering/Platform/RunBooks/beta.md")
      .expect("beta bytes");
    pull_repo.set_remote_file("content/Engineering/Platform/PlayBooks/alpha.md", &alpha_bytes);
    pull_repo.set_remote_file("content/Engineering/Platform/PlayBooks/beta.md", &beta_bytes);

    let p3_id = create_run(&store, &pull_profile).await;
    let p3 = run_sync_with_git_repo(
      &pool,
      &runner_config,
      &locks,
      &blob_storage,
      &pull_repo,
      pull_profile.id,
      p3_id,
    )
    .await
    .expect("pull cycle 3 leaf folder rename");
    assert_eq!(p3["status"], "Completed");
    assert_eq!(p3["conflictsFound"], 0);

    let organizer = OrganizerService::new(DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))));
    let snap = organizer.snapshot(pull_ws).await.expect("pull organizer snapshot");
    let eng = snap
      .roots
      .iter()
      .find(|n| n.row.is_folder() && n.row.data == "Engineering")
      .expect("Engineering root folder preserved");
    let plat = eng
      .children
      .iter()
      .find(|n| n.row.is_folder() && n.row.data == "Platform")
      .expect("Platform ancestor folder preserved");
    let playbooks = plat
      .children
      .iter()
      .find(|n| n.row.is_folder() && n.row.data == "PlayBooks")
      .expect("PlayBooks renamed leaf folder created");
    assert_eq!(playbooks.children.len(), 2, "both docs moved into PlayBooks");

    // Pull cycle 4 (unchanged after leaf rename): strictly 0 updates / 0 conflicts.
    let p4_id = create_run(&store, &pull_profile).await;
    let p4 = run_sync_with_git_repo(
      &pool,
      &runner_config,
      &locks,
      &blob_storage,
      &pull_repo,
      pull_profile.id,
      p4_id,
    )
    .await
    .expect("pull cycle 4 steady state");
    assert_eq!(p4["docsCreated"], 0);
    assert_eq!(p4["docsUpdated"], 0);
    assert_eq!(p4["docsDeleted"], 0);
    assert_eq!(p4["conflictsFound"], 0);
  })
  .catch_unwind()
  .await;

  cleanup_git_sync_policy(&pool).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}

#[tokio::test]
async fn runner_non_utf8_md_quarantine_root_path_dot_rejection_and_symlink_redaction() {
  use futures_util::FutureExt;
  use myoxus_domain::git_sync::GitSyncFileDiagnosticKind;

  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let (app, pool, auth_store, state) = helpers::setup_app_with_state().await;
  cleanup_git_sync_policy(&pool).await;
  upsert_app_config(&pool, "git_sync.enabled", json!(true)).await;
  let (admin_id, session_id) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, admin_id).await;

  let outcome = std::panic::AssertUnwindSafe(async {
    let app_config = AppConfig::load().expect("load app config");
    let store = SqlxGitSyncStore::new(pool.clone());
    let repo_dir = TempDir::new().expect("repo tempdir");
    let repo = HarnessGitRepo::default();
    let blob_storage = MemoryBlobStorage::default();
    let locks = locking::new_locks();
    let profile = create_test_profile(
      &pool,
      &store,
      &app_config,
      workspace_id,
      admin_id,
      &format!("https://example.test/myoxus/utf8-quarantine-{workspace_id}.git"),
      None,
    )
    .await;
    let runner_config = RunnerConfig {
      overview_service: state.workspace_overview_service(),
      repo_base_dir: repo_dir.path().join("repos"),
      crypto_key: app_config.crypto.private_key.clone(),
      min_free_disk_mb: 0,
      max_mirror_storage_mb: 0,
      mime_allowlist_admin: app_config.git_sync.mime_allowlist_admin.clone(),
      mime_blocklist_admin: app_config.git_sync.mime_blocklist_admin.clone(),
      mime_validation_mode: "strict".to_string(),
      ..RunnerConfig::default()
    };

    // Part A: Non-UTF-8 `.md` file quarantines per file while sibling `.md` still syncs cleanly.
    repo.set_remote_file("content/corrupt.md", b"\xff\xfe\x00not-utf8-markdown");
    repo.set_remote_file("content/healthy.md", b"# Healthy\n\nValid UTF-8 sibling.\n");

    let run_id = create_run(&store, &profile).await;
    let run_result = Box::pin(run_sync_with_git_repo(
      &pool,
      &runner_config,
      &locks,
      &blob_storage,
      &repo,
      profile.id,
      run_id,
    ))
    .await
    .expect("non-UTF-8 .md must quarantine per file without aborting run");
    assert_eq!(run_result["status"], "Completed");
    assert_eq!(run_result["docsCreated"], 1, "healthy.md must sync cleanly");

    let stored_run = store.get_run(run_id).await.expect("stored run");
    assert!(
      stored_run.files_denied >= 1,
      "quarantined non-UTF-8 .md must increment files_denied"
    );
    let bad_diag = stored_run
      .file_diagnostics
      .iter()
      .find(|d| d.repo_path == "content/corrupt.md" && d.kind == GitSyncFileDiagnosticKind::ConversionFailed)
      .expect("ConversionFailed diagnostic for non-UTF-8 .md");
    let repo_dir_str = repo_dir.path().display().to_string();
    assert!(
      !bad_diag.message.contains(&repo_dir_str),
      "diagnostic must never leak host filesystem paths: {}",
      bad_diag.message
    );
    let bindings = store.get_bindings_by_profile(profile.id).await.expect("bindings");
    assert!(bindings.iter().any(|b| b.repo_path == "content/healthy.md" && !b.tombstone));
    assert!(!bindings.iter().any(|b| b.repo_path == "content/corrupt.md"));

    // Part B: root_path "." and "./content" are rejected by GraphQL mutation (which routes through
    // both normalize_root_path and GitSyncLifecycleService::validate_root_path).
    for invalid_root in [".", "./content"] {
      let resp = Box::pin(helpers::gql(
        &app,
        session_id,
        json!({
          "query": "mutation($workspaceId: String!, $input: GitSyncProfileInput!) { createGitSyncProfile(workspaceId: $workspaceId, input: $input) { id } }",
          "variables": {
            "workspaceId": workspace_id.to_string(),
            "input": {
              "repoUrl": "https://example.test/myoxus/dot-root.git",
              "branch": "main",
              "rootPath": invalid_root,
              "syncDirection": "Bidirectional",
              "triggerMode": "Manual",
              "authMethod": "HttpsToken",
              "token": "test-token"
            }
          }
        }),
      ))
      .await;
      let err_msg = resp["errors"][0]["message"].as_str().unwrap_or("");
      assert!(
        err_msg.contains("rootPath must not contain empty, '.', or '..' path segments"),
        "GraphQL createGitSyncProfile must reject rootPath `{invalid_root}` via normalize_root_path, got: {resp}"
      );
    }

    // Part C: repo::check_for_symlinks rejects both subtree symlinks and intermediate root_path symlinks
    // without leaking any host filesystem path.
    #[cfg(unix)]
    {
      let outside = TempDir::new().expect("outside tempdir");
      let secret_file = outside.path().join("secret.md");
      std::fs::write(&secret_file, "# Secret").expect("write secret");
      let outside_str = outside.path().display().to_string();

      // Subtree symlink
      let mirror1 = TempDir::new().expect("mirror1 tempdir");
      let mirror1_str = mirror1.path().display().to_string();
      std::fs::create_dir_all(mirror1.path().join("content/sub")).expect("mkdir sub");
      std::os::unix::fs::symlink(&secret_file, mirror1.path().join("content/sub/escape.md"))
        .expect("create subtree symlink");
      let err1 = myoxus_api::git_sync_engine::repo::check_for_symlinks(mirror1.path(), "content/", profile.id)
        .await
        .expect_err("subtree symlink must be rejected")
        .to_string();
      assert!(err1.contains("content/sub/escape.md"), "expected repo-relative path: {err1}");
      assert!(!err1.contains(&mirror1_str), "host mirror path leaked: {err1}");
      assert!(!err1.contains(&outside_str), "host target path leaked: {err1}");

      // Intermediate root_path component symlink
      let mirror2 = TempDir::new().expect("mirror2 tempdir");
      let mirror2_str = mirror2.path().display().to_string();
      std::os::unix::fs::symlink(outside.path(), mirror2.path().join("content"))
        .expect("create intermediate root_path symlink");
      let err2 = myoxus_api::git_sync_engine::repo::check_for_symlinks(mirror2.path(), "content/nested/", profile.id)
        .await
        .expect_err("intermediate root_path symlink must be rejected")
        .to_string();
      assert!(err2.contains("content"), "expected repo-relative component: {err2}");
      assert!(!err2.contains(&mirror2_str), "host mirror path leaked: {err2}");
      assert!(!err2.contains(&outside_str), "host target path leaked: {err2}");
    }
  })
  .catch_unwind()
  .await;

  cleanup_git_sync_policy(&pool).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}
