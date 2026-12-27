// SPDX-License-Identifier: AGPL-3.0-or-later
//! Git Sync file pipeline integration tests.
//!
//! Tests the file-level sync pipeline: MIME policy enforcement via API,
//! file binding CRUD, file baseline CRUD, version link creation, and
//! file conflict persistence. Requires TEST_DATABASE_URL.

use crate::helpers;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::body::Body;
use axum::http::Request;
use bytes::Bytes;
use http_body_util::BodyExt;
use myoxus_api::git_sync_engine::conflicts::{ConflictResolutionContext, resolve_file_conflict_with_prepared_git_repo};
use myoxus_api::git_sync_engine::executor::{cleanup_file_promotions, execute_file_myoxus_actions_durable};
use myoxus_application::git_sync::backend::{
  ChangedFile, GitAuth, GitError, GitPushReceipt, GitRemoteRefStatus, GitRepositoryPort,
};
use myoxus_application::git_sync::file_reconcile::{FileReconcileAction, blob_key_for_content, blob_key_for_repo_path};
use myoxus_application::ports::{
  BlobReadResponse, BlobStoragePort, BlobWriteRequest, MultipartCompleteRequest, MultipartCreateRequest,
  MultipartCreateResponse, MultipartPartUrlRequest, MultipartPartUrlResponse, PortError, PortResult,
};
use myoxus_domain::git_sync::{
  AuthMethod, ConflictResolution, GitSyncFileConflict, GitSyncProfile, SyncDirection, TriggerMode,
};
use myoxus_infrastructure::git_sync::SqlxGitSyncStore;
use serde_json::json;
use sqlx::Row;
use tower::ServiceExt;
use uuid::Uuid;

#[derive(Default)]
struct FileConflictGitRepo {
  files: HashMap<String, Vec<u8>>,
}

#[async_trait]
impl GitRepositoryPort for FileConflictGitRepo {
  async fn probe_remote(
    &self,
    _url: &str,
    branch: Option<&str>,
    _auth: &GitAuth,
  ) -> Result<myoxus_application::git_sync::GitRemoteProbe, GitError> {
    Ok(myoxus_application::git_sync::GitRemoteProbe {
      branch: branch.map(str::to_string),
      observed_remote_oid: branch.map(|_| "abcdef".repeat(7)[..40].to_string()),
    })
  }

  async fn clone_repo(&self, _url: &str, _path: &Path, _branch: &str, _auth: &GitAuth) -> Result<(), GitError> {
    Ok(())
  }

  async fn open_repo(&self, _path: &Path) -> Result<(), GitError> {
    Ok(())
  }

  async fn fetch(&self, _auth: &GitAuth) -> Result<(), GitError> {
    Ok(())
  }

  async fn checkout_branch(&self, _branch: &str) -> Result<(), GitError> {
    Ok(())
  }

  async fn reset_to_remote(&self, _branch: &str) -> Result<String, GitError> {
    self.head_oid().await
  }

  async fn head_oid(&self) -> Result<String, GitError> {
    Ok("abcdef".repeat(7)[..40].to_string())
  }

  async fn remote_branch_oid(&self, _branch: &str, _auth: &GitAuth) -> Result<String, GitError> {
    self.head_oid().await
  }

  async fn changed_files(&self, _from: Option<&str>, _to: Option<&str>) -> Result<Vec<ChangedFile>, GitError> {
    Ok(Vec::new())
  }

  async fn read_file(&self, path: &str) -> Result<Vec<u8>, GitError> {
    self
      .files
      .get(path)
      .cloned()
      .ok_or_else(|| GitError::NotFound(path.to_string()))
  }

  async fn write_file(&self, _path: &str, _content: &[u8]) -> Result<(), GitError> {
    Ok(())
  }

  async fn delete_file(&self, _path: &str) -> Result<(), GitError> {
    Ok(())
  }

  async fn rename_file(&self, _from: &str, _to: &str) -> Result<(), GitError> {
    Ok(())
  }

  async fn commit(&self, _message: &str, _author_name: &str, _author_email: &str) -> Result<String, GitError> {
    Ok("abcdef".repeat(7)[..40].to_string())
  }

  async fn push(&self, branch: &str, intended_oid: &str, _auth: &GitAuth) -> Result<GitPushReceipt, GitError> {
    Ok(GitPushReceipt {
      branch: branch.to_string(),
      local_commit_oid: intended_oid.to_string(),
      remote_ref_status: GitRemoteRefStatus::Updated,
      observed_remote_oid: intended_oid.to_string(),
    })
  }
}

#[derive(Clone, Default)]
struct FileConflictBlobStorage {
  blobs: Arc<Mutex<HashMap<String, Bytes>>>,
}

impl FileConflictBlobStorage {
  fn get(&self, key: &str) -> Option<Bytes> {
    self.blobs.lock().expect("blob lock").get(key).cloned()
  }
}

#[async_trait]
impl BlobStoragePort for FileConflictBlobStorage {
  async fn write_blob(&self, req: BlobWriteRequest) -> PortResult<()> {
    self.blobs.lock().expect("blob lock").insert(req.key, req.body);
    Ok(())
  }

  async fn read_blob(&self, key: &str) -> PortResult<BlobReadResponse> {
    let data = self.get(key).ok_or_else(|| PortError::NotFound(key.to_string()))?;
    Ok(BlobReadResponse {
      key: key.to_string(),
      content_type: Some("application/octet-stream".to_string()),
      content_length: data.len() as u64,
      data,
      last_modified: None,
    })
  }

  async fn delete_blob(&self, key: &str) -> PortResult<()> {
    self.blobs.lock().expect("blob lock").remove(key);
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

#[tokio::test]
async fn pulled_file_objects_are_staged_and_rollback_only_removes_new_objects() {
  let (_, pool, auth_store) = helpers::setup_app().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let (workspace_id, profile_id) = seed_profile(&pool, admin_id).await;
  let store = SqlxGitSyncStore::new(pool.clone());
  let storage = FileConflictBlobStorage::default();
  let repo = FileConflictGitRepo::default();
  let bytes = b"content-addressed git asset".to_vec();
  let content_hash = myoxus_application::markdown::content_hash(std::str::from_utf8(&bytes).expect("fixture is UTF-8"));
  let final_key = format!("{workspace_id}/{}", blob_key_for_content(profile_id, &content_hash));
  let action = FileReconcileAction::PullToMyoxus {
    repo_path: "assets/logo.bin".to_string(),
    content_hash,
    bytes: bytes.clone(),
    mime_type: "application/octet-stream".to_string(),
  };

  let first_run_id = seed_running_run(&pool, profile_id).await;
  let first = execute_file_myoxus_actions_durable(
    std::slice::from_ref(&action),
    &repo,
    &storage,
    workspace_id,
    profile_id,
    &store,
    first_run_id,
  )
  .await;
  assert!(
    first.errors.is_empty(),
    "first pull must stage and promote: {:?}",
    first.errors
  );
  assert_eq!(first.pulled.len(), 1);
  assert!(first.pulled[0].newly_promoted);
  assert_eq!(storage.get(&final_key).as_deref(), Some(bytes.as_slice()));
  let first_stage = first.pulled[0]
    .stage_key
    .as_deref()
    .expect("durable execution must retain a stage until DB outcome");
  assert!(
    storage.get(first_stage).is_some(),
    "durable execution must retain its recoverable stage"
  );
  let ledger: (Option<bool>, bool) = sqlx::query_as(
    "SELECT newly_promoted, db_committed
     FROM git_sync_blob_promotions WHERE run_id = $1",
  )
  .bind(first_run_id)
  .fetch_one(&pool)
  .await
  .expect("durable promotion ledger");
  assert_eq!(ledger, (Some(true), false));

  cleanup_file_promotions(&store, &storage, &first.pulled, false)
    .await
    .expect("rollback cleanup");
  assert!(
    storage.get(&final_key).is_none(),
    "rollback must remove the uncommitted object"
  );
  assert!(storage.get(first_stage).is_none(), "rollback must remove the stage");
  let first_ledger_exists: bool =
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM git_sync_blob_promotions WHERE run_id = $1)")
      .bind(first_run_id)
      .fetch_one(&pool)
      .await
      .expect("ledger rollback check");
  assert!(!first_ledger_exists);

  storage
    .write_blob(BlobWriteRequest {
      key: final_key.clone(),
      content_type: Some("application/octet-stream".to_string()),
      body: Bytes::copy_from_slice(&bytes),
    })
    .await
    .expect("seed committed object");
  let second = execute_file_myoxus_actions_durable(
    std::slice::from_ref(&action),
    &repo,
    &storage,
    workspace_id,
    profile_id,
    &store,
    first_run_id,
  )
  .await;
  assert!(second.errors.is_empty());
  assert!(!second.pulled[0].newly_promoted);
  cleanup_file_promotions(&store, &storage, &second.pulled, false)
    .await
    .expect("rollback cleanup must ignore existing object");
  assert_eq!(
    storage.get(&final_key).as_deref(),
    Some(bytes.as_slice()),
    "rollback must preserve an object that existed before this run"
  );

  // A normal upload can acquire a newly promoted object after the failed SQL
  // attempt releases its locks. Compensation must recheck current normal
  // metadata rather than trusting the attempt's earlier ownership receipt.
  storage
    .delete_blob(&final_key)
    .await
    .expect("remove this fixture's retained object");
  let concurrent = execute_file_myoxus_actions_durable(
    &[action],
    &repo,
    &storage,
    workspace_id,
    profile_id,
    &store,
    first_run_id,
  )
  .await;
  assert!(concurrent.errors.is_empty());
  assert!(concurrent.pulled[0].newly_promoted);
  let blob_key = concurrent.pulled[0].blob_key.clone();
  let blobs = myoxus_application::ports::blob_service::BlobService::new(
    Arc::new(myoxus_infrastructure::blob::SqlxBlobStore::new(pool.clone())),
    Arc::new(storage.clone()),
    "fixture-key".into(),
  );
  blobs
    .upload_single_part_blob(
      workspace_id,
      &blob_key,
      Bytes::copy_from_slice(&bytes),
      "application/octet-stream",
      Some("application/octet-stream".into()),
      None,
    )
    .await
    .expect("concurrent normal upload takes ownership");
  cleanup_file_promotions(&store, &storage, &concurrent.pulled, false)
    .await
    .expect("reference-aware rollback cleanup");
  assert_eq!(
    blobs
      .get_blob(workspace_id, &blob_key)
      .await
      .expect("normal owner remains readable")
      .data
      .as_ref(),
    bytes.as_slice()
  );
  assert!(storage.get(concurrent.pulled[0].stage_key.as_ref().unwrap()).is_none());
  sqlx::query("DELETE FROM blobs WHERE workspace_id=$1")
    .bind(workspace_id)
    .execute(&pool)
    .await
    .expect("cleanup fixture's normal blob metadata");
  sqlx::query("DELETE FROM workspace_storage_stats WHERE workspace_id=$1")
    .bind(workspace_id)
    .execute(&pool)
    .await
    .expect("cleanup fixture's normal accounting");

  cleanup(&pool, workspace_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
}

async fn seed_running_run(pool: &sqlx::PgPool, profile_id: Uuid) -> Uuid {
  let run_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO git_sync_runs
       (id, profile_id, direction, trigger_source, status, started_at, job_id)
     VALUES ($1, $2, 'GitToMyoxus', 'Manual', 'Running', now(), $3)",
  )
  .bind(run_id)
  .bind(profile_id)
  .bind(format!("git-sync-{run_id}"))
  .execute(pool)
  .await
  .expect("running Git-Sync run");
  run_id
}

/// Helper: create a workspace + git sync profile directly in DB.
async fn seed_profile(pool: &sqlx::PgPool, admin_id: Uuid) -> (Uuid, Uuid) {
  let ws_id = Uuid::new_v4();
  sqlx::query("INSERT INTO workspaces (id, owner_user_id, name, public) VALUES ($1, $2, 'FilePipelineTest', false)")
    .bind(ws_id)
    .bind(admin_id)
    .execute(pool)
    .await
    .expect("create workspace");
  sqlx::query(
    "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at)
     VALUES ($1, $2, 'Owner', 'Accepted', now())
     ON CONFLICT (workspace_id, user_id) DO NOTHING",
  )
  .bind(ws_id)
  .bind(admin_id)
  .execute(pool)
  .await
  .expect("create workspace membership");

  let profile_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO git_sync_profiles (id, workspace_id, owner_id, repo_url, branch, root_path, sync_direction, trigger_mode, auth_method, enabled)
     VALUES ($1, $2, $3, 'https://example.com/repo.git', 'main', 'content/', 'Bidirectional', 'Manual', 'HttpsToken', true)",
  )
  .bind(profile_id)
  .bind(ws_id)
  .bind(admin_id)
  .execute(pool)
  .await
  .expect("create profile");

  (ws_id, profile_id)
}

/// Helper: create a sync run for a profile (needed for version links and file conflicts).
async fn seed_run(pool: &sqlx::PgPool, profile_id: Uuid) -> Uuid {
  let run_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO git_sync_runs (id, profile_id, direction, status)
     VALUES ($1, $2, 'Bidirectional', 'Pending')",
  )
  .bind(run_id)
  .bind(profile_id)
  .execute(pool)
  .await
  .expect("create run");
  run_id
}

/// Helper: cleanup test data.
async fn cleanup(pool: &sqlx::PgPool, ws_id: Uuid, _admin_id: Uuid) {
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(ws_id)
    .execute(pool)
    .await
    .expect("cleanup owned Git fixture workspace");
}

// ─── Helper: build multipart form body for ZIP upload ────────────────────

fn build_zip_upload_body(ws_id: Uuid, boundary: &str) -> Vec<u8> {
  let zip_bytes: Vec<u8> = vec![0x50, 0x4B, 0x03, 0x04, 0x00, 0x00, 0x00, 0x00];
  let operations = json!({
    "query": "mutation SetBlob($workspaceId: String!, $blob: Upload!) { setBlob(workspaceId: $workspaceId, blob: $blob) }",
    "variables": { "workspaceId": ws_id.to_string(), "blob": null }
  }).to_string();
  let map = json!({ "0": ["variables.blob"] }).to_string();

  let mut body = Vec::new();
  body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
  body.extend_from_slice(b"Content-Disposition: form-data; name=\"operations\"\r\n\r\n");
  body.extend_from_slice(operations.as_bytes());
  body.extend_from_slice(b"\r\n");
  body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
  body.extend_from_slice(b"Content-Disposition: form-data; name=\"map\"\r\n\r\n");
  body.extend_from_slice(map.as_bytes());
  body.extend_from_slice(b"\r\n");
  body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
  body.extend_from_slice(b"Content-Disposition: form-data; name=\"0\"; filename=\"test.zip\"\r\n");
  body.extend_from_slice(b"Content-Type: application/zip\r\n\r\n");
  body.extend_from_slice(&zip_bytes);
  body.extend_from_slice(b"\r\n");
  body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
  body
}

/// Helper: set MIME policy config in app_configs (cleanup + insert).
async fn set_mime_config(pool: &sqlx::PgPool, mode: &str) {
  sqlx::query("DELETE FROM app_configs WHERE id LIKE 'git_sync.mime%'")
    .execute(pool)
    .await
    .ok();
  sqlx::query("INSERT INTO app_configs (id, value) VALUES ('git_sync.mime_blocklist_admin', $1)")
    .bind(serde_json::json!(["application/zip"]))
    .execute(pool)
    .await
    .expect("set blocklist config");
  sqlx::query("INSERT INTO app_configs (id, value) VALUES ('git_sync.mime_validation_mode', $1)")
    .bind(serde_json::json!(mode))
    .execute(pool)
    .await
    .expect("set mode config");
}

async fn upload_zip(app: &axum::Router, ws_id: Uuid, session_id: Uuid) -> serde_json::Value {
  let boundary = "X-BOUNDARY-MIME-TEST";
  let body = build_zip_upload_body(ws_id, boundary);
  let resp = app
    .clone()
    .oneshot(
      axum::http::Request::builder()
        .method("POST")
        .uri("/graphql")
        .header("content-type", format!("multipart/form-data; boundary={boundary}"))
        .header("cookie", format!("affine_session={session_id}"))
        .body(axum::body::Body::from(body))
        .expect("request"),
    )
    .await
    .expect("response");
  let resp_bytes = http_body_util::BodyExt::collect(resp.into_body())
    .await
    .expect("body")
    .to_bytes();
  serde_json::from_slice(&resp_bytes).expect("json")
}

// ─── Tests 1+2: MIME policy strict rejects, warn allows (sequential) ────
//
// These two scenarios share global `app_configs` rows and must not run in
// parallel with each other. Combined into one test function to avoid races.

#[tokio::test]
async fn mime_policy_strict_rejects_and_warn_allows_zip_upload() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let pool = helpers::setup_pool().await;
  set_mime_config(&pool, "strict").await;
  let (mut app, pool, auth_store) = helpers::setup_app_with_pool(pool).await;
  let (admin_id, session_id) = helpers::seed_admin(&pool, &auth_store).await;
  let ws_id = helpers::create_workspace(&pool, admin_id).await;

  // ── Phase 1: strict mode blocks ZIP ──
  let result = upload_zip(&app, ws_id, session_id).await;
  assert!(
    result.get("errors").is_some(),
    "ZIP upload must be rejected in strict mode, got: {result}"
  );
  let error_msg = result["errors"][0]["message"].as_str().unwrap_or("");
  assert!(
    error_msg.contains("blocklisted") || error_msg.contains("MIME"),
    "error must mention MIME policy, got: {error_msg}"
  );

  // ── Phase 2: warn mode allows ZIP ──
  set_mime_config(&pool, "warn").await;
  let (warn_app, _, _) = helpers::setup_app_with_pool(pool.clone()).await;
  app = warn_app;

  let result = upload_zip(&app, ws_id, session_id).await;
  assert!(
    result.get("errors").is_none(),
    "ZIP upload must succeed in warn mode, got: {result}"
  );
  assert!(
    result["data"]["setBlob"].is_string(),
    "setBlob must return the blob key, got: {result}"
  );

  // Cleanup
  sqlx::query("DELETE FROM app_configs WHERE id LIKE 'git_sync.mime%'")
    .execute(&pool)
    .await
    .ok();
  cleanup(&pool, ws_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
}

// ─── Test 3: File binding CRUD ──────────────────────────────────────────

#[tokio::test]
async fn file_binding_crud_insert_read_tombstone() {
  let (_, pool, auth_store) = helpers::setup_app().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let (ws_id, profile_id) = seed_profile(&pool, admin_id).await;

  let binding_id = Uuid::new_v4();
  let repo_path = "assets/image.png";

  // Insert a file binding
  sqlx::query(
    "INSERT INTO git_sync_file_bindings (id, profile_id, workspace_id, blob_key, repo_path, content_hash, mime_type, file_size)
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
  )
  .bind(binding_id)
  .bind(profile_id)
  .bind(ws_id)
  .bind("blob-key-abc123")
  .bind(repo_path)
  .bind("sha256:deadbeef")
  .bind("image/png")
  .bind(4096_i64)
  .execute(&pool)
  .await
  .expect("insert file binding");

  // Read back via non-tombstoned query (same pattern as store method)
  let rows: Vec<sqlx::postgres::PgRow> = sqlx::query(
    "SELECT id, blob_key, repo_path, content_hash, mime_type, file_size, tombstoned
     FROM git_sync_file_bindings WHERE profile_id = $1 AND tombstoned = false",
  )
  .bind(profile_id)
  .fetch_all(&pool)
  .await
  .expect("read file bindings");

  assert_eq!(rows.len(), 1, "exactly one active file binding must exist");
  assert_eq!(rows[0].get::<String, _>("blob_key"), "blob-key-abc123");
  assert_eq!(rows[0].get::<String, _>("repo_path"), repo_path);
  assert_eq!(rows[0].get::<String, _>("content_hash"), "sha256:deadbeef");
  assert_eq!(rows[0].get::<String, _>("mime_type"), "image/png");
  assert_eq!(rows[0].get::<i64, _>("file_size"), 4096);

  // Tombstone the binding
  let affected = sqlx::query(
    "UPDATE git_sync_file_bindings SET tombstoned = true, updated_at = now()
     WHERE profile_id = $1 AND repo_path = $2 AND tombstoned = false",
  )
  .bind(profile_id)
  .bind(repo_path)
  .execute(&pool)
  .await
  .expect("tombstone file binding")
  .rows_affected();
  assert_eq!(affected, 1, "tombstone must affect exactly one row");

  // Verify it no longer appears in non-tombstoned query
  let after: i64 = sqlx::query_scalar(
    "SELECT COUNT(*)::bigint FROM git_sync_file_bindings WHERE profile_id = $1 AND tombstoned = false",
  )
  .bind(profile_id)
  .fetch_one(&pool)
  .await
  .expect("fetch git sync row");
  assert_eq!(after, 0, "tombstoned binding must not appear in active query");

  // Verify the row still physically exists
  let total: i64 = sqlx::query_scalar("SELECT COUNT(*)::bigint FROM git_sync_file_bindings WHERE id = $1")
    .bind(binding_id)
    .fetch_one(&pool)
    .await
    .expect("fetch git sync row");
  assert_eq!(total, 1, "tombstoned row must still exist in DB");

  cleanup(&pool, ws_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
}

// ─── Test 4: File baseline CRUD ─────────────────────────────────────────

#[tokio::test]
async fn file_baseline_crud_insert_upsert_delete() {
  let (_, pool, auth_store) = helpers::setup_app().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let (ws_id, profile_id) = seed_profile(&pool, admin_id).await;

  let baseline_id = Uuid::new_v4();
  let blob_key = "blob-key-baseline-test";
  let repo_path = "assets/baseline-test.png";

  // Insert a per-path file baseline
  sqlx::query(
    "INSERT INTO git_sync_file_baselines (id, profile_id, blob_key, repo_path, content_hash, commit_oid)
     VALUES ($1, $2, $3, $4, $5, $6)",
  )
  .bind(baseline_id)
  .bind(profile_id)
  .bind(blob_key)
  .bind(repo_path)
  .bind("sha256:initial")
  .bind("abc123def")
  .execute(&pool)
  .await
  .expect("insert file baseline");

  // Read back
  let rows: Vec<sqlx::postgres::PgRow> = sqlx::query(
    "SELECT id, blob_key, repo_path, content_hash, commit_oid FROM git_sync_file_baselines WHERE profile_id = $1",
  )
  .bind(profile_id)
  .fetch_all(&pool)
  .await
  .expect("read file baselines");

  assert_eq!(rows.len(), 1, "exactly one file baseline must exist");
  assert_eq!(rows[0].get::<String, _>("repo_path"), repo_path);
  assert_eq!(rows[0].get::<String, _>("content_hash"), "sha256:initial");
  assert_eq!(
    rows[0].get::<Option<String>, _>("commit_oid"),
    Some("abc123def".to_string())
  );

  // Upsert with a new content_hash and blob_key (ON CONFLICT profile_id, repo_path)
  sqlx::query(
    "INSERT INTO git_sync_file_baselines (id, profile_id, blob_key, repo_path, content_hash, commit_oid)
     VALUES ($1, $2, $3, $4, $5, $6)
     ON CONFLICT (profile_id, repo_path) DO UPDATE SET
       blob_key = EXCLUDED.blob_key,
       content_hash = EXCLUDED.content_hash,
       commit_oid = EXCLUDED.commit_oid,
       synced_at = now()",
  )
  .bind(Uuid::new_v4()) // new id (ignored on conflict)
  .bind(profile_id)
  .bind("blob-key-baseline-updated")
  .bind(repo_path)
  .bind("sha256:updated")
  .bind("def456ghi")
  .execute(&pool)
  .await
  .expect("upsert file baseline");

  // Verify the hash and blob_key are updated in place for repo_path
  let (updated_blob_key, updated_hash): (String, String) = sqlx::query_as(
    "SELECT blob_key, content_hash FROM git_sync_file_baselines WHERE profile_id = $1 AND repo_path = $2",
  )
  .bind(profile_id)
  .bind(repo_path)
  .fetch_one(&pool)
  .await
  .expect("read updated baseline");
  assert_eq!(updated_blob_key, "blob-key-baseline-updated");
  assert_eq!(
    updated_hash, "sha256:updated",
    "content_hash must be updated after upsert"
  );

  // Delete it by (profile_id, repo_path)
  let deleted = sqlx::query("DELETE FROM git_sync_file_baselines WHERE profile_id = $1 AND repo_path = $2")
    .bind(profile_id)
    .bind(repo_path)
    .execute(&pool)
    .await
    .expect("delete file baseline")
    .rows_affected();
  assert_eq!(deleted, 1, "delete must affect exactly one row");

  // Verify it's gone
  let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*)::bigint FROM git_sync_file_baselines WHERE profile_id = $1")
    .bind(profile_id)
    .fetch_one(&pool)
    .await
    .expect("fetch git sync row");
  assert_eq!(remaining, 0, "deleted baseline must be gone");

  cleanup(&pool, ws_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
}

// ─── Test 5: Version link creation and query ────────────────────────────

#[tokio::test]
async fn version_link_insert_and_query_by_run() {
  let (_, pool, auth_store) = helpers::setup_app().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let (ws_id, profile_id) = seed_profile(&pool, admin_id).await;
  let run_id = seed_run(&pool, profile_id).await;

  let link_id = Uuid::new_v4();
  let history_id = Uuid::new_v4();

  // Insert a version link
  sqlx::query(
    "INSERT INTO git_sync_version_links
       (id, profile_id, run_id, sync_object_kind, sync_object_id, direction,
        git_commit_oid, myoxus_history_id, repo_path, content_hash)
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
  )
  .bind(link_id)
  .bind(profile_id)
  .bind(run_id)
  .bind("file")
  .bind("blob-key-version-test")
  .bind("push")
  .bind("abc123")
  .bind(history_id)
  .bind("assets/photo.jpg")
  .bind("sha256:linktest")
  .execute(&pool)
  .await
  .expect("insert version link");

  // Query by run
  let rows: Vec<sqlx::postgres::PgRow> = sqlx::query(
    "SELECT id, profile_id, run_id, sync_object_kind, sync_object_id,
            direction, git_commit_oid, myoxus_history_id, repo_path, content_hash
     FROM git_sync_version_links WHERE run_id = $1 ORDER BY created_at ASC",
  )
  .bind(run_id)
  .fetch_all(&pool)
  .await
  .expect("query version links");

  assert_eq!(rows.len(), 1, "exactly one version link must exist for this run");
  assert_eq!(rows[0].get::<Uuid, _>("id"), link_id);
  assert_eq!(rows[0].get::<Uuid, _>("profile_id"), profile_id);
  assert_eq!(rows[0].get::<Uuid, _>("run_id"), run_id);
  assert_eq!(rows[0].get::<String, _>("sync_object_kind"), "file");
  assert_eq!(rows[0].get::<String, _>("sync_object_id"), "blob-key-version-test");
  assert_eq!(rows[0].get::<String, _>("direction"), "push");
  assert_eq!(
    rows[0].get::<Option<String>, _>("git_commit_oid"),
    Some("abc123".to_string())
  );
  assert_eq!(rows[0].get::<Option<Uuid>, _>("myoxus_history_id"), Some(history_id));
  assert_eq!(rows[0].get::<String, _>("repo_path"), "assets/photo.jpg");
  assert_eq!(
    rows[0].get::<Option<String>, _>("content_hash"),
    Some("sha256:linktest".to_string())
  );

  cleanup(&pool, ws_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
}

// ─── Test 6: File conflict persistence ──────────────────────────────────

#[tokio::test]
async fn file_conflict_insert_and_query() {
  let (_, pool, auth_store) = helpers::setup_app().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let (ws_id, profile_id) = seed_profile(&pool, admin_id).await;
  let run_id = seed_run(&pool, profile_id).await;

  let conflict_id = Uuid::new_v4();

  // Insert a file conflict
  sqlx::query(
    "INSERT INTO git_sync_file_conflicts
       (id, profile_id, run_id, repo_path, conflict_type, resolution,
        git_hash, myoxus_hash, baseline_hash)
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
  )
  .bind(conflict_id)
  .bind(profile_id)
  .bind(run_id)
  .bind("assets/logo.png")
  .bind("BothModified")
  .bind("Open")
  .bind("sha256:githash")
  .bind("sha256:myoxushash")
  .bind("sha256:baselinehash")
  .execute(&pool)
  .await
  .expect("insert file conflict");

  // Query it back
  let row = sqlx::query(
    "SELECT id, profile_id, run_id, repo_path, conflict_type, resolution,
            git_hash, myoxus_hash, baseline_hash
     FROM git_sync_file_conflicts WHERE id = $1",
  )
  .bind(conflict_id)
  .fetch_one(&pool)
  .await
  .expect("query file conflict");

  assert_eq!(row.get::<Uuid, _>("id"), conflict_id);
  assert_eq!(row.get::<Uuid, _>("profile_id"), profile_id);
  assert_eq!(row.get::<Uuid, _>("run_id"), run_id);
  assert_eq!(row.get::<String, _>("repo_path"), "assets/logo.png");
  assert_eq!(row.get::<String, _>("conflict_type"), "BothModified");
  assert_eq!(row.get::<String, _>("resolution"), "Open");
  assert_eq!(
    row.get::<Option<String>, _>("git_hash"),
    Some("sha256:githash".to_string())
  );
  assert_eq!(
    row.get::<Option<String>, _>("myoxus_hash"),
    Some("sha256:myoxushash".to_string())
  );
  assert_eq!(
    row.get::<Option<String>, _>("baseline_hash"),
    Some("sha256:baselinehash".to_string())
  );

  // Verify cascade: deleting the profile should cascade to file conflicts
  sqlx::query("DELETE FROM git_sync_profiles WHERE id = $1")
    .bind(profile_id)
    .execute(&pool)
    .await
    .expect("delete profile");

  let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*)::bigint FROM git_sync_file_conflicts WHERE id = $1")
    .bind(conflict_id)
    .fetch_one(&pool)
    .await
    .expect("fetch git sync row");
  assert_eq!(remaining, 0, "file conflict must be cascaded when profile is deleted");

  cleanup(&pool, ws_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn graphql_file_conflicts_bindings_and_status_include_file_pipeline_state() {
  let (app, pool, auth_store) = helpers::setup_app().await;
  let (admin_id, session_id) = helpers::seed_admin(&pool, &auth_store).await;
  let (ws_id, profile_id) = seed_profile(&pool, admin_id).await;
  let run_id = seed_run(&pool, profile_id).await;
  let binding_id = Uuid::new_v4();
  let blob_key = "git-sync/test-profile/assets/logo.png";

  sqlx::query(
    "INSERT INTO git_sync_file_bindings
       (id, profile_id, workspace_id, blob_key, repo_path, content_hash, mime_type, file_size)
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
  )
  .bind(binding_id)
  .bind(profile_id)
  .bind(ws_id)
  .bind(blob_key)
  .bind("assets/logo.png")
  .bind("sha256:file")
  .bind("image/png")
  .bind(128_i64)
  .execute(&pool)
  .await
  .expect("insert file binding");

  sqlx::query(
    "INSERT INTO git_sync_file_conflicts
       (id, profile_id, run_id, binding_id, blob_key, repo_path, conflict_type, resolution,
        git_hash, myoxus_hash, baseline_hash)
     VALUES ($1, $2, $3, $4, $5, $6, 'BothModified', 'Open', $7, $8, $9)",
  )
  .bind(Uuid::new_v4())
  .bind(profile_id)
  .bind(run_id)
  .bind(binding_id)
  .bind(blob_key)
  .bind("assets/logo.png")
  .bind("sha256:git")
  .bind("sha256:myoxus")
  .bind("sha256:base")
  .execute(&pool)
  .await
  .expect("insert file conflict");

  let primed_status = helpers::gql(
    &app,
    session_id,
    json!({
      "query": "query($workspaceId: String!) { workspace(id: $workspaceId) { gitSyncStatus { openFileConflicts openConflicts } } }",
      "variables": { "workspaceId": ws_id.to_string() }
    }),
  )
  .await;
  assert!(
    primed_status.get("errors").is_none(),
    "status priming query must succeed: {primed_status}"
  );
  assert_eq!(
    primed_status["data"]["workspace"]["gitSyncStatus"]["openFileConflicts"],
    1
  );

  let resp = helpers::gql(
    &app,
    session_id,
    json!({
      "query": r#"
        query($workspaceId: String!) {
          workspace(id: $workspaceId) {
            gitSyncStatus {
              openConflicts
              totalBindings
              openDocConflicts
              openFileConflicts
              totalDocBindings
              totalFileBindings
            }
            gitSyncFileConflicts {
              runId
              bindingId
              blobKey
              repoPath
              gitHash
              myoxusHash
              baselineHash
            }
            gitSyncFileBindings {
              id
              blobKey
              repoPath
              contentHash
              mimeType
              fileSize
              tombstoned
            }
          }
        }
      "#,
      "variables": { "workspaceId": ws_id.to_string() }
    }),
  )
  .await;
  assert!(resp.get("errors").is_none(), "file git-sync query must succeed: {resp}");
  let status = &resp["data"]["workspace"]["gitSyncStatus"];
  assert_eq!(status["openDocConflicts"], 0);
  assert_eq!(status["openFileConflicts"], 1);
  assert_eq!(status["openConflicts"], 1);
  assert_eq!(status["totalDocBindings"], 0);
  assert_eq!(status["totalFileBindings"], 1);
  assert_eq!(status["totalBindings"], 1);

  let conflicts = resp["data"]["workspace"]["gitSyncFileConflicts"]
    .as_array()
    .expect("file conflicts array");
  assert_eq!(conflicts.len(), 1);
  assert_eq!(
    conflicts[0]["bindingId"].as_str().expect("bindingId"),
    binding_id.to_string()
  );
  assert_eq!(conflicts[0]["blobKey"].as_str(), Some(blob_key));
  assert_eq!(conflicts[0]["repoPath"].as_str(), Some("assets/logo.png"));

  let bindings = resp["data"]["workspace"]["gitSyncFileBindings"]
    .as_array()
    .expect("file bindings array");
  assert_eq!(bindings.len(), 1);
  assert_eq!(bindings[0]["blobKey"].as_str(), Some(blob_key));
  assert_eq!(bindings[0]["mimeType"].as_str(), Some("image/png"));
  assert_eq!(bindings[0]["fileSize"].as_i64(), Some(128));

  cleanup(&pool, ws_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn graphql_resolve_file_conflict_myoxus_wins_updates_baseline_and_status() {
  let (app, pool, auth_store) = helpers::setup_app().await;
  let (admin_id, session_id) = helpers::seed_admin(&pool, &auth_store).await;
  let (ws_id, profile_id) = seed_profile(&pool, admin_id).await;
  let run_id = seed_run(&pool, profile_id).await;
  let binding_id = Uuid::new_v4();
  let conflict_id = Uuid::new_v4();
  let blob_key = blob_key_for_repo_path(profile_id, "assets/myoxus-wins.png");

  sqlx::query(
    "INSERT INTO git_sync_file_bindings
       (id, profile_id, workspace_id, blob_key, repo_path, content_hash, mime_type, file_size)
     VALUES ($1, $2, $3, $4, 'assets/myoxus-wins.png', 'sha256:myoxus', 'image/png', 64)",
  )
  .bind(binding_id)
  .bind(profile_id)
  .bind(ws_id)
  .bind(&blob_key)
  .execute(&pool)
  .await
  .expect("insert file binding");
  sqlx::query(
    "INSERT INTO git_sync_file_conflicts
       (id, profile_id, run_id, binding_id, blob_key, repo_path, conflict_type, resolution,
        git_hash, myoxus_hash, baseline_hash)
     VALUES ($1, $2, $3, $4, $5, 'assets/myoxus-wins.png', 'BothModified', 'Open',
       'sha256:git', 'sha256:myoxus', 'sha256:base')",
  )
  .bind(conflict_id)
  .bind(profile_id)
  .bind(run_id)
  .bind(binding_id)
  .bind(&blob_key)
  .execute(&pool)
  .await
  .expect("insert file conflict");

  let resp = helpers::gql(
    &app,
    session_id,
    json!({
      "query": r#"
        mutation($input: ResolveFileConflictInput!) {
          resolveGitSyncFileConflict(input: $input)
        }
      "#,
      "variables": {
        "input": {
          "conflictId": conflict_id.to_string(),
          "resolution": "MyoxusWins"
        }
      }
    }),
  )
  .await;
  assert!(
    resp.get("errors").is_none(),
    "resolve file conflict must succeed: {resp}"
  );
  assert_eq!(resp["data"]["resolveGitSyncFileConflict"], true);

  let marker: String = sqlx::query_scalar("SELECT resolution FROM git_sync_file_conflicts WHERE id = $1")
    .bind(conflict_id)
    .fetch_one(&pool)
    .await
    .expect("fetch file conflict marker");
  assert_eq!(marker, "MyoxusWins");
  let baseline_hash: String = sqlx::query_scalar(
    "SELECT content_hash FROM git_sync_file_baselines WHERE profile_id = $1 AND repo_path = 'assets/myoxus-wins.png' AND blob_key = $2",
  )
  .bind(profile_id)
  .bind(&blob_key)
  .fetch_one(&pool)
  .await
  .expect("fetch file baseline");
  assert_eq!(
    baseline_hash, "sha256:git",
    "baseline must track current Git state so the next sync pushes Myoxus"
  );

  let status = helpers::gql(
    &app,
    session_id,
    json!({
      "query": "query($workspaceId: String!) { workspace(id: $workspaceId) { gitSyncStatus { openFileConflicts openConflicts } } }",
      "variables": { "workspaceId": ws_id.to_string() }
    }),
  )
  .await;
  assert!(status.get("errors").is_none(), "status query must succeed: {status}");
  assert_eq!(status["data"]["workspace"]["gitSyncStatus"]["openFileConflicts"], 0);
  assert_eq!(status["data"]["workspace"]["gitSyncStatus"]["openConflicts"], 0);

  cleanup(&pool, ws_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn graphql_resolve_file_conflict_rejects_manual_merge_without_mutating_marker() {
  let (app, pool, auth_store) = helpers::setup_app().await;
  let (admin_id, session_id) = helpers::seed_admin(&pool, &auth_store).await;
  let (ws_id, profile_id) = seed_profile(&pool, admin_id).await;
  let run_id = seed_run(&pool, profile_id).await;
  let conflict_id = Uuid::new_v4();

  sqlx::query(
    "INSERT INTO git_sync_file_conflicts
       (id, profile_id, run_id, repo_path, conflict_type, resolution,
        git_hash, myoxus_hash, baseline_hash)
     VALUES ($1, $2, $3, 'assets/manual-merge.png', 'BothModified', 'Open',
       'sha256:git', 'sha256:myoxus', 'sha256:base')",
  )
  .bind(conflict_id)
  .bind(profile_id)
  .bind(run_id)
  .execute(&pool)
  .await
  .expect("insert file conflict");

  let resp = helpers::gql(
    &app,
    session_id,
    json!({
      "query": r#"
        mutation($input: ResolveFileConflictInput!) {
          resolveGitSyncFileConflict(input: $input)
        }
      "#,
      "variables": {
        "input": {
          "conflictId": conflict_id.to_string(),
          "resolution": "ManualMerge"
        }
      }
    }),
  )
  .await;
  assert!(
    resp.get("errors").is_some(),
    "ManualMerge must be rejected for file conflicts: {resp}"
  );

  let marker: String = sqlx::query_scalar("SELECT resolution FROM git_sync_file_conflicts WHERE id = $1")
    .bind(conflict_id)
    .fetch_one(&pool)
    .await
    .expect("fetch file conflict marker");
  assert_eq!(marker, "Open", "rejected file resolution must not mutate marker");

  cleanup(&pool, ws_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
}

#[tokio::test]
async fn file_conflict_git_wins_materializes_git_bytes_into_blob_binding_and_baseline() {
  let (_, pool, auth_store) = helpers::setup_app().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let (ws_id, profile_id) = seed_profile(&pool, admin_id).await;
  use futures_util::FutureExt;
  let outcome = std::panic::AssertUnwindSafe(async {
    let run_id = seed_run(&pool, profile_id).await;
    let binding_id = Uuid::new_v4();
    let conflict_id = Uuid::new_v4();
    let repo_path = "assets/git-wins.png";
    let old_blob_key = blob_key_for_repo_path(profile_id, repo_path);
    let git_bytes = b"\x89PNG\r\n\x1a\nresolved-git-bytes".to_vec();
    let actual_hash = {
      use sha2::{Digest, Sha256};
      hex::encode(Sha256::digest(&git_bytes))
    };
    let expected_blob_key = blob_key_for_content(profile_id, &actual_hash);
    let expected_storage_key = format!("{ws_id}/{expected_blob_key}");

    sqlx::query(
      "INSERT INTO git_sync_file_bindings
       (id, profile_id, workspace_id, blob_key, repo_path, content_hash, mime_type, file_size)
     VALUES ($1, $2, $3, $4, $5, 'sha256:myoxus', 'image/png', 8)",
    )
    .bind(binding_id)
    .bind(profile_id)
    .bind(ws_id)
    .bind(&old_blob_key)
    .bind(repo_path)
    .execute(&pool)
    .await
    .expect("insert file binding");
    sqlx::query(
      "INSERT INTO git_sync_file_baselines
       (id, profile_id, blob_key, repo_path, content_hash, commit_oid, synced_at)
     VALUES ($1, $2, $3, $4, 'sha256:base', '000000', now())",
    )
    .bind(Uuid::new_v4())
    .bind(profile_id)
    .bind(&old_blob_key)
    .bind(repo_path)
    .execute(&pool)
    .await
    .expect("insert old file baseline");
    sqlx::query(
      "INSERT INTO git_sync_file_conflicts
       (id, profile_id, run_id, binding_id, blob_key, repo_path, conflict_type, resolution,
        git_hash, myoxus_hash, baseline_hash)
     VALUES ($1, $2, $3, $4, $5, $6, 'BothModified', 'Open',
       'sha256:stale-git-hash', 'sha256:myoxus', 'sha256:base')",
    )
    .bind(conflict_id)
    .bind(profile_id)
    .bind(run_id)
    .bind(binding_id)
    .bind(&old_blob_key)
    .bind(repo_path)
    .execute(&pool)
    .await
    .expect("insert file conflict");

    let store = SqlxGitSyncStore::new(pool.clone());
    let conflict: GitSyncFileConflict = store.get_file_conflict(conflict_id).await.expect("load file conflict");
    let profile = store.get_profile(profile_id).await.expect("load profile");
    let git_repo = FileConflictGitRepo {
      files: HashMap::from([(repo_path.to_string(), git_bytes.clone())]),
    };
    let blob_storage = Arc::new(FileConflictBlobStorage::default());

    let mut observed = conflict.clone();
    observed.id = Uuid::new_v4();
    sqlx::query("UPDATE git_sync_runs SET status='Failed',finished_at=now() WHERE id=$1")
      .bind(run_id)
      .execute(&pool)
      .await
      .unwrap();
    observed.run_id = seed_run(&pool, profile_id).await;
    store.create_file_conflict(&observed).await.unwrap();
    let repeated = store.get_file_conflicts_by_profile(profile_id, false).await.unwrap();
    assert_eq!(repeated.len(), 1);
    assert_eq!(repeated[0].id, conflict.id);
    assert_eq!(
      repeated[0].run_id, run_id,
      "a later observation does not replace live provenance"
    );
    observed.baseline_hash = None;
    store.create_file_conflict(&observed).await.unwrap();
    let replacement = store
      .get_file_conflicts_by_profile(profile_id, false)
      .await
      .unwrap()
      .pop()
      .unwrap();
    assert_ne!(
      replacement.id, conflict.id,
      "changed null/non-null input is a new decision"
    );
    let resolution_ctx = ConflictResolutionContext {
      store: &store,
      profile: &profile,
      resolved_by: admin_id,
      blob_storage: Some(blob_storage.as_ref()),
      config: None,
      policy: None,
      locks: None,
      lock_redis: None,
    };
    assert!(
      resolve_file_conflict_with_prepared_git_repo(
        &resolution_ctx,
        &conflict,
        ConflictResolution::GitWins,
        Some(&git_repo),
        Some("abcdef"),
      )
      .await
      .is_err()
    );
    assert!(
      blob_storage.get(&expected_storage_key).is_none() && blob_storage.get(&old_blob_key).is_none(),
      "a superseded Open clone must not materialize old Git bytes"
    );
    let conflict = replacement;

    resolve_file_conflict_with_prepared_git_repo(
      &resolution_ctx,
      &conflict,
      ConflictResolution::GitWins,
      Some(&git_repo),
      Some("abcdef"),
    )
    .await
    .expect("resolve file conflict with git bytes");

    assert_eq!(
      blob_storage.get(&expected_storage_key).as_deref(),
      Some(git_bytes.as_slice()),
      "GitWins must promote Git bytes under workspace-scoped content-addressed storage key"
    );
    assert!(
      blob_storage.get(&old_blob_key).is_none() && blob_storage.get(&expected_blob_key).is_none(),
      "GitWins must never write to an unscoped blob key"
    );
    // Verify BlobService readback end-to-end against the registered blobs row.
    let blob_service = myoxus_application::ports::blob_service::BlobService::new(
      Arc::new(myoxus_infrastructure::blob::SqlxBlobStore::new(pool.clone())),
      blob_storage.clone(),
      "test-key".to_string(),
    );
    let downloaded = blob_service
      .get_blob(ws_id, &expected_blob_key)
      .await
      .expect("BlobService must read resolved GitWins blob");
    assert_eq!(downloaded.data.as_ref(), git_bytes.as_slice());

    let blob_row =
      sqlx::query("SELECT mime, size, checksum, deleted_at FROM blobs WHERE workspace_id = $1 AND key = $2")
        .bind(ws_id)
        .bind(&expected_blob_key)
        .fetch_one(&pool)
        .await
        .expect("blobs row must be registered atomically");
    assert_eq!(blob_row.get::<String, _>("mime"), "image/png");
    assert_eq!(blob_row.get::<i64, _>("size"), git_bytes.len() as i64);
    assert_eq!(
      blob_row.get::<Option<String>, _>("checksum").as_deref(),
      Some(actual_hash.as_str())
    );
    assert!(
      blob_row
        .get::<Option<chrono::DateTime<chrono::Utc>>, _>("deleted_at")
        .is_none()
    );

    let row =
      sqlx::query("SELECT blob_key, content_hash, file_size, tombstoned FROM git_sync_file_bindings WHERE id = $1")
        .bind(binding_id)
        .fetch_one(&pool)
        .await
        .expect("fetch updated file binding");
    assert_eq!(row.get::<String, _>("blob_key"), expected_blob_key);
    assert_eq!(row.get::<String, _>("content_hash"), actual_hash);
    assert_eq!(row.get::<i64, _>("file_size"), git_bytes.len() as i64);
    assert!(!row.get::<bool, _>("tombstoned"));
    let (baseline_blob_key, baseline_hash): (String, String) = sqlx::query_as(
      "SELECT blob_key, content_hash FROM git_sync_file_baselines WHERE profile_id = $1 AND repo_path = $2",
    )
    .bind(profile_id)
    .bind(repo_path)
    .fetch_one(&pool)
    .await
    .expect("fetch updated file baseline");
    assert_eq!(baseline_blob_key, expected_blob_key);
    assert_eq!(baseline_hash, actual_hash);
    let remaining_promotions: i64 =
      sqlx::query_scalar("SELECT COUNT(*)::bigint FROM git_sync_blob_promotions WHERE profile_id = $1")
        .bind(profile_id)
        .fetch_one(&pool)
        .await
        .expect("check cleaned conflict promotion ledger");
    assert_eq!(
      remaining_promotions, 0,
      "committed file conflict must clean up its durable promotion ledger row"
    );
    let marker: String = sqlx::query_scalar("SELECT resolution FROM git_sync_file_conflicts WHERE id = $1")
      .bind(conflict.id)
      .fetch_one(&pool)
      .await
      .expect("fetch file conflict marker");
    assert_eq!(marker, "GitWins");
  })
  .catch_unwind()
  .await;
  cleanup(&pool, ws_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}

// ─── Test 7: REST upload blocked by strict MIME policy ──────────────────

#[tokio::test]
async fn mime_policy_rest_upload_blocked_in_strict_mode() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let pool = helpers::setup_pool().await;
  set_mime_config(&pool, "strict").await;
  let (app, pool, auth_store) = helpers::setup_app_with_pool(pool).await;
  let (admin_id, session_id) = helpers::seed_admin(&pool, &auth_store).await;
  let ws_id = helpers::create_workspace(&pool, admin_id).await;

  // Create a blob upload via GraphQL first (this is how the client gets a signed URL)
  let create_resp = helpers::gql(
    &app,
    session_id,
    json!({
      "query": "mutation CreateBlobUpload($workspaceId: String!, $key: String!, $size: Int!, $mime: String!) { createBlobUpload(workspaceId: $workspaceId, key: $key, size: $size, mime: $mime) { method uploadUrl blobKey } }",
      "variables": {
        "workspaceId": ws_id.to_string(),
        "key": "blocked.zip",
        "size": 8,
        "mime": "application/zip"
      }
    }),
  )
  .await;

  // If createBlobUpload already catches the MIME policy, that's also valid
  if create_resp.get("errors").is_some() {
    let msg = create_resp["errors"][0]["message"].as_str().unwrap_or("");
    assert!(
      msg.contains("blocklisted") || msg.contains("MIME") || msg.contains("unsupported"),
      "error must reference MIME policy, got: {msg}"
    );
  } else {
    // Got a signed URL — try the REST upload
    let upload_url = create_resp["data"]["createBlobUpload"]["uploadUrl"]
      .as_str()
      .unwrap_or("");
    if !upload_url.is_empty() {
      let zip_bytes: Vec<u8> = vec![0x50, 0x4B, 0x03, 0x04, 0x00, 0x00, 0x00, 0x00];
      let resp = app
        .clone()
        .oneshot(
          Request::builder()
            .method("PUT")
            .uri(upload_url)
            .header("content-type", "application/zip")
            .body(Body::from(zip_bytes))
            .expect("request"),
        )
        .await
        .expect("response");
      let status = resp.status().as_u16();
      assert_eq!(status, 415, "REST upload of blocked MIME must return 415, got {status}");
    } else {
      // GRAPHQL method — try via setBlob multipart which we know works
      let result = upload_zip(&app, ws_id, session_id).await;
      assert!(
        result.get("errors").is_some(),
        "setBlob must reject ZIP in strict mode, got: {result}"
      );
    }
  }

  // Cleanup
  sqlx::query("DELETE FROM app_configs WHERE id LIKE 'git_sync.mime%'")
    .execute(&pool)
    .await
    .ok();
  cleanup(&pool, ws_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
}

// ─── Test 8: Multipart complete blocked by MIME policy ──────────────────

#[tokio::test]
async fn mime_policy_multipart_complete_blocked_in_strict_mode() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let pool = helpers::setup_pool().await;
  set_mime_config(&pool, "strict").await;
  let (app, pool, auth_store) = helpers::setup_app_with_pool(pool).await;
  let (admin_id, session_id) = helpers::seed_admin(&pool, &auth_store).await;
  let ws_id = helpers::create_workspace(&pool, admin_id).await;

  // Try via setBlob (GraphQL multipart upload) — this is the primary upload path
  let result = upload_zip(&app, ws_id, session_id).await;
  assert!(
    result.get("errors").is_some(),
    "setBlob must reject ZIP in strict mode for multipart path, got: {result}"
  );
  let error_msg = result["errors"][0]["message"].as_str().unwrap_or("");
  assert!(
    error_msg.contains("blocklisted") || error_msg.contains("MIME"),
    "error must mention MIME policy, got: {error_msg}"
  );

  // Cleanup
  sqlx::query("DELETE FROM app_configs WHERE id LIKE 'git_sync.mime%'")
    .execute(&pool)
    .await
    .ok();
  cleanup(&pool, ws_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
}

// ─── Test 9: Default config allows common types ─────────────────────────

#[tokio::test]
async fn mime_policy_default_allows_common_types() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let pool = helpers::setup_pool().await;
  sqlx::query("DELETE FROM app_configs WHERE id LIKE 'git_sync.mime%'")
    .execute(&pool)
    .await
    .ok();
  let (app, pool, auth_store) = helpers::setup_app_with_pool(pool).await;
  let (admin_id, session_id) = helpers::seed_admin(&pool, &auth_store).await;
  let ws_id = helpers::create_workspace(&pool, admin_id).await;

  // Upload a PNG via setBlob (GraphQL multipart)
  let png_header: Vec<u8> = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
  let boundary = "X-BOUNDARY-PNG-TEST";
  let operations = json!({
    "query": "mutation SetBlob($workspaceId: String!, $blob: Upload!) { setBlob(workspaceId: $workspaceId, blob: $blob) }",
    "variables": { "workspaceId": ws_id.to_string(), "blob": null }
  })
  .to_string();
  let map = json!({ "0": ["variables.blob"] }).to_string();

  let mut body = Vec::new();
  body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
  body.extend_from_slice(b"Content-Disposition: form-data; name=\"operations\"\r\n\r\n");
  body.extend_from_slice(operations.as_bytes());
  body.extend_from_slice(b"\r\n");
  body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
  body.extend_from_slice(b"Content-Disposition: form-data; name=\"map\"\r\n\r\n");
  body.extend_from_slice(map.as_bytes());
  body.extend_from_slice(b"\r\n");
  body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
  body.extend_from_slice(b"Content-Disposition: form-data; name=\"0\"; filename=\"test.png\"\r\n");
  body.extend_from_slice(b"Content-Type: image/png\r\n\r\n");
  body.extend_from_slice(&png_header);
  body.extend_from_slice(b"\r\n");
  body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());

  let resp = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/graphql")
        .header("content-type", format!("multipart/form-data; boundary={boundary}"))
        .header("cookie", format!("affine_session={session_id}"))
        .body(Body::from(body))
        .expect("request"),
    )
    .await
    .expect("response");
  let resp_bytes = BodyExt::collect(resp.into_body()).await.expect("body").to_bytes();
  let result: serde_json::Value = serde_json::from_slice(&resp_bytes).expect("json");

  assert!(
    result.get("errors").is_none(),
    "PNG upload must succeed with default config, got: {result}"
  );
  assert!(
    result["data"]["setBlob"].is_string(),
    "setBlob must return a blob key, got: {result}"
  );

  // Cleanup
  cleanup(&pool, ws_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
}

// ─── MIME enforcement regression: createBlobUpload does NOT check MIME ───

/// createBlobUpload is a session-init call (no bytes transferred yet).
/// MIME policy must NOT be enforced here — only at finalization time.
/// Regression test: even with strict mode + blocklisted MIME, the init must succeed.
#[tokio::test]
async fn create_blob_upload_does_not_enforce_mime_policy() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let pool = helpers::setup_pool().await;
  set_mime_config(&pool, "strict").await;
  let (app, pool, auth_store) = helpers::setup_app_with_pool(pool).await;
  let (admin_id, session_id) = helpers::seed_admin(&pool, &auth_store).await;
  let ws_id = helpers::create_workspace(&pool, admin_id).await;

  // createBlobUpload with a blocklisted MIME type → must succeed
  let result = helpers::gql(
    &app,
    session_id,
    json!({
      "query": "mutation CreateBlobUpload($workspaceId: String!, $key: String!, $size: Int!, $mime: String!) { createBlobUpload(workspaceId: $workspaceId, key: $key, size: $size, mime: $mime) { method uploadUrl blobKey } }",
      "variables": {
        "workspaceId": ws_id.to_string(),
        "key": "session-init-test.zip",
        "size": 1024,
        "mime": "application/zip"
      }
    }),
  )
  .await;

  // The init call must NOT reject based on MIME policy
  assert!(
    result.get("errors").is_none(),
    "createBlobUpload must not enforce MIME policy at session init, got: {result}"
  );
  assert!(
    result["data"]["createBlobUpload"]["blobKey"].is_string(),
    "createBlobUpload must return a blob key even for blocklisted MIME, got: {result}"
  );

  // Cleanup
  sqlx::query("DELETE FROM app_configs WHERE id LIKE 'git_sync.mime%'")
    .execute(&pool)
    .await
    .ok();
  cleanup(&pool, ws_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
}

// ─── Test 10 (GSH-06): Real Git2Adapter + bare remote conflict resolution ───

struct RecordingRedisPort {
  inner: Arc<dyn myoxus_application::ports::RedisPort>,
  acquired_keys: Arc<Mutex<Vec<String>>>,
  released_keys: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl myoxus_application::ports::RedisPort for RecordingRedisPort {
  async fn get_string(&self, key: &str) -> PortResult<Option<String>> {
    self.inner.get_string(key).await
  }

  async fn set_string(&self, key: &str, value: &str, ttl_seconds: Option<u64>) -> PortResult<()> {
    self.inner.set_string(key, value, ttl_seconds).await
  }

  async fn delete_key(&self, key: &str) -> PortResult<()> {
    self.inner.delete_key(key).await
  }

  async fn setnx_string(&self, key: &str, value: &str, ttl_seconds: Option<u64>) -> PortResult<bool> {
    let ok = self.inner.setnx_string(key, value, ttl_seconds).await?;
    if ok {
      self.acquired_keys.lock().expect("lock log").push(key.to_string());
    }
    Ok(ok)
  }

  async fn compare_and_set(
    &self,
    key: &str,
    expected_value: Option<&str>,
    value: &str,
    ttl_seconds: u64,
  ) -> PortResult<bool> {
    self
      .inner
      .compare_and_set(key, expected_value, value, ttl_seconds)
      .await
  }

  async fn compare_and_delete(&self, key: &str, expected_value: &str) -> PortResult<bool> {
    let ok = self.inner.compare_and_delete(key, expected_value).await?;
    if ok {
      self.released_keys.lock().expect("release log").push(key.to_string());
    }
    Ok(ok)
  }

  async fn compare_and_refresh(&self, key: &str, expected_value: &str, ttl_seconds: u64) -> PortResult<bool> {
    self.inner.compare_and_refresh(key, expected_value, ttl_seconds).await
  }

  async fn has_key(&self, key: &str) -> PortResult<bool> {
    self.inner.has_key(key).await
  }

  async fn ttl_seconds(&self, key: &str) -> PortResult<Option<u64>> {
    self.inner.ttl_seconds(key).await
  }

  async fn expire_key(&self, key: &str, ttl_seconds: u64) -> PortResult<bool> {
    self.inner.expire_key(key, ttl_seconds).await
  }

  async fn increase(&self, key: &str, count: i64) -> PortResult<i64> {
    self.inner.increase(key, count).await
  }

  async fn decrease(&self, key: &str, count: i64) -> PortResult<i64> {
    self.inner.decrease(key, count).await
  }
}

fn run_git_cmd(dir: &Path, args: &[&str]) -> String {
  let output = std::process::Command::new("git")
    .args(args)
    .current_dir(dir)
    .output()
    .unwrap_or_else(|e| panic!("git {} failed: {e}", args.join(" ")));
  assert!(
    output.status.success(),
    "git {} failed in {}:\n{}",
    args.join(" "),
    dir.display(),
    String::from_utf8_lossy(&output.stderr)
  );
  String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Thin test shim over the real `Git2Adapter` that maps an `https://` profile
/// URL (required by `runner/admission.rs::validate_profile`) to a local
/// `file://` bare Git remote while executing 100% real `libgit2` operations.
struct BareGit2Adapter {
  inner: myoxus_infrastructure::git_sync::Git2Adapter,
  bare_url: String,
  profile_url: String,
}

impl BareGit2Adapter {
  fn new(bare_url: String, profile_url: String) -> Self {
    Self {
      inner: myoxus_infrastructure::git_sync::Git2Adapter::new(),
      bare_url,
      profile_url,
    }
  }
}

#[async_trait]
impl GitRepositoryPort for BareGit2Adapter {
  async fn retain_operation_guard(
    &self,
    guard: Arc<dyn myoxus_application::git_sync::backend::GitOperationGuard>,
  ) -> Result<(), GitError> {
    self.inner.retain_operation_guard(guard).await
  }

  async fn probe_remote(
    &self,
    _url: &str,
    branch: Option<&str>,
    auth: &GitAuth,
  ) -> Result<myoxus_application::git_sync::GitRemoteProbe, GitError> {
    self.inner.probe_remote(&self.bare_url, branch, auth).await
  }

  async fn clone_repo(&self, _url: &str, path: &Path, branch: &str, auth: &GitAuth) -> Result<(), GitError> {
    self.inner.clone_repo(&self.bare_url, path, branch, auth).await
  }

  async fn open_repo(&self, path: &Path) -> Result<(), GitError> {
    self.inner.open_repo(path).await
  }

  async fn repository_identity(
    &self,
  ) -> Result<myoxus_application::git_sync::backend::GitRepositoryIdentity, GitError> {
    let mut id = self.inner.repository_identity().await?;
    id.origin_url = self.profile_url.clone();
    Ok(id)
  }

  async fn fetch(&self, auth: &GitAuth) -> Result<(), GitError> {
    self.inner.fetch(auth).await
  }

  async fn checkout_branch(&self, branch: &str) -> Result<(), GitError> {
    self.inner.checkout_branch(branch).await
  }

  async fn reset_to_remote(&self, branch: &str) -> Result<String, GitError> {
    self.inner.reset_to_remote(branch).await
  }

  async fn head_oid(&self) -> Result<String, GitError> {
    self.inner.head_oid().await
  }

  async fn remote_branch_oid(&self, branch: &str, auth: &GitAuth) -> Result<String, GitError> {
    self.inner.remote_branch_oid(branch, auth).await
  }

  async fn changed_files(&self, from: Option<&str>, to: Option<&str>) -> Result<Vec<ChangedFile>, GitError> {
    self.inner.changed_files(from, to).await
  }

  async fn read_file(&self, path: &str) -> Result<Vec<u8>, GitError> {
    self.inner.read_file(path).await
  }

  async fn read_file_bounded(&self, path: &str, max_bytes: u64) -> Result<Vec<u8>, GitError> {
    self.inner.read_file_bounded(path, max_bytes).await
  }

  async fn write_file(&self, path: &str, content: &[u8]) -> Result<(), GitError> {
    self.inner.write_file(path, content).await
  }

  async fn delete_file(&self, path: &str) -> Result<(), GitError> {
    self.inner.delete_file(path).await
  }

  async fn rename_file(&self, from: &str, to: &str) -> Result<(), GitError> {
    self.inner.rename_file(from, to).await
  }

  async fn commit(&self, message: &str, author_name: &str, author_email: &str) -> Result<String, GitError> {
    self.inner.commit(message, author_name, author_email).await
  }

  async fn push(&self, branch: &str, intended_oid: &str, auth: &GitAuth) -> Result<GitPushReceipt, GitError> {
    self.inner.push(branch, intended_oid, auth).await
  }
}

fn build_minimal_pdf(tag: &str) -> Vec<u8> {
  let stream = format!("BT /F1 12 Tf 100 700 Td ({tag}) Tj ET");
  let objects = vec![
    "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_string(),
    "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_string(),
    "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>\nendobj\n".to_string(),
    format!("4 0 obj\n<< /Length {} >>\nstream\n{stream}\nendstream\nendobj\n", stream.len()),
    "5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_string(),
  ];
  let mut out = b"%PDF-1.4\n".to_vec();
  let mut offsets = vec![0usize];
  for obj in &objects {
    offsets.push(out.len());
    out.extend_from_slice(obj.as_bytes());
  }
  let xref_offset = out.len();
  out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len()).as_bytes());
  for offset in offsets.iter().skip(1) {
    out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
  }
  out.extend_from_slice(
    format!(
      "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
      offsets.len()
    )
    .as_bytes(),
  );
  out
}

async fn wait_for_lock_release(redis: &Arc<dyn myoxus_application::ports::RedisPort>, key: &str) {
  for _ in 0..100 {
    if redis.get_string(key).await.expect("check lock key").is_none() {
      return;
    }
    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
  }
  panic!("timed out waiting for distributed lock key `{key}` to release");
}

#[tokio::test]
async fn real_git2_bare_repo_conflict_resolution_locks_materializes_and_converges() {
  use futures_util::FutureExt;
  use myoxus_api::git_sync_engine::conflicts::{
    ConflictResolutionError, resolve_document_conflict, resolve_document_conflict_with_backend, resolve_file_conflict,
    resolve_file_conflict_with_backend,
  };
  use myoxus_api::git_sync_engine::locking;
  use myoxus_api::git_sync_engine::policy::EffectiveGitSyncPolicy;
  use myoxus_api::git_sync_engine::runner::{RunnerConfig, run_sync_with_git_repo};
  use myoxus_application::git_sync::{HttpsCertificatePolicy, SshHostKeyPolicy};
  use myoxus_domain::git_sync::{GitSyncRun, GitSyncRunSource, OfficeSyncMode, RunStatus, StandaloneFileMode};
  use sha2::{Digest, Sha256};
  use yjs::attachment_page::{AttachmentBlockSpec, build_attachment_page_yjs};

  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let (_app, pool, auth_store, state) = helpers::setup_app_with_state().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let ws_id = helpers::create_workspace(&pool, admin_id).await;
  helpers::create_workspace_root_doc(&pool, ws_id, admin_id).await;

  let outcome = std::panic::AssertUnwindSafe(async {
    let store = SqlxGitSyncStore::new(pool.clone());
    let bare_dir = tempfile::TempDir::new().expect("bare repo tempdir");
    run_git_cmd(bare_dir.path(), &["init", "--bare", "--initial-branch=main"]);
    let bare_url = format!("file://{}", bare_dir.path().display());
    let profile_https_url = format!("https://example.test/myoxus/real-git2-{ws_id}.git");

    let png_v1: Vec<u8> = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89V1".to_vec();
    let png_v2: Vec<u8> = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89V2".to_vec();
    let png_v3: Vec<u8> = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89V3".to_vec();
    let pdf_v1 = build_minimal_pdf("RealGit2ConflictV1");
    let pdf_v2 = build_minimal_pdf("RealGit2ConflictV2");
    let pdf_v3 = build_minimal_pdf("RealGit2ConflictV3");

    let work_clone = tempfile::TempDir::new().expect("seed clone tempdir");
    run_git_cmd(work_clone.path(), &["init", "--initial-branch=main"]);
    run_git_cmd(work_clone.path(), &["config", "user.email", "test@myoxus.local"]);
    run_git_cmd(work_clone.path(), &["config", "user.name", "Myoxus Test"]);
    std::fs::create_dir_all(work_clone.path().join("content")).expect("mkdir content");
    std::fs::write(work_clone.path().join("content/standalone.png"), &png_v1).expect("write png v1");
    std::fs::write(work_clone.path().join("content/report.pdf"), &pdf_v1).expect("write pdf v1");
    run_git_cmd(work_clone.path(), &["add", "."]);
    run_git_cmd(work_clone.path(), &["commit", "-m", "seed v1"]);
    run_git_cmd(work_clone.path(), &["remote", "add", "origin", &bare_url]);
    run_git_cmd(work_clone.path(), &["push", "-u", "origin", "main"]);

    let encrypted = myoxus_infrastructure::crypto::encrypt(
      &state.config.crypto.private_key,
      json!({ "token": "local-bare-token" }).to_string().as_bytes(),
    )
    .expect("encrypt credential");
    let now = chrono::Utc::now();
    let mut profile = store
      .create_profile(&GitSyncProfile {
        id: Uuid::new_v4(),
        workspace_id: ws_id,
        owner_id: admin_id,
        repo_url: profile_https_url.clone(),
        branch: "main".to_string(),
        root_path: "content/".to_string(),
        manifest_path: myoxus_application::git_sync::export::GIT_SYNC_MANIFEST_PATH.to_string(),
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
        office_sync_mode: Some(OfficeSyncMode::ConvertAll),
        standalone_file_mode: Some(StandaloneFileMode::DocumentsOnly),
        created_at: now,
        updated_at: now,
      })
      .await
      .expect("create profile");
    let cred = store
      .create_credential(profile.id, AuthMethod::HttpsToken, "Bare repo token", &encrypted)
      .await
      .expect("create credential");
    sqlx::query("UPDATE git_sync_profiles SET credential_id = $2 WHERE id = $1")
      .bind(profile.id)
      .bind(cred.id)
      .execute(&pool)
      .await
      .expect("attach credential to profile");
    profile.credential_id = Some(cred.id);

    let mirror_root = tempfile::TempDir::new().expect("mirror root");
    let mirror_path = mirror_root.path().join(profile.id.to_string());
    let mut resolution_config = state.config.clone();
    resolution_config.git_sync.repo_base_dir = mirror_root.path().to_string_lossy().to_string();
    resolution_config.git_sync.min_free_disk_mb = 0;
    resolution_config.git_sync.max_mirror_storage_mb = 0;
    resolution_config.git_sync.lock_ttl_seconds = 60;

    let policy = EffectiveGitSyncPolicy {
      enabled: true,
      allowed_directions: std::collections::HashSet::from(["bidirectional".to_string()]),
      allowed_auth_methods: std::collections::HashSet::from(["https_token".to_string()]),
      allowed_hosts: std::collections::HashSet::new(),
      default_branch: "main".to_string(),
      auto_sync_allowed: true,
      webhook_allowed: false,
      ssh_host_key_policy: SshHostKeyPolicy::AcceptNew,
      https_certificate_policy: HttpsCertificatePolicy::Strict,
      max_mirror_storage_mb: 0,
      default_office_sync_mode: OfficeSyncMode::ConvertAll,
      default_standalone_file_mode: StandaloneFileMode::DocumentsOnly,
      allow_workspace_file_handling_override: true,
      mime_policy: myoxus_application::mime_policy::MimePolicyConfig {
        allowlist: state.config.git_sync.mime_allowlist_admin.clone(),
        blocklist: state.config.git_sync.mime_blocklist_admin.clone(),
        mode: myoxus_application::mime_policy::MimeValidationMode::Strict,
      },
    };

    let acquired_keys = Arc::new(Mutex::new(Vec::new()));
    let released_keys = Arc::new(Mutex::new(Vec::new()));
    let recording_redis: Arc<dyn myoxus_application::ports::RedisPort> = Arc::new(RecordingRedisPort {
      inner: Arc::clone(state.lock_redis()),
      acquired_keys: Arc::clone(&acquired_keys),
      released_keys: Arc::clone(&released_keys),
    });

    let blob_storage = Arc::new(FileConflictBlobStorage::default());
    let locks = locking::new_locks();
    let runner_config = RunnerConfig {
      overview_service: state.workspace_overview_service(),
      repo_base_dir: mirror_root.path().to_path_buf(),
      crypto_key: state.config.crypto.private_key.clone(),
      min_free_disk_mb: 0,
      max_mirror_storage_mb: 0,
      lock_ttl_seconds: 60,
      lock_redis: Arc::clone(&recording_redis),
      cache_redis: Arc::clone(&recording_redis),
      mime_allowlist_admin: state.config.git_sync.mime_allowlist_admin.clone(),
      mime_blocklist_admin: state.config.git_sync.mime_blocklist_admin.clone(),
      mime_validation_mode: "strict".to_string(),
      ..RunnerConfig::default()
    };

    let create_pending_run = |pool: &sqlx::PgPool, profile_id: Uuid| {
      let pool = pool.clone();
      async move {
        let store = SqlxGitSyncStore::new(pool);
        let run_id = Uuid::new_v4();
        store
          .create_run(&GitSyncRun {
            id: run_id,
            profile_id,
            status: RunStatus::Pending,
            direction: SyncDirection::Bidirectional,
            trigger_source: GitSyncRunSource::Manual,
            scheduled_for: None,
            job_id: Some(format!("job-{run_id}")),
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
            commit_before: None,
            commit_after: None,
            observed_remote_oid: None,
            reconciliation_required: false,
            reconciliation_reason: None,
            error_message: None,
            error_class: None,
            started_at: chrono::Utc::now(),
            finished_at: None,
          })
          .await
          .expect("create pending run");
        run_id
      }
    };

    // Run 1 (real Git2Adapter): pull v1 PDF as BinaryDocument and v1 PNG as standalone raw file.
    let lock_key = format!("git-sync:lock:{}", profile.id);
    let run1_id = create_pending_run(&pool, profile.id).await;
    let run1 = Box::pin(run_sync_with_git_repo(
      &pool,
      &runner_config,
      &locks,
      blob_storage.as_ref(),
      &BareGit2Adapter::new(bare_url.clone(), profile_https_url.clone()),
      profile.id,
      run1_id,
    ))
    .await
    .expect("run 1 initial pull");
    wait_for_lock_release(&recording_redis, &lock_key).await;
    assert_eq!(run1["status"], "Completed");
    assert_eq!(run1["docsCreated"], 1, "report.pdf imported as BinaryDocument");
    assert_eq!(run1["filesPulled"], 1, "standalone.png imported as raw file binding");

    let doc_binding = store
      .get_bindings_by_profile(profile.id)
      .await
      .expect("doc bindings")
      .into_iter()
      .find(|b| b.repo_path == "content/report.pdf" && !b.tombstone)
      .expect("active report.pdf binding");
    let file_binding = store
      .get_file_bindings_by_profile(profile.id)
      .await
      .expect("file bindings")
      .into_iter()
      .find(|b| b.repo_path == "content/standalone.png" && !b.tombstoned)
      .expect("active standalone.png file binding");
    let old_file_blob_key = file_binding.blob_key.clone();

    // Diverge BOTH sides:
    // 1) Git commits v2 of both files to the real bare remote.
    run_git_cmd(work_clone.path(), &["pull", "--rebase", "origin", "main"]);
    std::fs::write(work_clone.path().join("content/standalone.png"), &png_v2).expect("write png v2");
    std::fs::write(work_clone.path().join("content/report.pdf"), &pdf_v2).expect("write pdf v2");
    run_git_cmd(work_clone.path(), &["add", "content/standalone.png", "content/report.pdf"]);
    run_git_cmd(work_clone.path(), &["commit", "-m", "git edit v2"]);
    run_git_cmd(work_clone.path(), &["push", "origin", "main"]);

    // 2) Myoxus edits v3 of both report.pdf (attachment blob + Yjs snapshot) and standalone.png (file binding hash + blob).
    let pdf_v3_hash = hex::encode(Sha256::digest(&pdf_v3));
    let pdf_v3_blob_key = blob_key_for_content(profile.id, &pdf_v3_hash);
    blob_storage
      .write_blob(BlobWriteRequest {
        key: format!("{ws_id}/{pdf_v3_blob_key}"),
        body: Bytes::from(pdf_v3.clone()),
        content_type: Some("application/pdf".to_string()),
      })
      .await
      .expect("write pdf v3 blob");
    sqlx::query(
      "INSERT INTO blobs (workspace_id, key, mime, size, checksum, status, created_at)
       VALUES ($1, $2, 'application/pdf', $3, $4, 'completed', now())
       ON CONFLICT (workspace_id, key) DO UPDATE SET size = EXCLUDED.size, checksum = EXCLUDED.checksum, status = 'completed', deleted_at = NULL",
    )
    .bind(ws_id)
    .bind(&pdf_v3_blob_key)
    .bind(pdf_v3.len() as i64)
    .bind(&pdf_v3_hash)
    .execute(&pool)
    .await
    .expect("register pdf v3 blob");
    let pdf_v3_yjs = build_attachment_page_yjs(
      "report",
      &AttachmentBlockSpec {
        source_id: &pdf_v3_blob_key,
        name: "report.pdf",
        mime: "application/pdf",
        size: pdf_v3.len() as i64,
        embed: true,
        style: Some("pdf"),
      },
    );
    sqlx::query(
      "UPDATE doc_snapshots SET payload = $3, last_sequence = last_sequence + 1, updated_at = now()
       WHERE workspace_id = $1 AND doc_id = $2",
    )
    .bind(ws_id)
    .bind(doc_binding.doc_id)
    .bind(pdf_v3_yjs)
    .execute(&pool)
    .await
    .expect("update report.pdf snapshot to v3");

    let png_v3_hash = hex::encode(Sha256::digest(&png_v3));
    blob_storage
      .write_blob(BlobWriteRequest {
        key: format!("{ws_id}/{old_file_blob_key}"),
        body: Bytes::from(png_v3.clone()),
        content_type: Some("image/png".to_string()),
      })
      .await
      .expect("overwrite file blob to v3");
    sqlx::query("UPDATE git_sync_file_bindings SET content_hash = $2, file_size = $3, updated_at = now() WHERE id = $1")
      .bind(file_binding.id)
      .bind(&png_v3_hash)
      .bind(png_v3.len() as i64)
      .execute(&pool)
      .await
      .expect("update file binding to v3");

    // Run 2 (real Git2Adapter): detects BothModified document & file conflicts.
    let run2_id = create_pending_run(&pool, profile.id).await;
    let run2 = Box::pin(run_sync_with_git_repo(
      &pool,
      &runner_config,
      &locks,
      blob_storage.as_ref(),
      &BareGit2Adapter::new(bare_url.clone(), profile_https_url.clone()),
      profile.id,
      run2_id,
    ))
    .await
    .expect("run 2 detects conflicts");
    assert_eq!(run2["status"], "Completed");
    assert_eq!(run2["conflictsFound"], 1, "report.pdf BothModified conflict");

    let doc_conflict = store
      .get_conflicts_by_profile(profile.id, false)
      .await
      .expect("open doc conflicts")
      .into_iter()
      .find(|c| c.repo_path == "content/report.pdf")
      .expect("open report.pdf conflict");
    let file_conflict = store
      .get_file_conflicts_by_profile(profile.id, false)
      .await
      .expect("open file conflicts")
      .into_iter()
      .find(|c| c.repo_path == "content/standalone.png")
      .expect("open standalone.png file conflict");

    wait_for_lock_release(&recording_redis, &lock_key).await;

    // Make mirror cold and reset recorded Redis keys so we inspect resolution locks cleanly.
    if mirror_path.exists() {
      std::fs::remove_dir_all(&mirror_path).expect("remove mirror to simulate cold mirror");
    }
    acquired_keys.lock().expect("clear acquired").clear();
    released_keys.lock().expect("clear released").clear();

    // Negative security checks BEFORE any lock acquisition or mirror materialization:
    // 1) Production `resolve_file_conflict` / `resolve_document_conflict` must reject
    //    `file://` profile URLs with `ConflictResolutionError::Validation` without
    //    acquiring any distributed lock or materializing a cold mirror.
    let mut file_url_profile = profile.clone();
    file_url_profile.repo_url = bare_url.clone();
    let file_url_ctx = ConflictResolutionContext {
      store: &store,
      profile: &file_url_profile,
      resolved_by: admin_id,
      blob_storage: Some(blob_storage.as_ref()),
      config: Some(&resolution_config),
      policy: Some(&policy),
      locks: Some(&locks),
      lock_redis: Some(&recording_redis),
    };
    let file_scheme_err = resolve_file_conflict(&file_url_ctx, &file_conflict, ConflictResolution::GitWins).await;
    assert!(
      matches!(file_scheme_err, Err(ConflictResolutionError::Validation(_))),
      "production resolve_file_conflict must reject file:// URL with Validation, got {file_scheme_err:?}"
    );
    let doc_scheme_err = resolve_document_conflict(&file_url_ctx, &doc_conflict, ConflictResolution::GitWins, None).await;
    assert!(
      matches!(doc_scheme_err, Err(ConflictResolutionError::Validation(_))),
      "production resolve_document_conflict must reject file:// URL with Validation, got {doc_scheme_err:?}"
    );
    assert!(
      acquired_keys.lock().expect("acquired").is_empty(),
      "rejected file:// URL must fail BEFORE acquiring any distributed lock"
    );
    assert!(
      !mirror_path.exists(),
      "rejected file:// URL must never materialize a cold mirror"
    );

    // Keep the production `https://` profile URL on `ctx`; real `libgit2` bare-repo
    // execution goes through `resolve_{file,document}_conflict_with_backend` + owned `BareGit2Adapter`.
    let ctx = ConflictResolutionContext {
      store: &store,
      profile: &profile,
      resolved_by: admin_id,
      blob_storage: Some(blob_storage.as_ref()),
      config: Some(&resolution_config),
      policy: Some(&policy),
      locks: Some(&locks),
      lock_redis: Some(&recording_redis),
    };

    // 2) Active credential rotation (`git_token_rotation.state = 'Rotating'`) must reject
    //    BOTH production resolvers with `ConflictResolutionError::Busy` BEFORE lock
    //    acquisition or mirror materialization.
    sqlx::query(
      "INSERT INTO git_token_rotation
         (profile_id, provider, enabled, renew_before_days, requested_lifetime_days, state,
          latest_attempt_id, admitted_credential_id, last_attempt_at)
       VALUES ($1, 'GitLab', true, 7, 30, 'Rotating', $2, $3, now())",
    )
    .bind(profile.id)
    .bind(Uuid::new_v4())
    .bind(cred.id)
    .execute(&pool)
    .await
    .expect("seed active credential rotation");
    let rotating_file = resolve_file_conflict(&ctx, &file_conflict, ConflictResolution::GitWins).await;
    assert!(
      matches!(rotating_file, Err(ConflictResolutionError::Busy(_))),
      "active credential rotation must reject file resolution with Busy, got {rotating_file:?}"
    );
    let rotating_doc = resolve_document_conflict(&ctx, &doc_conflict, ConflictResolution::GitWins, None).await;
    assert!(
      matches!(rotating_doc, Err(ConflictResolutionError::Busy(_))),
      "active credential rotation must reject doc resolution with Busy, got {rotating_doc:?}"
    );
    assert!(
      acquired_keys.lock().expect("acquired").is_empty(),
      "active credential rotation must fail BEFORE acquiring any distributed lock"
    );
    assert!(
      !mirror_path.exists(),
      "active credential rotation must never materialize a cold mirror"
    );
    sqlx::query("DELETE FROM git_token_rotation WHERE profile_id = $1")
      .bind(profile.id)
      .execute(&pool)
      .await
      .expect("clear active credential rotation");

    // Concurrent distributed lock on lock_redis -> BOTH resolvers fail with ConflictResolutionError::Busy.
    let foreign_locks = locking::new_locks();
    let held_guard = locking::acquire(&foreign_locks, profile.id, &recording_redis, 60)
      .await
      .expect("acquire concurrent distributed lock");
    let busy_file = resolve_file_conflict_with_backend(
      &ctx,
      &file_conflict,
      ConflictResolution::GitWins,
      BareGit2Adapter::new(bare_url.clone(), profile_https_url.clone()),
    )
    .await;
    assert!(
      matches!(busy_file, Err(ConflictResolutionError::Busy(_))),
      "concurrent lock must reject file resolution with Busy, got {busy_file:?}"
    );
    let busy_doc = resolve_document_conflict_with_backend(
      &ctx,
      &doc_conflict,
      ConflictResolution::GitWins,
      None,
      BareGit2Adapter::new(bare_url.clone(), profile_https_url.clone()),
    )
    .await;
    assert!(
      matches!(busy_doc, Err(ConflictResolutionError::Busy(_))),
      "concurrent lock must reject doc resolution with Busy, got {busy_doc:?}"
    );
    assert!(
      !mirror_path.exists(),
      "rejected Busy resolutions must never materialize a cold mirror"
    );
    drop(held_guard);
    wait_for_lock_release(&recording_redis, &lock_key).await;
    acquired_keys.lock().expect("clear acquired").clear();

    // Resolve file conflict (GitWins) through real Git2Adapter on cold mirror via backend seam.
    resolve_file_conflict_with_backend(
      &ctx,
      &file_conflict,
      ConflictResolution::GitWins,
      BareGit2Adapter::new(bare_url.clone(), profile_https_url.clone()),
    )
    .await
    .expect("resolve file conflict via real Git2Adapter");
    wait_for_lock_release(&recording_redis, &lock_key).await;

    assert!(
      acquired_keys.lock().expect("acquired").iter().any(|k| k == &lock_key),
      "resolve_file_conflict_with_backend must acquire distributed lock on lock_redis"
    );
    assert!(
      mirror_path.join(".git").exists(),
      "resolve_file_conflict_with_backend must materialize cold mirror via staging"
    );

    let png_v2_hash = hex::encode(Sha256::digest(&png_v2));
    let expected_png_blob_key = blob_key_for_content(profile.id, &png_v2_hash);
    assert_ne!(expected_png_blob_key, old_file_blob_key);
    let blob_service = myoxus_application::ports::blob_service::BlobService::new(
      Arc::new(myoxus_infrastructure::blob::SqlxBlobStore::new(pool.clone())),
      blob_storage.clone(),
      "test-key".to_string(),
    );
    let downloaded_png = blob_service
      .get_blob(ws_id, &expected_png_blob_key)
      .await
      .expect("BlobService must read resolved GitWins PNG");
    assert_eq!(downloaded_png.data.as_ref(), png_v2.as_slice());

    let (new_baseline_blob_key, new_baseline_hash): (String, String) = sqlx::query_as(
      "SELECT blob_key, content_hash FROM git_sync_file_baselines WHERE profile_id = $1 AND repo_path = 'content/standalone.png'",
    )
    .bind(profile.id)
    .fetch_one(&pool)
    .await
    .expect("new file baseline");
    assert_eq!(new_baseline_blob_key, expected_png_blob_key);
    assert_eq!(new_baseline_hash, png_v2_hash);
    let old_baseline_present: Option<String> =
      sqlx::query_scalar("SELECT content_hash FROM git_sync_file_baselines WHERE profile_id = $1 AND blob_key = $2")
        .bind(profile.id)
        .bind(&old_file_blob_key)
        .fetch_optional(&pool)
        .await
        .expect("check replaced blob_key baseline");
    assert!(
      old_baseline_present.is_none(),
      "per-path baseline update must replace old blob_key in place without leaving orphans"
    );

    // Delete mirror again to prove resolve_document_conflict_with_backend also materializes cold mirrors.
    std::fs::remove_dir_all(&mirror_path).expect("remove mirror before doc resolution");
    acquired_keys.lock().expect("clear acquired").clear();

    resolve_document_conflict_with_backend(
      &ctx,
      &doc_conflict,
      ConflictResolution::GitWins,
      None,
      BareGit2Adapter::new(bare_url.clone(), profile_https_url.clone()),
    )
    .await
    .expect("resolve BinaryDocument conflict via real Git2Adapter");
    wait_for_lock_release(&recording_redis, &lock_key).await;

    assert!(
      acquired_keys.lock().expect("acquired").iter().any(|k| k == &lock_key),
      "resolve_document_conflict_with_backend must acquire distributed lock on lock_redis"
    );
    assert!(
      mirror_path.join(".git").exists(),
      "resolve_document_conflict_with_backend must materialize cold mirror via staging"
    );

    let updated_doc_binding = store.get_binding(doc_binding.id).await.expect("updated pdf binding");
    let pdf_v2_hash = hex::encode(Sha256::digest(&pdf_v2));
    let expected_pdf_blob_key = updated_doc_binding
      .source_blob_key
      .clone()
      .expect("resolved BinaryDocument source_blob_key");
    assert_eq!(updated_doc_binding.content_hash.as_deref(), Some(pdf_v2_hash.as_str()));
    let downloaded_pdf = blob_service
      .get_blob(ws_id, &expected_pdf_blob_key)
      .await
      .expect("BlobService must read resolved GitWins PDF");
    assert_eq!(downloaded_pdf.data.as_ref(), pdf_v2.as_slice());

    // Follow-up real Git2Adapter sync must converge with 0 commits and 0 conflicts.
    let head_before = run_git_cmd(bare_dir.path(), &["rev-parse", "refs/heads/main"]);
    let run3_id = create_pending_run(&pool, profile.id).await;
    let run3 = Box::pin(run_sync_with_git_repo(
      &pool,
      &runner_config,
      &locks,
      blob_storage.as_ref(),
      &BareGit2Adapter::new(bare_url.clone(), profile_https_url.clone()),
      profile.id,
      run3_id,
    ))
    .await
    .expect("follow-up convergence run");
    assert_eq!(run3["status"], "Completed");
    assert_eq!(run3["docsCreated"], 0);
    assert_eq!(run3["docsUpdated"], 0);
    assert_eq!(run3["docsDeleted"], 0);
    assert_eq!(run3["conflictsFound"], 0);
    assert_eq!(run3["filesPulled"], 0);
    assert_eq!(run3["filesPushed"], 0);
    wait_for_lock_release(&recording_redis, &lock_key).await;
    let head_after_r3 = run_git_cmd(bare_dir.path(), &["rev-parse", "refs/heads/main"]);
    if head_after_r3 != head_before {
      let changed_paths = run_git_cmd(
        bare_dir.path(),
        &["diff", "--name-only", &format!("{head_before}..{head_after_r3}")],
      );
      assert!(
        !changed_paths.contains("content/report.pdf") && !changed_paths.contains("content/standalone.png"),
        "post-resolution sync must never rewrite resolved doc/file payloads; changed: {changed_paths}"
      );
    }

    // Subsequent steady-state real Git2Adapter sync must produce strictly 0 new Git commits.
    let run4_id = create_pending_run(&pool, profile.id).await;
    let run4 = Box::pin(run_sync_with_git_repo(
      &pool,
      &runner_config,
      &locks,
      blob_storage.as_ref(),
      &BareGit2Adapter::new(bare_url.clone(), profile_https_url.clone()),
      profile.id,
      run4_id,
    ))
    .await
    .expect("steady-state 0-commit run");
    assert_eq!(run4["status"], "Completed");
    assert_eq!(run4["docsCreated"], 0);
    assert_eq!(run4["docsUpdated"], 0);
    assert_eq!(run4["docsDeleted"], 0);
    assert_eq!(run4["conflictsFound"], 0);
    assert_eq!(run4["filesPulled"], 0);
    assert_eq!(run4["filesPushed"], 0);
    let head_after_r4 = run_git_cmd(bare_dir.path(), &["rev-parse", "refs/heads/main"]);
    assert_eq!(
      head_after_r4, head_after_r3,
      "steady-state follow-up sync after conflict resolution must converge with 0 new Git commits"
    );
  })
  .catch_unwind()
  .await;

  cleanup(&pool, ws_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}

#[tokio::test]
async fn sibling_identical_blob_paths_preserve_independent_baselines_across_myoxus_wins_and_delete() {
  let (_, pool, auth_store) = helpers::setup_app().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let (ws_id, profile_id) = seed_profile(&pool, admin_id).await;
  use futures_util::FutureExt;
  let outcome = std::panic::AssertUnwindSafe(async {
    use myoxus_application::git_sync::file_reconcile::{GitFileEntry, reconcile_files};
    use myoxus_domain::git_sync::GitSyncFileBaseline;
    use sha2::{Digest, Sha256};

    let store = SqlxGitSyncStore::new(pool.clone());
    let profile = store.get_profile(profile_id).await.expect("load profile");
    let run_id = seed_run(&pool, profile_id).await;

    let shared_bytes = b"\x89PNG\r\n\x1a\nidentical-sibling-bytes".to_vec();
    let shared_hash = hex::encode(Sha256::digest(&shared_bytes));
    let shared_blob_key = blob_key_for_content(profile_id, &shared_hash);
    let path_a = "assets/copy-a.png";
    let path_b = "assets/copy-b.png";

    let binding_a = Uuid::new_v4();
    let binding_b = Uuid::new_v4();
    for (id, repo_path) in [(binding_a, path_a), (binding_b, path_b)] {
      sqlx::query(
        "INSERT INTO git_sync_file_bindings
           (id, profile_id, workspace_id, blob_key, repo_path, content_hash, mime_type, file_size)
         VALUES ($1, $2, $3, $4, $5, $6, 'image/png', $7)",
      )
      .bind(id)
      .bind(profile_id)
      .bind(ws_id)
      .bind(&shared_blob_key)
      .bind(repo_path)
      .bind(&shared_hash)
      .bind(shared_bytes.len() as i64)
      .execute(&pool)
      .await
      .expect("seed sibling file binding");

      store
        .upsert_file_baseline(&GitSyncFileBaseline {
          id: Uuid::new_v4(),
          profile_id,
          blob_key: shared_blob_key.clone(),
          repo_path: repo_path.to_string(),
          content_hash: shared_hash.clone(),
          commit_oid: Some("1111111111111111111111111111111111111111".to_string()),
          synced_at: chrono::Utc::now(),
        })
        .await
        .expect("seed sibling per-path baseline");
    }

    let initial_baselines = store
      .get_file_baselines_by_profile(profile_id)
      .await
      .expect("load sibling baselines");
    assert_eq!(
      initial_baselines.len(),
      2,
      "identical-byte siblings must maintain two distinct per-path baseline rows"
    );

    // Resolve BothModified on `copy-a.png` via MyoxusWins.
    let git_new_hash = hex::encode(Sha256::digest(b"git-edited-copy-a"));
    let myoxus_new_hash = hex::encode(Sha256::digest(b"myoxus-edited-copy-a"));
    let conflict_id = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO git_sync_file_conflicts
         (id, profile_id, run_id, binding_id, blob_key, repo_path, conflict_type, resolution,
          git_hash, myoxus_hash, baseline_hash)
       VALUES ($1, $2, $3, $4, $5, $6, 'BothModified', 'Open', $7, $8, $9)",
    )
    .bind(conflict_id)
    .bind(profile_id)
    .bind(run_id)
    .bind(binding_a)
    .bind(&shared_blob_key)
    .bind(path_a)
    .bind(&git_new_hash)
    .bind(&myoxus_new_hash)
    .bind(&shared_hash)
    .execute(&pool)
    .await
    .expect("seed conflict on copy-a");

    let conflict = store.get_file_conflict(conflict_id).await.expect("load conflict");
    let ctx = ConflictResolutionContext {
      store: &store,
      profile: &profile,
      resolved_by: admin_id,
      blob_storage: None,
      config: None,
      policy: None,
      locks: None,
      lock_redis: None,
    };
    resolve_file_conflict_with_prepared_git_repo(
      &ctx,
      &conflict,
      ConflictResolution::MyoxusWins,
      None,
      Some("2222222"),
    )
    .await
    .expect("MyoxusWins resolution on copy-a");

    let baselines_after_resolve = store
      .get_file_baselines_by_profile(profile_id)
      .await
      .expect("reload baselines after MyoxusWins");
    let hash_for = |path: &str| {
      baselines_after_resolve
        .iter()
        .find(|b| b.repo_path == path)
        .map(|b| b.content_hash.as_str())
    };
    assert_eq!(
      hash_for(path_a),
      Some(git_new_hash.as_str()),
      "copy-a baseline must advance to Git's hash so next sync pushes Myoxus"
    );
    assert_eq!(
      hash_for(path_b),
      Some(shared_hash.as_str()),
      "sibling copy-b baseline sharing blob_key must remain untouched"
    );

    // Reconcile both siblings: copy-a pushes to Git while untouched copy-b is NoChange.
    let bindings_after_resolve = store
      .get_file_bindings_by_profile(profile_id)
      .await
      .expect("reload file bindings");
    let mut git_files = HashMap::from([
      (
        path_a.to_string(),
        GitFileEntry {
          content_hash: git_new_hash.clone(),
          bytes: b"git-edited-copy-a".to_vec(),
          mime_type: "image/png".to_string(),
        },
      ),
      (
        path_b.to_string(),
        GitFileEntry {
          content_hash: shared_hash.clone(),
          bytes: shared_bytes.clone(),
          mime_type: "image/png".to_string(),
        },
      ),
    ]);
    let actions = reconcile_files(
      &mut git_files,
      &bindings_after_resolve,
      &baselines_after_resolve,
      SyncDirection::Bidirectional,
    );
    assert!(
      actions.iter().any(|action| matches!(
        action,
        FileReconcileAction::PushToGit { repo_path, content_hash, .. }
          if repo_path == path_a && content_hash == &myoxus_new_hash
      )),
      "copy-a must plan PushToGit after MyoxusWins, got {actions:?}"
    );
    assert!(
      actions
        .iter()
        .any(|action| matches!(action, FileReconcileAction::NoChange { repo_path } if repo_path == path_b)),
      "untouched sibling copy-b must stay NoChange, got {actions:?}"
    );

    // Deleting copy-a through persistence draft + commit_post_push removes ONLY copy-a's baseline.
    sqlx::query(
      "UPDATE git_sync_runs
       SET status = 'Completed',
           commit_after = '1111111111111111111111111111111111111111',
           observed_remote_oid = '1111111111111111111111111111111111111111',
           finished_at = now()
       WHERE id = $1",
    )
    .bind(run_id)
    .execute(&pool)
    .await
    .expect("complete prior run before delete run");
    let delete_action = vec![FileReconcileAction::DeleteFromMyoxus {
      repo_path: path_a.to_string(),
      blob_key: shared_blob_key.clone(),
    }];
    let delete_run_id = seed_running_run(&pool, profile_id).await;
    let draft = myoxus_api::git_sync_engine::persist::build_persistence_draft(
      myoxus_api::git_sync_engine::persist::PersistenceDraftInput {
        actions: &[],
        baseline_path_seeds: &[],
        post_run_planned_paths: &HashMap::new(),
        myoxus_docs: &[],
        existing_bindings: &[],
        git_files: &[],
        written_paths: &HashMap::new(),
        written_git_hashes: &HashMap::new(),
        updated_source_blob_keys: &HashMap::new(),
        file_actions: &delete_action,
        existing_file_bindings: &bindings_after_resolve,
        prepared_documents: &[],
        imported_hashes: &HashMap::new(),
        prepared_source_blob_keys: &HashMap::new(),
        document_asset_writes: Vec::new(),
        blob_extracted_search_text: Vec::new(),
        primary_mode_updates: Vec::new(),
        profile: &profile,
        run_id: delete_run_id,
      },
    )
    .expect("build delete persistence draft");
    assert_eq!(
      draft.file_baseline_deletes,
      vec![path_a.to_string()],
      "file_baseline_deletes must key on repo_path, not blob_key"
    );

    let mut delete_run = store.get_run(delete_run_id).await.expect("load running run");
    let job_id = format!("git-sync-{delete_run_id}");
    delete_run.job_id = Some(job_id.clone());
    sqlx::query("UPDATE git_sync_runs SET job_id = $2 WHERE id = $1")
      .bind(delete_run_id)
      .bind(&job_id)
      .execute(&pool)
      .await
      .expect("bind job_id");
    let finalization_draft = myoxus_application::git_sync::finalization::GitSyncRunFinalizationDraft {
      run: delete_run,
      workspace_id: ws_id,
      expected_job_id: job_id,
      document_upserts: Vec::new(),
      document_deletes: Vec::new(),
      persistence: draft,
      blob_promotion_ids: Vec::new(),
      partial: None,
      organizer_plan: None,
    };
    let post_push_plan = finalization_draft
      .bind_remote_oid("3333333333333333333333333333333333333333")
      .expect("bind remote oid");
    store
      .commit_post_push(&post_push_plan)
      .await
      .expect("commit post-push delete of copy-a");

    let baselines_after_delete = store
      .get_file_baselines_by_profile(profile_id)
      .await
      .expect("load baselines after delete");
    assert_eq!(
      baselines_after_delete.len(),
      1,
      "deleting copy-a must preserve sibling copy-b baseline"
    );
    assert_eq!(baselines_after_delete[0].repo_path, path_b);
    assert_eq!(baselines_after_delete[0].blob_key, shared_blob_key);
    assert_eq!(baselines_after_delete[0].content_hash, shared_hash);
  })
  .catch_unwind()
  .await;

  cleanup(&pool, ws_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}

#[tokio::test]
async fn uncommitted_conflict_blob_promotion_with_null_run_id_is_reclaimed_by_recovery() {
  let (_, pool, auth_store) = helpers::setup_app().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let (ws_id, profile_id) = seed_profile(&pool, admin_id).await;
  use futures_util::FutureExt;
  let outcome = std::panic::AssertUnwindSafe(async {
    use myoxus_api::git_sync_engine::executor::{BlobPromotionRequest, promote_blob_durable};
    use myoxus_api::git_sync_engine::runner::{RunnerConfig, reconcile_stale_running_runs};
    use sha2::{Digest, Sha256};

    let store = SqlxGitSyncStore::new(pool.clone());
    let storage = FileConflictBlobStorage::default();

    // 1. Promote an uncommitted conflict blob (`run_id IS NULL`) simulating a
    //    crash before `commit_resolved_{file,document}_conflict`.
    let uncommitted_bytes = b"\x89PNG\r\n\x1a\ncrashed-conflict-uncommitted".to_vec();
    let uncommitted_hash = hex::encode(Sha256::digest(&uncommitted_bytes));
    let uncommitted = promote_blob_durable(BlobPromotionRequest {
      blob_storage: &storage,
      workspace_id: ws_id,
      profile_id,
      repo_path: "assets/crashed-conflict.png",
      content_hash: &uncommitted_hash,
      bytes: &uncommitted_bytes,
      mime_type: "image/png",
      blob_key_override: None,
      promotion_context: Some((&store, None)),
    })
    .await
    .expect("promote uncommitted conflict blob");
    let uncommitted_id = uncommitted.promotion_id.expect("uncommitted promotion_id");
    let uncommitted_stage = uncommitted.stage_key.as_deref().expect("uncommitted stage_key");
    assert!(uncommitted.newly_promoted);

    let ledger_state: (Option<Uuid>, Option<bool>, bool) =
      sqlx::query_as("SELECT run_id, newly_promoted, db_committed FROM git_sync_blob_promotions WHERE id = $1")
        .bind(uncommitted_id)
        .fetch_one(&pool)
        .await
        .expect("read conflict promotion ledger");
    assert_eq!(ledger_state, (None, Some(true), false));
    assert!(storage.get(uncommitted_stage).is_some());
    assert!(storage.get(&uncommitted.storage_key).is_some());

    // 2. Promote a second conflict blob and mark it `db_committed = true`
    //    (simulating a crash after SQL commit before stage cleanup).
    let committed_bytes = b"\x89PNG\r\n\x1a\ncrashed-conflict-committed".to_vec();
    let committed_hash = hex::encode(Sha256::digest(&committed_bytes));
    let committed = promote_blob_durable(BlobPromotionRequest {
      blob_storage: &storage,
      workspace_id: ws_id,
      profile_id,
      repo_path: "assets/committed-conflict.png",
      content_hash: &committed_hash,
      bytes: &committed_bytes,
      mime_type: "image/png",
      blob_key_override: None,
      promotion_context: Some((&store, None)),
    })
    .await
    .expect("promote committed conflict blob");
    let committed_id = committed.promotion_id.expect("committed promotion_id");
    let committed_stage = committed.stage_key.as_deref().expect("committed stage_key");
    sqlx::query("UPDATE git_sync_blob_promotions SET db_committed = true WHERE id = $1")
      .bind(committed_id)
      .execute(&pool)
      .await
      .expect("mark committed conflict promotion");

    // A fresh (not yet aged) promotion must not be reclaimed prematurely.
    let runner_config = RunnerConfig::default();
    let locks = myoxus_api::git_sync_engine::locking::new_locks();
    reconcile_stale_running_runs(&pool, &runner_config, &locks, &storage).await;
    let still_present: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM git_sync_blob_promotions WHERE id = $1)")
      .bind(uncommitted_id)
      .fetch_one(&pool)
      .await
      .expect("fresh promotion check");
    assert!(still_present, "fresh conflict promotion must not be reclaimed early");
    assert!(storage.get(&uncommitted.storage_key).is_some());

    // Age both conflict promotions past the recovery cutoff and run recovery.
    sqlx::query("UPDATE git_sync_blob_promotions SET created_at = now() - interval '2 hours' WHERE id = ANY($1)")
      .bind([uncommitted_id, committed_id])
      .execute(&pool)
      .await
      .expect("backdate conflict promotions");

    reconcile_stale_running_runs(&pool, &runner_config, &locks, &storage).await;

    // Uncommitted conflict promotion: stage, unreferenced final object, and ledger row all reclaimed.
    assert!(
      storage.get(uncommitted_stage).is_none(),
      "recovery must delete uncommitted conflict stage object"
    );
    assert!(
      storage.get(&uncommitted.storage_key).is_none(),
      "recovery must delete unreferenced final object for uncommitted run_id IS NULL promotion"
    );
    let uncommitted_ledger_exists: bool =
      sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM git_sync_blob_promotions WHERE id = $1)")
        .bind(uncommitted_id)
        .fetch_one(&pool)
        .await
        .expect("check uncommitted ledger deletion");
    assert!(
      !uncommitted_ledger_exists,
      "recovery must delete reclaimed uncommitted conflict promotion ledger row"
    );

    // Committed conflict promotion: stage & ledger row cleaned, final object preserved!
    assert!(
      storage.get(committed_stage).is_none(),
      "recovery must delete leftover stage for committed conflict promotion"
    );
    assert_eq!(
      storage.get(&committed.storage_key).as_deref(),
      Some(committed_bytes.as_slice()),
      "recovery must preserve final object when db_committed = true"
    );
    let committed_ledger_exists: bool =
      sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM git_sync_blob_promotions WHERE id = $1)")
        .bind(committed_id)
        .fetch_one(&pool)
        .await
        .expect("check committed ledger deletion");
    assert!(
      !committed_ledger_exists,
      "recovery must delete cleaned committed conflict promotion ledger row"
    );
  })
  .catch_unwind()
  .await;

  cleanup(&pool, ws_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}

#[tokio::test]
async fn recovery_preserves_shared_blob_protected_by_concurrent_promotion() {
  let (_, pool, auth_store) = helpers::setup_app().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let (ws_id, profile_id) = seed_profile(&pool, admin_id).await;
  use futures_util::FutureExt;
  let outcome = std::panic::AssertUnwindSafe(async {
    use myoxus_api::git_sync_engine::executor::{BlobPromotionRequest, promote_blob_durable};
    use myoxus_api::git_sync_engine::runner::{RunnerConfig, reconcile_stale_running_runs};
    use sha2::{Digest, Sha256};

    let store = SqlxGitSyncStore::new(pool.clone());
    let storage = FileConflictBlobStorage::default();

    let shared_bytes = b"\x89PNG\r\n\x1a\nshared-concurrent-promotion-payload".to_vec();
    let shared_hash = hex::encode(Sha256::digest(&shared_bytes));

    // 1. Aged uncommitted conflict promotion P1 (`newly_promoted = true`, `run_id = NULL`)
    //    writes the physical final object.
    let p1 = promote_blob_durable(BlobPromotionRequest {
      blob_storage: &storage,
      workspace_id: ws_id,
      profile_id,
      repo_path: "assets/shared-a.png",
      content_hash: &shared_hash,
      bytes: &shared_bytes,
      mime_type: "image/png",
      blob_key_override: None,
      promotion_context: Some((&store, None)),
    })
    .await
    .expect("promote P1");
    let p1_id = p1.promotion_id.expect("P1 promotion_id");
    let p1_stage = p1.stage_key.as_deref().expect("P1 stage_key");
    assert!(p1.newly_promoted);

    // 2. Concurrent fresh conflict promotion P2 (`run_id = NULL`) shares the exact
    //    same `final_key`.
    let p2 = promote_blob_durable(BlobPromotionRequest {
      blob_storage: &storage,
      workspace_id: ws_id,
      profile_id,
      repo_path: "assets/shared-b.png",
      content_hash: &shared_hash,
      bytes: &shared_bytes,
      mime_type: "image/png",
      blob_key_override: None,
      promotion_context: Some((&store, None)),
    })
    .await
    .expect("promote P2");
    let p2_id = p2.promotion_id.expect("P2 promotion_id");
    let p2_stage = p2.stage_key.as_deref().expect("P2 stage_key");
    assert_eq!(p1.storage_key, p2.storage_key);
    assert!(!p2.newly_promoted);

    // Direct cleanup check for P1 must see P2 as an active reference and skip deletion.
    let deleted_p1_direct = store
      .cleanup_unreferenced_blob_object(&storage, &p1.storage_key, Some(p1_id))
      .await
      .expect("direct cleanup check for P1");
    assert!(
      !deleted_p1_direct,
      "active concurrent promotion P2 must block direct cleanup of P1's final_key"
    );
    assert_eq!(storage.get(&p1.storage_key).as_deref(), Some(shared_bytes.as_slice()));

    // Age ONLY P1 past the recovery cutoff and run `reconcile_stale_running_runs`
    // (`recover_blob_promotions`). P1's stage and ledger row are reclaimed while
    // P2 and the physical blob object survive intact.
    sqlx::query("UPDATE git_sync_blob_promotions SET created_at = now() - interval '2 hours' WHERE id = $1")
      .bind(p1_id)
      .execute(&pool)
      .await
      .expect("backdate P1");

    let runner_config = RunnerConfig::default();
    let locks = myoxus_api::git_sync_engine::locking::new_locks();
    reconcile_stale_running_runs(&pool, &runner_config, &locks, &storage).await;

    assert!(storage.get(p1_stage).is_none(), "P1 stage must be cleaned");
    let p1_exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM git_sync_blob_promotions WHERE id = $1)")
      .bind(p1_id)
      .fetch_one(&pool)
      .await
      .expect("check P1 deletion");
    assert!(!p1_exists, "P1 ledger row must be deleted by recovery");
    assert!(storage.get(p2_stage).is_some(), "fresh P2 stage must survive");
    let p2_exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM git_sync_blob_promotions WHERE id = $1)")
      .bind(p2_id)
      .fetch_one(&pool)
      .await
      .expect("check P2 survival");
    assert!(p2_exists, "fresh P2 ledger row must survive");
    assert_eq!(
      storage.get(&p1.storage_key).as_deref(),
      Some(shared_bytes.as_slice()),
      "recovery of P1 must NOT delete physical blob object protected by P2"
    );

    // 3. Also verify protection by a run-scoped active promotion P3 (`status = 'Running'`):
    //    remove P2's fixture row, register P3 (run-scoped) + aged uncommitted P4 (`newly_promoted = true`),
    //    and confirm recovery deletes P4's ledger without deleting the blob protected by P3.
    sqlx::query("DELETE FROM git_sync_blob_promotions WHERE id = $1")
      .bind(p2_id)
      .execute(&pool)
      .await
      .expect("delete P2 fixture ledger");
    let _ = storage.delete_blob(p2_stage).await;

    let running_run_id = seed_running_run(&pool, profile_id).await;
    let p3 = promote_blob_durable(BlobPromotionRequest {
      blob_storage: &storage,
      workspace_id: ws_id,
      profile_id,
      repo_path: "assets/shared-run.png",
      content_hash: &shared_hash,
      bytes: &shared_bytes,
      mime_type: "image/png",
      blob_key_override: None,
      promotion_context: Some((&store, Some(running_run_id))),
    })
    .await
    .expect("promote run-scoped P3");
    let p3_id = p3.promotion_id.expect("P3 promotion_id");
    let p3_stage = p3.stage_key.as_deref().expect("P3 stage_key");

    let p4_id = Uuid::new_v4();
    let p4_stage = format!("git-sync-staging/{profile_id}/{p4_id}");
    storage
      .write_blob(BlobWriteRequest {
        key: p4_stage.clone(),
        content_type: Some("image/png".to_string()),
        body: Bytes::from(shared_bytes.clone()),
      })
      .await
      .expect("stage P4");
    store
      .create_blob_promotion(p4_id, None, profile_id, ws_id, &p4_stage, &p1.storage_key)
      .await
      .expect("create P4 ledger");
    store
      .mark_blob_promotion_prepared(p4_id, true)
      .await
      .expect("mark P4 newly_promoted");
    sqlx::query("UPDATE git_sync_blob_promotions SET created_at = now() - interval '2 hours' WHERE id = $1")
      .bind(p4_id)
      .execute(&pool)
      .await
      .expect("backdate P4");

    reconcile_stale_running_runs(&pool, &runner_config, &locks, &storage).await;

    assert!(storage.get(&p4_stage).is_none(), "P4 stage must be cleaned");
    let p4_exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM git_sync_blob_promotions WHERE id = $1)")
      .bind(p4_id)
      .fetch_one(&pool)
      .await
      .expect("check P4 deletion");
    assert!(!p4_exists, "P4 ledger row must be deleted by recovery");
    let p3_exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM git_sync_blob_promotions WHERE id = $1)")
      .bind(p3_id)
      .fetch_one(&pool)
      .await
      .expect("check P3 survival");
    assert!(p3_exists, "active run-scoped P3 ledger row must survive");
    assert_eq!(
      storage.get(&p1.storage_key).as_deref(),
      Some(shared_bytes.as_slice()),
      "recovery of P4 must NOT delete physical blob object protected by active run-scoped P3"
    );

    // Once P3 is removed and no promotions or catalog rows remain, cleanup removes the blob.
    sqlx::query("DELETE FROM git_sync_blob_promotions WHERE id = $1")
      .bind(p3_id)
      .execute(&pool)
      .await
      .expect("delete P3 fixture ledger");
    let _ = storage.delete_blob(p3_stage).await;
    let deleted_after_release = store
      .cleanup_unreferenced_blob_object(&storage, &p1.storage_key, None)
      .await
      .expect("cleanup after last promotion removed");
    assert!(
      deleted_after_release,
      "unreferenced blob must be deleted once all promotions clear"
    );
    assert!(storage.get(&p1.storage_key).is_none());
  })
  .catch_unwind()
  .await;

  cleanup(&pool, ws_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}

#[tokio::test]
async fn file_modify_vs_delete_and_delete_vs_modify_converge_across_git_wins_and_myoxus_wins() {
  let (_, pool, auth_store) = helpers::setup_app().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let (ws_id, profile_id) = seed_profile(&pool, admin_id).await;
  use futures_util::FutureExt;
  let outcome = std::panic::AssertUnwindSafe(async {
    use myoxus_api::git_sync_engine::conflicts::resolve_file_conflict;
    use myoxus_api::git_sync_engine::persist::{PersistenceDraftInput, build_persistence_draft};
    use myoxus_application::git_sync::file_reconcile::{GitFileEntry, reconcile_files};
    use myoxus_domain::git_sync::{ConflictType, GitSyncFileBaseline};
    use myoxus_infrastructure::git_sync::{GitSyncStoreError, ResolvedFileConflictCommit};
    use sha2::{Digest, Sha256};

    let store = SqlxGitSyncStore::new(pool.clone());
    let profile = store.get_profile(profile_id).await.expect("load profile");
    let run_id = seed_run(&pool, profile_id).await;
    let blob_storage = Arc::new(FileConflictBlobStorage::default());

    let png_base = b"\x89PNG\r\n\x1a\nbase-bytes".to_vec();
    let png_myoxus = b"\x89PNG\r\n\x1a\nmyoxus-modified-bytes".to_vec();
    let png_git_v2 = b"\x89PNG\r\n\x1a\ngit-modified-v2-bytes".to_vec();
    let png_git_v3 = b"\x89PNG\r\n\x1a\ngit-modified-v3-bytes".to_vec();
    let base_hash = hex::encode(Sha256::digest(&png_base));
    let myoxus_hash = hex::encode(Sha256::digest(&png_myoxus));
    let git_v2_hash = hex::encode(Sha256::digest(&png_git_v2));
    let git_v3_hash = hex::encode(Sha256::digest(&png_git_v3));

    // Seed sibling control baseline to verify delete_baseline_repo_path never touches unrelated paths.
    let sibling_path = "assets/untouched-sibling.png";
    let sibling_blob_key = blob_key_for_content(profile_id, &base_hash);
    store
      .upsert_file_baseline(&GitSyncFileBaseline {
        id: Uuid::new_v4(),
        profile_id,
        blob_key: sibling_blob_key.clone(),
        repo_path: sibling_path.to_string(),
        content_hash: base_hash.clone(),
        commit_oid: Some("1111111111111111111111111111111111111111".to_string()),
        synced_at: chrono::Utc::now(),
      })
      .await
      .expect("seed sibling baseline");

    // ── 1. ModifyVsDelete + GitWins (skips Git mirror prep, tombstones binding, deletes baseline) ──
    let mvd_git_path = "assets/mvd-git-wins.png";
    let mvd_git_binding_id = Uuid::new_v4();
    let mvd_git_blob_key = blob_key_for_content(profile_id, &myoxus_hash);
    sqlx::query(
      "INSERT INTO git_sync_file_bindings
         (id, profile_id, workspace_id, blob_key, repo_path, content_hash, mime_type, file_size, tombstoned)
       VALUES ($1, $2, $3, $4, $5, $6, 'image/png', $7, false)",
    )
    .bind(mvd_git_binding_id)
    .bind(profile_id)
    .bind(ws_id)
    .bind(&mvd_git_blob_key)
    .bind(mvd_git_path)
    .bind(&myoxus_hash)
    .bind(png_myoxus.len() as i64)
    .execute(&pool)
    .await
    .expect("seed mvd-git-wins binding");
    store
      .upsert_file_baseline(&GitSyncFileBaseline {
        id: Uuid::new_v4(),
        profile_id,
        blob_key: sibling_blob_key.clone(),
        repo_path: mvd_git_path.to_string(),
        content_hash: base_hash.clone(),
        commit_oid: Some("1111111111111111111111111111111111111111".to_string()),
        synced_at: chrono::Utc::now(),
      })
      .await
      .expect("seed mvd-git-wins baseline");

    let all_bindings = store
      .get_file_bindings_by_profile_for_view(profile_id, true)
      .await
      .expect("load file bindings");
    let all_baselines = store
      .get_file_baselines_by_profile(profile_id)
      .await
      .expect("load file baselines");
    let mvd_actions = reconcile_files(
      &mut HashMap::new(),
      &all_bindings,
      &all_baselines,
      SyncDirection::Bidirectional,
    );
    assert!(matches!(
      mvd_actions.as_slice(),
      [FileReconcileAction::Conflict {
        repo_path,
        conflict_type: ConflictType::ModifyVsDelete,
        git_hash,
        myoxus_hash: mh,
        baseline_hash: bh,
      }] if repo_path == mvd_git_path && git_hash.is_empty() && mh == &myoxus_hash && bh == &base_hash
    ));

    let mvd_draft = build_persistence_draft(PersistenceDraftInput {
      actions: &[],
      baseline_path_seeds: &[],
      post_run_planned_paths: &HashMap::new(),
      myoxus_docs: &[],
      existing_bindings: &[],
      git_files: &[],
      written_paths: &HashMap::new(),
      written_git_hashes: &HashMap::new(),
      updated_source_blob_keys: &HashMap::new(),
      file_actions: &mvd_actions,
      existing_file_bindings: &all_bindings,
      prepared_documents: &[],
      imported_hashes: &HashMap::new(),
      prepared_source_blob_keys: &HashMap::new(),
      document_asset_writes: Vec::new(),
      blob_extracted_search_text: Vec::new(),
      primary_mode_updates: Vec::new(),
      profile: &profile,
      run_id,
    })
    .expect("build mvd persistence draft");
    assert_eq!(mvd_draft.file_conflicts.len(), 1);
    let mvd_conflict = &mvd_draft.file_conflicts[0];
    assert_eq!(mvd_conflict.conflict_type, ConflictType::ModifyVsDelete);
    assert_eq!(
      mvd_conflict.git_hash, None,
      "missing git_hash must persist as NULL instead of empty string"
    );
    assert_eq!(mvd_conflict.myoxus_hash.as_deref(), Some(myoxus_hash.as_str()));
    assert_eq!(mvd_conflict.baseline_hash.as_deref(), Some(base_hash.as_str()));
    store
      .create_file_conflict(mvd_conflict)
      .await
      .expect("persist ModifyVsDelete conflict");

    // Verify store validation rejects setting both `baseline` and `delete_baseline_repo_path`.
    let invalid_commit = store
      .commit_resolved_file_conflict(ResolvedFileConflictCommit {
        workspace_id: ws_id,
        profile_id,
        conflict_id: mvd_conflict.id,
        resolution: ConflictResolution::GitWins,
        resolved_by: admin_id,
        binding: None,
        baseline: Some(GitSyncFileBaseline {
          id: Uuid::new_v4(),
          profile_id,
          blob_key: sibling_blob_key.clone(),
          repo_path: mvd_git_path.to_string(),
          content_hash: base_hash.clone(),
          commit_oid: None,
          synced_at: chrono::Utc::now(),
        }),
        delete_baseline_repo_path: Some(mvd_git_path.to_string()),
        register_blob_metadata: false,
        promotion_ids: Vec::new(),
      })
      .await;
    assert!(
      matches!(invalid_commit, Err(GitSyncStoreError::Validation(_))),
      "store must reject simultaneous baseline upsert and baseline deletion, got {invalid_commit:?}"
    );

    // Resolve via top-level `resolve_file_conflict` with NO config/policy/locks/redis/blob_storage:
    // proves `ModifyVsDelete + GitWins` skips Git mirror preparation completely.
    let no_mirror_ctx = ConflictResolutionContext {
      store: &store,
      profile: &profile,
      resolved_by: admin_id,
      blob_storage: None,
      config: None,
      policy: None,
      locks: None,
      lock_redis: None,
    };
    resolve_file_conflict(&no_mirror_ctx, mvd_conflict, ConflictResolution::GitWins)
      .await
      .expect("ModifyVsDelete + GitWins must commit without preparing Git mirror");

    let tombstoned_after = store
      .get_file_binding(mvd_git_binding_id)
      .await
      .expect("reload tombstoned binding");
    assert!(
      tombstoned_after.tombstoned,
      "ModifyVsDelete + GitWins must tombstone binding"
    );
    let baselines_after_mvd_git = store
      .get_file_baselines_by_profile(profile_id)
      .await
      .expect("reload baselines");
    assert!(
      !baselines_after_mvd_git.iter().any(|b| b.repo_path == mvd_git_path),
      "ModifyVsDelete + GitWins must delete per-path baseline"
    );
    assert!(
      baselines_after_mvd_git.iter().any(|b| b.repo_path == sibling_path),
      "unrelated sibling baseline must survive"
    );

    let bindings_after_mvd_git = store
      .get_file_bindings_by_profile_for_view(profile_id, true)
      .await
      .expect("reload all bindings");
    let next_mvd_git = reconcile_files(
      &mut HashMap::new(),
      &bindings_after_mvd_git,
      &baselines_after_mvd_git,
      SyncDirection::Bidirectional,
    );
    assert!(
      next_mvd_git
        .iter()
        .all(|a| matches!(a, FileReconcileAction::NoChange { .. })),
      "ModifyVsDelete + GitWins must converge to NoChange on next sync, got {next_mvd_git:?}"
    );

    // ── 2. ModifyVsDelete + MyoxusWins (no git_hash required, active binding kept, baseline deleted -> PushToGit) ──
    let mvd_myoxus_path = "assets/mvd-myoxus-wins.png";
    let mvd_myoxus_binding_id = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO git_sync_file_bindings
         (id, profile_id, workspace_id, blob_key, repo_path, content_hash, mime_type, file_size, tombstoned)
       VALUES ($1, $2, $3, $4, $5, $6, 'image/png', $7, false)",
    )
    .bind(mvd_myoxus_binding_id)
    .bind(profile_id)
    .bind(ws_id)
    .bind(&mvd_git_blob_key)
    .bind(mvd_myoxus_path)
    .bind(&myoxus_hash)
    .bind(png_myoxus.len() as i64)
    .execute(&pool)
    .await
    .expect("seed mvd-myoxus-wins binding");
    store
      .upsert_file_baseline(&GitSyncFileBaseline {
        id: Uuid::new_v4(),
        profile_id,
        blob_key: sibling_blob_key.clone(),
        repo_path: mvd_myoxus_path.to_string(),
        content_hash: base_hash.clone(),
        commit_oid: Some("1111111111111111111111111111111111111111".to_string()),
        synced_at: chrono::Utc::now(),
      })
      .await
      .expect("seed mvd-myoxus-wins baseline");

    let mvd_myoxus_conflict_id = Uuid::new_v4();
    let mvd_myoxus_conflict = GitSyncFileConflict {
      id: mvd_myoxus_conflict_id,
      profile_id,
      run_id,
      binding_id: Some(mvd_myoxus_binding_id),
      blob_key: Some(mvd_git_blob_key.clone()),
      repo_path: mvd_myoxus_path.to_string(),
      conflict_type: ConflictType::ModifyVsDelete,
      resolution: ConflictResolution::Open,
      git_hash: None,
      myoxus_hash: Some(myoxus_hash.clone()),
      baseline_hash: Some(base_hash.clone()),
      created_at: chrono::Utc::now(),
      resolved_at: None,
      resolved_by: None,
    };
    store
      .create_file_conflict(&mvd_myoxus_conflict)
      .await
      .expect("persist ModifyVsDelete MyoxusWins conflict");
    resolve_file_conflict_with_prepared_git_repo(
      &no_mirror_ctx,
      &mvd_myoxus_conflict,
      ConflictResolution::MyoxusWins,
      None,
      None,
    )
    .await
    .expect("ModifyVsDelete + MyoxusWins must succeed without git_hash");

    let active_after = store
      .get_file_binding(mvd_myoxus_binding_id)
      .await
      .expect("reload active binding");
    assert!(!active_after.tombstoned);
    assert_eq!(active_after.content_hash, myoxus_hash);
    let baselines_after_mvd_myoxus = store
      .get_file_baselines_by_profile(profile_id)
      .await
      .expect("reload baselines");
    assert!(
      !baselines_after_mvd_myoxus
        .iter()
        .any(|b| b.repo_path == mvd_myoxus_path),
      "ModifyVsDelete + MyoxusWins must delete per-path baseline so next sync pushes to Git"
    );
    let bindings_after_mvd_myoxus = store
      .get_file_bindings_by_profile_for_view(profile_id, true)
      .await
      .expect("reload bindings");
    let next_mvd_myoxus = reconcile_files(
      &mut HashMap::new(),
      &bindings_after_mvd_myoxus,
      &baselines_after_mvd_myoxus,
      SyncDirection::Bidirectional,
    );
    assert!(
      next_mvd_myoxus.iter().any(|action| matches!(
        action,
        FileReconcileAction::PushToGit { repo_path, content_hash, .. }
          if repo_path == mvd_myoxus_path && content_hash == &myoxus_hash
      )),
      "ModifyVsDelete + MyoxusWins must plan PushToGit on next sync, got {next_mvd_myoxus:?}"
    );

    // ── 3. DeleteVsModify (tombstoned binding) + GitWins (revives binding with detected MIME -> NoChange) ──
    let dvm_git_path = "assets/dvm-git-wins.png";
    let dvm_git_binding_id = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO git_sync_file_bindings
         (id, profile_id, workspace_id, blob_key, repo_path, content_hash, mime_type, file_size, tombstoned)
       VALUES ($1, $2, $3, $4, $5, $6, 'text/plain', 10, true)",
    )
    .bind(dvm_git_binding_id)
    .bind(profile_id)
    .bind(ws_id)
    .bind(&sibling_blob_key)
    .bind(dvm_git_path)
    .bind(&base_hash)
    .execute(&pool)
    .await
    .expect("seed tombstoned dvm-git-wins binding");
    store
      .upsert_file_baseline(&GitSyncFileBaseline {
        id: Uuid::new_v4(),
        profile_id,
        blob_key: sibling_blob_key.clone(),
        repo_path: dvm_git_path.to_string(),
        content_hash: base_hash.clone(),
        commit_oid: Some("1111111111111111111111111111111111111111".to_string()),
        synced_at: chrono::Utc::now(),
      })
      .await
      .expect("seed dvm-git-wins baseline");

    let bindings_before_dvm = store
      .get_file_bindings_by_profile_for_view(profile_id, true)
      .await
      .expect("load bindings");
    let baselines_before_dvm = store
      .get_file_baselines_by_profile(profile_id)
      .await
      .expect("load baselines");
    let mut git_dvm_map = HashMap::from([(
      dvm_git_path.to_string(),
      GitFileEntry {
        content_hash: git_v2_hash.clone(),
        bytes: png_git_v2.clone(),
        mime_type: "image/png".to_string(),
      },
    )]);
    let dvm_actions = reconcile_files(
      &mut git_dvm_map,
      &bindings_before_dvm,
      &baselines_before_dvm,
      SyncDirection::Bidirectional,
    );
    let dvm_action = dvm_actions
      .iter()
      .find(|a| matches!(a, FileReconcileAction::Conflict { repo_path, .. } if repo_path == dvm_git_path))
      .cloned()
      .expect("DeleteVsModify action for tombstoned binding");
    assert!(matches!(
      &dvm_action,
      FileReconcileAction::Conflict {
        conflict_type: ConflictType::DeleteVsModify,
        git_hash,
        myoxus_hash,
        baseline_hash,
        ..
      } if git_hash == &git_v2_hash && myoxus_hash.is_empty() && baseline_hash == &base_hash
    ));

    let dvm_draft = build_persistence_draft(PersistenceDraftInput {
      actions: &[],
      baseline_path_seeds: &[],
      post_run_planned_paths: &HashMap::new(),
      myoxus_docs: &[],
      existing_bindings: &[],
      git_files: &[],
      written_paths: &HashMap::new(),
      written_git_hashes: &HashMap::new(),
      updated_source_blob_keys: &HashMap::new(),
      file_actions: std::slice::from_ref(&dvm_action),
      existing_file_bindings: &bindings_before_dvm,
      prepared_documents: &[],
      imported_hashes: &HashMap::new(),
      prepared_source_blob_keys: &HashMap::new(),
      document_asset_writes: Vec::new(),
      blob_extracted_search_text: Vec::new(),
      primary_mode_updates: Vec::new(),
      profile: &profile,
      run_id,
    })
    .expect("build dvm persistence draft");
    let dvm_git_conflict = &dvm_draft.file_conflicts[0];
    assert_eq!(dvm_git_conflict.conflict_type, ConflictType::DeleteVsModify);
    assert_eq!(dvm_git_conflict.git_hash.as_deref(), Some(git_v2_hash.as_str()));
    assert_eq!(
      dvm_git_conflict.myoxus_hash, None,
      "missing myoxus_hash must persist as NULL"
    );
    assert_eq!(dvm_git_conflict.baseline_hash.as_deref(), Some(base_hash.as_str()));
    store
      .create_file_conflict(dvm_git_conflict)
      .await
      .expect("persist DeleteVsModify GitWins conflict");

    let git_repo = FileConflictGitRepo {
      files: HashMap::from([(dvm_git_path.to_string(), png_git_v2.clone())]),
    };
    let blob_ctx = ConflictResolutionContext {
      store: &store,
      profile: &profile,
      resolved_by: admin_id,
      blob_storage: Some(blob_storage.as_ref()),
      config: None,
      policy: None,
      locks: None,
      lock_redis: None,
    };
    resolve_file_conflict_with_prepared_git_repo(
      &blob_ctx,
      dvm_git_conflict,
      ConflictResolution::GitWins,
      Some(&git_repo),
      Some("2222222222222222222222222222222222222222"),
    )
    .await
    .expect("DeleteVsModify + GitWins must revive binding and promote blob");

    let revived = store
      .get_file_binding(dvm_git_binding_id)
      .await
      .expect("reload revived binding");
    assert!(!revived.tombstoned, "DeleteVsModify + GitWins must revive binding");
    assert_eq!(revived.content_hash, git_v2_hash);
    assert_eq!(
      revived.mime_type, "image/png",
      "DeleteVsModify + GitWins must persist freshly detected MIME instead of stale text/plain"
    );
    assert_eq!(revived.file_size, png_git_v2.len() as i64);
    let expected_dvm_blob_key = blob_key_for_content(profile_id, &git_v2_hash);
    assert_eq!(revived.blob_key, expected_dvm_blob_key);
    let blob_mime: String = sqlx::query_scalar("SELECT mime FROM blobs WHERE workspace_id = $1 AND key = $2")
      .bind(ws_id)
      .bind(&expected_dvm_blob_key)
      .fetch_one(&pool)
      .await
      .expect("blobs row registered");
    assert_eq!(blob_mime, "image/png");
    let remaining_promotions: i64 =
      sqlx::query_scalar("SELECT COUNT(*)::bigint FROM git_sync_blob_promotions WHERE profile_id = $1")
        .bind(profile_id)
        .fetch_one(&pool)
        .await
        .expect("check promotions");
    assert_eq!(remaining_promotions, 0);

    let bindings_after_dvm_git = store
      .get_file_bindings_by_profile_for_view(profile_id, true)
      .await
      .expect("reload bindings");
    let baselines_after_dvm_git = store
      .get_file_baselines_by_profile(profile_id)
      .await
      .expect("reload baselines");
    let mut git_after_dvm_git = HashMap::from([(
      dvm_git_path.to_string(),
      GitFileEntry {
        content_hash: git_v2_hash.clone(),
        bytes: png_git_v2.clone(),
        mime_type: "image/png".to_string(),
      },
    )]);
    let next_dvm_git = reconcile_files(
      &mut git_after_dvm_git,
      &bindings_after_dvm_git,
      &baselines_after_dvm_git,
      SyncDirection::Bidirectional,
    );
    assert!(
      next_dvm_git
        .iter()
        .any(|a| matches!(a, FileReconcileAction::NoChange { repo_path } if repo_path == dvm_git_path)),
      "DeleteVsModify + GitWins must converge to NoChange on next sync, got {next_dvm_git:?}"
    );

    // ── 4. DeleteVsModify (tombstoned binding) + MyoxusWins (keeps tombstone, updates baseline -> DeleteFromGit) ──
    let dvm_tomb_path = "assets/dvm-myoxus-wins-tombstoned.png";
    let dvm_tomb_binding_id = Uuid::new_v4();
    let dvm_tomb_blob_key = blob_key_for_repo_path(profile_id, dvm_tomb_path);
    sqlx::query(
      "INSERT INTO git_sync_file_bindings
         (id, profile_id, workspace_id, blob_key, repo_path, content_hash, mime_type, file_size, tombstoned)
       VALUES ($1, $2, $3, $4, $5, $6, 'image/png', 10, true)",
    )
    .bind(dvm_tomb_binding_id)
    .bind(profile_id)
    .bind(ws_id)
    .bind(&dvm_tomb_blob_key)
    .bind(dvm_tomb_path)
    .bind(&base_hash)
    .execute(&pool)
    .await
    .expect("seed tombstoned dvm-myoxus-wins binding");
    store
      .upsert_file_baseline(&GitSyncFileBaseline {
        id: Uuid::new_v4(),
        profile_id,
        blob_key: dvm_tomb_blob_key.clone(),
        repo_path: dvm_tomb_path.to_string(),
        content_hash: base_hash.clone(),
        commit_oid: Some("1111111111111111111111111111111111111111".to_string()),
        synced_at: chrono::Utc::now(),
      })
      .await
      .expect("seed dvm-myoxus-wins baseline");

    let dvm_tomb_conflict = GitSyncFileConflict {
      id: Uuid::new_v4(),
      profile_id,
      run_id,
      binding_id: Some(dvm_tomb_binding_id),
      blob_key: Some(dvm_tomb_blob_key.clone()),
      repo_path: dvm_tomb_path.to_string(),
      conflict_type: ConflictType::DeleteVsModify,
      resolution: ConflictResolution::Open,
      git_hash: Some(git_v2_hash.clone()),
      myoxus_hash: None,
      baseline_hash: Some(base_hash.clone()),
      created_at: chrono::Utc::now(),
      resolved_at: None,
      resolved_by: None,
    };
    store
      .create_file_conflict(&dvm_tomb_conflict)
      .await
      .expect("persist dvm-tomb conflict");
    resolve_file_conflict_with_prepared_git_repo(
      &no_mirror_ctx,
      &dvm_tomb_conflict,
      ConflictResolution::MyoxusWins,
      None,
      Some("3333333333333333333333333333333333333333"),
    )
    .await
    .expect("DeleteVsModify + MyoxusWins (tombstoned binding) must succeed without myoxus_hash");

    assert!(
      store
        .get_file_binding(dvm_tomb_binding_id)
        .await
        .expect("reload tombstoned binding")
        .tombstoned
    );
    let bindings_after_dvm_tomb = store
      .get_file_bindings_by_profile_for_view(profile_id, true)
      .await
      .expect("reload bindings");
    let baselines_after_dvm_tomb = store
      .get_file_baselines_by_profile(profile_id)
      .await
      .expect("reload baselines");
    let mut git_after_dvm_tomb = HashMap::from([(
      dvm_tomb_path.to_string(),
      GitFileEntry {
        content_hash: git_v2_hash.clone(),
        bytes: png_git_v2.clone(),
        mime_type: "image/png".to_string(),
      },
    )]);
    let next_dvm_tomb = reconcile_files(
      &mut git_after_dvm_tomb,
      &bindings_after_dvm_tomb,
      &baselines_after_dvm_tomb,
      SyncDirection::Bidirectional,
    );
    assert!(
      next_dvm_tomb.iter().any(|action| matches!(
        action,
        FileReconcileAction::DeleteFromGit { repo_path, blob_key }
          if repo_path == dvm_tomb_path && blob_key == &dvm_tomb_blob_key
      )),
      "DeleteVsModify + MyoxusWins (tombstoned) must plan DeleteFromGit on next sync, got {next_dvm_tomb:?}"
    );

    // ── 5. DeleteVsModify (hard-deleted/missing binding with surviving baseline) + MyoxusWins -> DeleteFromGit ──
    let dvm_missing_path = "assets/dvm-myoxus-wins-missing-binding.png";
    store
      .upsert_file_baseline(&GitSyncFileBaseline {
        id: Uuid::new_v4(),
        profile_id,
        blob_key: "orphan-prior-blob".to_string(),
        repo_path: dvm_missing_path.to_string(),
        content_hash: base_hash.clone(),
        commit_oid: Some("1111111111111111111111111111111111111111".to_string()),
        synced_at: chrono::Utc::now(),
      })
      .await
      .expect("seed surviving baseline without binding");

    // Verify reconciliation surfaces DeleteVsModify even without any binding row.
    let mut git_missing_before = HashMap::from([(
      dvm_missing_path.to_string(),
      GitFileEntry {
        content_hash: git_v3_hash.clone(),
        bytes: png_git_v3.clone(),
        mime_type: "image/png".to_string(),
      },
    )]);
    let baselines_for_missing = store
      .get_file_baselines_by_profile(profile_id)
      .await
      .expect("reload baselines");
    let missing_actions = reconcile_files(
      &mut git_missing_before,
      &bindings_after_dvm_tomb,
      &baselines_for_missing,
      SyncDirection::Bidirectional,
    );
    assert!(
      missing_actions.iter().any(|action| matches!(
        action,
        FileReconcileAction::Conflict {
          repo_path,
          conflict_type: ConflictType::DeleteVsModify,
          git_hash,
          myoxus_hash,
          baseline_hash,
        } if repo_path == dvm_missing_path
          && git_hash == &git_v3_hash
          && myoxus_hash.is_empty()
          && baseline_hash == &base_hash
      )),
      "missing binding with matching per-path baseline must emit DeleteVsModify, got {missing_actions:?}"
    );

    let dvm_missing_conflict = GitSyncFileConflict {
      id: Uuid::new_v4(),
      profile_id,
      run_id,
      binding_id: None,
      blob_key: None,
      repo_path: dvm_missing_path.to_string(),
      conflict_type: ConflictType::DeleteVsModify,
      resolution: ConflictResolution::Open,
      git_hash: Some(git_v3_hash.clone()),
      myoxus_hash: None,
      baseline_hash: Some(base_hash.clone()),
      created_at: chrono::Utc::now(),
      resolved_at: None,
      resolved_by: None,
    };
    store
      .create_file_conflict(&dvm_missing_conflict)
      .await
      .expect("persist missing-binding DeleteVsModify conflict");
    resolve_file_conflict_with_prepared_git_repo(
      &no_mirror_ctx,
      &dvm_missing_conflict,
      ConflictResolution::MyoxusWins,
      None,
      Some("4444444444444444444444444444444444444444"),
    )
    .await
    .expect("DeleteVsModify + MyoxusWins must succeed even when binding was hard-deleted");

    assert!(
      store
        .get_file_binding_by_profile_path(profile_id, dvm_missing_path)
        .await
        .expect("check missing binding")
        .is_none(),
      "DeleteVsModify + MyoxusWins must not fabricate a binding row when none existed"
    );
    let expected_fallback_blob_key = blob_key_for_content(profile_id, &git_v3_hash);
    let baselines_after_missing = store
      .get_file_baselines_by_profile(profile_id)
      .await
      .expect("reload baselines after missing-binding MyoxusWins");
    let updated_missing_baseline = baselines_after_missing
      .iter()
      .find(|b| b.repo_path == dvm_missing_path)
      .expect("updated missing-binding baseline");
    assert_eq!(updated_missing_baseline.content_hash, git_v3_hash);
    assert_eq!(updated_missing_baseline.blob_key, expected_fallback_blob_key);

    let mut git_missing_after = HashMap::from([(
      dvm_missing_path.to_string(),
      GitFileEntry {
        content_hash: git_v3_hash.clone(),
        bytes: png_git_v3.clone(),
        mime_type: "image/png".to_string(),
      },
    )]);
    let next_missing = reconcile_files(
      &mut git_missing_after,
      &bindings_after_dvm_tomb,
      &baselines_after_missing,
      SyncDirection::Bidirectional,
    );
    assert!(
      next_missing.iter().any(|action| matches!(
        action,
        FileReconcileAction::DeleteFromGit { repo_path, blob_key }
          if repo_path == dvm_missing_path && blob_key == &expected_fallback_blob_key
      )),
      "missing-binding DeleteVsModify + MyoxusWins must plan DeleteFromGit on next sync, got {next_missing:?}"
    );
  })
  .catch_unwind()
  .await;

  cleanup(&pool, ws_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}

#[tokio::test]
async fn git_wins_conflict_resolution_enforces_live_mime_policy_and_persists_detected_mime() {
  let (_, pool, auth_store) = helpers::setup_app().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let (ws_id, profile_id) = seed_profile(&pool, admin_id).await;
  helpers::create_workspace_root_doc(&pool, ws_id, admin_id).await;
  use futures_util::FutureExt;
  let outcome = std::panic::AssertUnwindSafe(async {
    use std::io::Write;

    use myoxus_api::config::GitSyncPolicyConfig;
    use myoxus_api::git_sync_engine::conflicts::{
      ConflictResolutionError, resolve_document_conflict_with_prepared_git_repo,
    };
    use myoxus_api::git_sync_engine::policy::resolve_git_sync_policy;
    use myoxus_domain::git_sync::{ConflictType, GitSyncBinding, GitSyncConflict, GitSyncSourceFormat};
    use sha2::{Digest, Sha256};
    use yjs::attachment_page::{AttachmentBlockSpec, build_attachment_page_yjs};

    let build_zip = |entries: &[(&str, &[u8])]| {
      let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
      let opts = zip::write::SimpleFileOptions::default();
      for (name, body) in entries {
        zip.start_file(*name, opts).expect("start zip entry");
        zip.write_all(body).expect("write zip entry");
      }
      zip.finish().expect("finish zip").into_inner()
    };

    let store = SqlxGitSyncStore::new(pool.clone());
    let profile = store.get_profile(profile_id).await.expect("load profile");
    let run_id = seed_run(&pool, profile_id).await;
    let blob_storage = Arc::new(FileConflictBlobStorage::default());

    let mut elf_bytes: Vec<u8> = vec![0u8; 64];
    elf_bytes[..8].copy_from_slice(&[0x7F, b'E', b'L', b'F', 0x02, 0x01, 0x01, 0x00]);
    elf_bytes[16] = 0x02; // ET_EXEC
    assert_eq!(
      myoxus_application::mime_policy::detect_mime(&elf_bytes, "banner.png", "").effective_mime,
      "application/x-executable"
    );
    let jpeg_bytes: Vec<u8> = vec![
      0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00, 0x01, 0x01, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00,
      0x00, 0xFF, 0xD9,
    ];
    let plain_zip_bytes = build_zip(&[("readme.txt", b"zipped content")]);
    let macro_docx_bytes = build_zip(&[
      ("[Content_Types].xml", b"<Types/>"),
      ("_rels/.rels", b"<Relationships/>"),
      ("word/document.xml", b"<w:document/>"),
      ("word/vbaProject.bin", b"VBA"),
    ]);
    let clean_docx_bytes = build_zip(&[
      ("[Content_Types].xml", b"<Types/>"),
      ("word/document.xml", b"<w:document/>"),
    ]);

    let strict_block_zip_and_docx = resolve_git_sync_policy(
      &GitSyncPolicyConfig::default(),
      &HashMap::from([
        (
          "git_sync.mime_validation_mode".to_string(),
          serde_json::json!("strict"),
        ),
        (
          "git_sync.mime_blocklist_admin".to_string(),
          serde_json::json!([
            "application/zip",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
          ]),
        ),
      ]),
    )
    .expect("resolve strict policy");

    // ── 1. FileConflict GitWins: strict MIME denial (both fail-closed None and live policy) + re-detected mime_type ──
    let file_path = "assets/banner.png";
    let file_binding_id = Uuid::new_v4();
    let old_file_blob_key = blob_key_for_repo_path(profile_id, file_path);
    sqlx::query(
      "INSERT INTO git_sync_file_bindings
         (id, profile_id, workspace_id, blob_key, repo_path, content_hash, mime_type, file_size, tombstoned)
       VALUES ($1, $2, $3, $4, $5, 'sha256:old-myoxus', 'image/png', 12, false)",
    )
    .bind(file_binding_id)
    .bind(profile_id)
    .bind(ws_id)
    .bind(&old_file_blob_key)
    .bind(file_path)
    .execute(&pool)
    .await
    .expect("seed file binding");
    let file_conflict = GitSyncFileConflict {
      id: Uuid::new_v4(),
      profile_id,
      run_id,
      binding_id: Some(file_binding_id),
      blob_key: Some(old_file_blob_key.clone()),
      repo_path: file_path.to_string(),
      conflict_type: ConflictType::BothModified,
      resolution: ConflictResolution::Open,
      git_hash: Some("sha256:git-new".to_string()),
      myoxus_hash: Some("sha256:old-myoxus".to_string()),
      baseline_hash: Some("sha256:base".to_string()),
      created_at: chrono::Utc::now(),
      resolved_at: None,
      resolved_by: None,
    };
    store
      .create_file_conflict(&file_conflict)
      .await
      .expect("seed file conflict");

    // 1a. Fail-closed (policy=None, config=None) rejects ELF masquerading as `.png`.
    let fail_closed_ctx = ConflictResolutionContext {
      store: &store,
      profile: &profile,
      resolved_by: admin_id,
      blob_storage: Some(blob_storage.as_ref()),
      config: None,
      policy: None,
      locks: None,
      lock_redis: None,
    };
    let elf_repo = FileConflictGitRepo {
      files: HashMap::from([(file_path.to_string(), elf_bytes.clone())]),
    };
    let elf_err = resolve_file_conflict_with_prepared_git_repo(
      &fail_closed_ctx,
      &file_conflict,
      ConflictResolution::GitWins,
      Some(&elf_repo),
      Some("aaaa"),
    )
    .await;
    assert!(
      matches!(elf_err, Err(ConflictResolutionError::Validation(ref msg)) if msg.contains("allowlist") || msg.contains("MIME")),
      "fail-closed file GitWins must reject ELF bytes, got {elf_err:?}"
    );
    assert!(
      blob_storage.blobs.lock().expect("lock").is_empty(),
      "denied file GitWins must not stage or promote any blob"
    );
    assert!(
      store.conflict_is_open(file_conflict.id, true).await.expect("check open"),
      "denied file conflict must remain Open"
    );

    // 1b. Live strict policy rejects blocklisted ZIP masquerading as `.png`.
    let strict_ctx = ConflictResolutionContext {
      store: &store,
      profile: &profile,
      resolved_by: admin_id,
      blob_storage: Some(blob_storage.as_ref()),
      config: None,
      policy: Some(&strict_block_zip_and_docx),
      locks: None,
      lock_redis: None,
    };
    let zip_repo = FileConflictGitRepo {
      files: HashMap::from([(file_path.to_string(), plain_zip_bytes.clone())]),
    };
    let zip_err = resolve_file_conflict_with_prepared_git_repo(
      &strict_ctx,
      &file_conflict,
      ConflictResolution::GitWins,
      Some(&zip_repo),
      Some("aaaa"),
    )
    .await;
    assert!(
      matches!(zip_err, Err(ConflictResolutionError::Validation(ref msg)) if msg.contains("blocklisted")),
      "live strict policy must deny blocklisted ZIP on file GitWins, got {zip_err:?}"
    );
    assert!(blob_storage.blobs.lock().expect("lock").is_empty());

    // 1c. Allowed JPEG bytes at `.png` path succeed and persist freshly re-detected `image/jpeg` (NOT stale `image/png`).
    let jpeg_repo = FileConflictGitRepo {
      files: HashMap::from([(file_path.to_string(), jpeg_bytes.clone())]),
    };
    resolve_file_conflict_with_prepared_git_repo(
      &strict_ctx,
      &file_conflict,
      ConflictResolution::GitWins,
      Some(&jpeg_repo),
      Some("bbbb"),
    )
    .await
    .expect("allowed JPEG bytes must resolve file GitWins");
    let updated_file_binding = store
      .get_file_binding(file_binding_id)
      .await
      .expect("reload updated file binding");
    assert_eq!(
      updated_file_binding.mime_type, "image/jpeg",
      "file GitWins must persist freshly detected MIME type instead of stale existing_binding.mime_type"
    );
    let persisted_file_blob_mime: String =
      sqlx::query_scalar("SELECT mime FROM blobs WHERE workspace_id = $1 AND key = $2")
        .bind(ws_id)
        .bind(&updated_file_binding.blob_key)
        .fetch_one(&pool)
        .await
        .expect("load file blobs row");
    assert_eq!(persisted_file_blob_mime, "image/jpeg");

    // ── 2. BinaryDocument GitWins: strict MIME denial + freshly re-detected `image/jpeg` persistence ──
    let bin_doc_id = Uuid::new_v4();
    let bin_path = "content/diagram.png";
    let init_blob_key = blob_key_for_content(profile_id, "0000000000000000");
    let init_yjs = build_attachment_page_yjs(
      "diagram",
      &AttachmentBlockSpec {
        source_id: &init_blob_key,
        name: "diagram.png",
        mime: "image/png",
        size: 16,
        embed: false,
        style: None,
      },
    );
    sqlx::query(
      "INSERT INTO docs (id, workspace_id, title, doc_kind, created_by, updated_by, created_at, updated_at)
       VALUES ($1, $2, 'diagram', 'content', $3, $3, now(), now())",
    )
    .bind(bin_doc_id)
    .bind(ws_id)
    .bind(admin_id)
    .execute(&pool)
    .await
    .expect("insert binary_document doc");
    sqlx::query(
      "INSERT INTO doc_snapshots (workspace_id, doc_id, payload, last_sequence, updated_at)
       VALUES ($1, $2, $3, 1, now())",
    )
    .bind(ws_id)
    .bind(bin_doc_id)
    .bind(&init_yjs)
    .execute(&pool)
    .await
    .expect("insert binary_document snapshot");

    let bin_binding = store
      .create_binding(&GitSyncBinding {
        id: Uuid::new_v4(),
        profile_id,
        workspace_id: ws_id,
        doc_id: bin_doc_id,
        sync_id: Uuid::new_v4(),
        repo_path: bin_path.to_string(),
        last_commit_oid: Some("1111".to_string()),
        content_hash: Some("sha256:old".to_string()),
        structure_hash: None,
        baseline_repo_path: Some(bin_path.to_string()),
        baseline_myoxus_path: Some(bin_path.to_string()),
        source_format: GitSyncSourceFormat::BinaryDocument,
        source_blob_key: Some(init_blob_key),
        tombstone: false,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
      })
      .await
      .expect("seed binary_document binding");
    let bin_conflict = store
      .create_conflict(&GitSyncConflict {
        id: Uuid::new_v4(),
        profile_id,
        binding_id: Some(bin_binding.id),
        doc_id: bin_doc_id,
        repo_path: bin_path.to_string(),
        conflict_type: ConflictType::BothModified,
        resolution: ConflictResolution::Open,
        base_content: None,
        myoxus_content: None,
        git_content: None,
        myoxus_repo_path: Some(bin_path.to_string()),
        git_repo_path: Some(bin_path.to_string()),
        baseline_repo_path: Some(bin_path.to_string()),
        myoxus_hash: Some("sha256:myoxus".to_string()),
        git_hash: Some("sha256:git".to_string()),
        source_format: GitSyncSourceFormat::BinaryDocument,
        created_at: chrono::Utc::now(),
        resolved_at: None,
        resolved_by: None,
      })
      .await
      .expect("seed binary_document conflict");

    let blob_count_before_bin = blob_storage.blobs.lock().expect("lock").len();
    let bin_zip_repo = FileConflictGitRepo {
      files: HashMap::from([(bin_path.to_string(), plain_zip_bytes.clone())]),
    };
    let bin_deny = resolve_document_conflict_with_prepared_git_repo(
      &strict_ctx,
      &bin_conflict,
      ConflictResolution::GitWins,
      None,
      Some(&bin_zip_repo),
      Some("cccc"),
    )
    .await;
    assert!(
      matches!(bin_deny, Err(ConflictResolutionError::Validation(ref msg)) if msg.contains("blocklisted")),
      "binary_document GitWins must deny blocklisted ZIP under live strict policy, got {bin_deny:?}"
    );
    assert_eq!(
      blob_storage.blobs.lock().expect("lock").len(),
      blob_count_before_bin,
      "denied binary_document GitWins must not stage or promote any blob"
    );
    assert!(
      store.conflict_is_open(bin_conflict.id, false).await.expect("check open"),
      "denied binary_document conflict must stay Open"
    );

    // Allowed JPEG bytes at `content/diagram.png` persist freshly detected `image/jpeg`.
    let bin_jpeg_repo = FileConflictGitRepo {
      files: HashMap::from([(bin_path.to_string(), jpeg_bytes.clone())]),
    };
    resolve_document_conflict_with_prepared_git_repo(
      &strict_ctx,
      &bin_conflict,
      ConflictResolution::GitWins,
      None,
      Some(&bin_jpeg_repo),
      Some("dddd"),
    )
    .await
    .expect("allowed JPEG bytes must resolve binary_document GitWins");
    let jpeg_hash = hex::encode(Sha256::digest(&jpeg_bytes));
    let expected_bin_blob_key = blob_key_for_content(profile_id, &jpeg_hash);
    let persisted_bin_mime: String = sqlx::query_scalar("SELECT mime FROM blobs WHERE workspace_id = $1 AND key = $2")
      .bind(ws_id)
      .bind(&expected_bin_blob_key)
      .fetch_one(&pool)
      .await
      .expect("load binary_document blobs row");
    assert_eq!(
      persisted_bin_mime, "image/jpeg",
      "binary_document GitWins must persist freshly detected MIME type"
    );

    // ── 3. Office (`.docx`) GitWins: strict MIME denial for macro-enabled `.docm` and blocklisted `.docx` ──
    let office_doc_id = Uuid::new_v4();
    let office_path = "content/spec.docx";
    sqlx::query(
      "INSERT INTO docs (id, workspace_id, title, doc_kind, created_by, updated_by, created_at, updated_at)
       VALUES ($1, $2, 'spec', 'content', $3, $3, now(), now())",
    )
    .bind(office_doc_id)
    .bind(ws_id)
    .bind(admin_id)
    .execute(&pool)
    .await
    .expect("insert office doc");
    let office_binding = store
      .create_binding(&GitSyncBinding {
        id: Uuid::new_v4(),
        profile_id,
        workspace_id: ws_id,
        doc_id: office_doc_id,
        sync_id: Uuid::new_v4(),
        repo_path: office_path.to_string(),
        last_commit_oid: Some("1111".to_string()),
        content_hash: Some("sha256:old-office".to_string()),
        structure_hash: None,
        baseline_repo_path: Some(office_path.to_string()),
        baseline_myoxus_path: Some(office_path.to_string()),
        source_format: GitSyncSourceFormat::Docx,
        source_blob_key: None,
        tombstone: false,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
      })
      .await
      .expect("seed office binding");
    let office_conflict = store
      .create_conflict(&GitSyncConflict {
        id: Uuid::new_v4(),
        profile_id,
        binding_id: Some(office_binding.id),
        doc_id: office_doc_id,
        repo_path: office_path.to_string(),
        conflict_type: ConflictType::BothModified,
        resolution: ConflictResolution::Open,
        base_content: None,
        myoxus_content: None,
        git_content: None,
        myoxus_repo_path: Some(office_path.to_string()),
        git_repo_path: Some(office_path.to_string()),
        baseline_repo_path: Some(office_path.to_string()),
        myoxus_hash: Some("sha256:myoxus-office".to_string()),
        git_hash: Some("sha256:git-office".to_string()),
        source_format: GitSyncSourceFormat::Docx,
        created_at: chrono::Utc::now(),
        resolved_at: None,
        resolved_by: None,
      })
      .await
      .expect("seed office conflict");

    // 3a. Fail-closed strict default denies macro-enabled `.docm` masquerading as `.docx`.
    let macro_docx_repo = FileConflictGitRepo {
      files: HashMap::from([(office_path.to_string(), macro_docx_bytes)]),
    };
    let macro_err = resolve_document_conflict_with_prepared_git_repo(
      &fail_closed_ctx,
      &office_conflict,
      ConflictResolution::GitWins,
      None,
      Some(&macro_docx_repo),
      Some("eeee"),
    )
    .await;
    assert!(
      matches!(macro_err, Err(ConflictResolutionError::Validation(ref msg)) if msg.contains("macroEnabled.12")),
      "Office GitWins must fail closed on macro-enabled .docm disguised as .docx, got {macro_err:?}"
    );
    assert!(
      store
        .conflict_is_open(office_conflict.id, false)
        .await
        .expect("check open")
    );

    // 3b. Live strict policy blocklisting `.docx` rejects even a clean OOXML `.docx` before conversion.
    let clean_docx_repo = FileConflictGitRepo {
      files: HashMap::from([(office_path.to_string(), clean_docx_bytes)]),
    };
    let docx_block_err = resolve_document_conflict_with_prepared_git_repo(
      &strict_ctx,
      &office_conflict,
      ConflictResolution::GitWins,
      None,
      Some(&clean_docx_repo),
      Some("ffff"),
    )
    .await;
    assert!(
      matches!(docx_block_err, Err(ConflictResolutionError::Validation(ref msg)) if msg.contains("blocklisted")),
      "Office GitWins must deny blocklisted .docx under live strict policy, got {docx_block_err:?}"
    );
    assert!(
      store
        .conflict_is_open(office_conflict.id, false)
        .await
        .expect("check open"),
      "denied Office conflict must stay Open"
    );
  })
  .catch_unwind()
  .await;

  cleanup(&pool, ws_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}

#[tokio::test]
async fn overlapping_blob_promotions_transfer_ownership_and_reclaim_without_leak() {
  let (_, pool, auth_store) = helpers::setup_app().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let (ws_id, profile_id) = seed_profile(&pool, admin_id).await;
  use futures_util::FutureExt;
  let outcome = std::panic::AssertUnwindSafe(async {
    use myoxus_api::git_sync_engine::executor::{BlobPromotionRequest, promote_blob_durable};
    use myoxus_api::git_sync_engine::runner::{RunnerConfig, reconcile_stale_running_runs};
    use sha2::{Digest, Sha256};

    let store = SqlxGitSyncStore::new(pool.clone());
    let storage = FileConflictBlobStorage::default();
    let runner_config = RunnerConfig::default();
    let locks = myoxus_api::git_sync_engine::locking::new_locks();

    // Part A: Crash recovery in `created_at` order across overlapping P1 (`newly_promoted = true`)
    // and P2 (`newly_promoted = false`) sharing `final_key`.
    let recovery_bytes = b"\x89PNG\r\n\x1a\noverlapping-recovery-ownership-transfer".to_vec();
    let recovery_hash = hex::encode(Sha256::digest(&recovery_bytes));
    let p1 = promote_blob_durable(BlobPromotionRequest {
      blob_storage: &storage,
      workspace_id: ws_id,
      profile_id,
      repo_path: "assets/overlap-a.png",
      content_hash: &recovery_hash,
      bytes: &recovery_bytes,
      mime_type: "image/png",
      blob_key_override: None,
      promotion_context: Some((&store, None)),
    })
    .await
    .expect("promote P1");
    let p2 = promote_blob_durable(BlobPromotionRequest {
      blob_storage: &storage,
      workspace_id: ws_id,
      profile_id,
      repo_path: "assets/overlap-b.png",
      content_hash: &recovery_hash,
      bytes: &recovery_bytes,
      mime_type: "image/png",
      blob_key_override: None,
      promotion_context: Some((&store, None)),
    })
    .await
    .expect("promote P2");
    let p1_id = p1.promotion_id.expect("P1 promotion_id");
    let p2_id = p2.promotion_id.expect("P2 promotion_id");
    assert_eq!(p1.storage_key, p2.storage_key);
    assert!(p1.newly_promoted);
    assert!(!p2.newly_promoted);

    // Order P1 strictly earlier than P2 past the recovery cutoff so recovery
    // processes P1 first (transfers ownership to P2 without deleting final_key)
    // and then P2 (deletes final_key cleanly).
    sqlx::query("UPDATE git_sync_blob_promotions SET created_at = now() - interval '3 hours' WHERE id = $1")
      .bind(p1_id)
      .execute(&pool)
      .await
      .expect("backdate P1");
    sqlx::query("UPDATE git_sync_blob_promotions SET created_at = now() - interval '2 hours' WHERE id = $1")
      .bind(p2_id)
      .execute(&pool)
      .await
      .expect("backdate P2");

    reconcile_stale_running_runs(&pool, &runner_config, &locks, &storage).await;

    assert!(
      storage.get(&p1.storage_key).is_none(),
      "overlapping recovery must delete final_key once P2 reclaims transferred ownership"
    );
    assert!(
      storage.blobs.lock().expect("blob lock").is_empty(),
      "overlapping recovery must leave zero leaked stage or final bytes"
    );
    let remaining_ledger_a: i64 =
      sqlx::query_scalar("SELECT COUNT(*)::bigint FROM git_sync_blob_promotions WHERE profile_id = $1")
        .bind(profile_id)
        .fetch_one(&pool)
        .await
        .expect("count remaining ledger rows");
    assert_eq!(
      remaining_ledger_a, 0,
      "overlapping recovery must leave zero ledger rows"
    );

    // Part B: Live sibling rollback via `cleanup_file_promotions(..., false)`:
    // P3 (`newly_promoted = true`) rolls back first, transferring DB ownership to
    // P4 (`newly_promoted = false` in memory), then P4 rolls back and deletes final_key.
    let rollback_bytes = b"\x89PNG\r\n\x1a\noverlapping-rollback-ownership-transfer".to_vec();
    let rollback_hash = hex::encode(Sha256::digest(&rollback_bytes));
    let p3 = promote_blob_durable(BlobPromotionRequest {
      blob_storage: &storage,
      workspace_id: ws_id,
      profile_id,
      repo_path: "assets/overlap-c.png",
      content_hash: &rollback_hash,
      bytes: &rollback_bytes,
      mime_type: "image/png",
      blob_key_override: None,
      promotion_context: Some((&store, None)),
    })
    .await
    .expect("promote P3");
    let p4 = promote_blob_durable(BlobPromotionRequest {
      blob_storage: &storage,
      workspace_id: ws_id,
      profile_id,
      repo_path: "assets/overlap-d.png",
      content_hash: &rollback_hash,
      bytes: &rollback_bytes,
      mime_type: "image/png",
      blob_key_override: None,
      promotion_context: Some((&store, None)),
    })
    .await
    .expect("promote P4");
    let p4_id = p4.promotion_id.expect("P4 promotion_id");
    assert!(p3.newly_promoted);
    assert!(!p4.newly_promoted);

    cleanup_file_promotions(&store, &storage, std::slice::from_ref(&p3), false)
      .await
      .expect("rollback P3");
    assert_eq!(
      storage.get(&p3.storage_key).as_deref(),
      Some(rollback_bytes.as_slice()),
      "rolling back P3 must preserve final_key while P4 is still uncommitted"
    );
    let p4_db_owner: Option<bool> =
      sqlx::query_scalar("SELECT newly_promoted FROM git_sync_blob_promotions WHERE id = $1")
        .bind(p4_id)
        .fetch_one(&pool)
        .await
        .expect("check transferred ownership on P4");
    assert_eq!(
      p4_db_owner,
      Some(true),
      "rolling back P3 must transfer newly_promoted = true to sibling P4"
    );

    cleanup_file_promotions(&store, &storage, std::slice::from_ref(&p4), false)
      .await
      .expect("rollback P4 with transferred DB ownership");
    assert!(
      storage.get(&p4.storage_key).is_none(),
      "rolling back P4 must delete final_key even though in-memory p4.newly_promoted was false"
    );
    assert!(
      storage.blobs.lock().expect("blob lock").is_empty(),
      "live overlapping rollback must leave zero leaked bytes"
    );
    let remaining_ledger_b: i64 =
      sqlx::query_scalar("SELECT COUNT(*)::bigint FROM git_sync_blob_promotions WHERE profile_id = $1")
        .bind(profile_id)
        .fetch_one(&pool)
        .await
        .expect("count remaining ledger rows");
    assert_eq!(
      remaining_ledger_b, 0,
      "live overlapping rollback must leave zero ledger rows"
    );
  })
  .catch_unwind()
  .await;

  cleanup(&pool, ws_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}

#[tokio::test]
async fn reclaim_uncommitted_blob_promotion_causes_stalled_conflict_commit_to_fail_closed() {
  let (_, pool, auth_store) = helpers::setup_app().await;
  let (admin_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let (ws_id, profile_id) = seed_profile(&pool, admin_id).await;
  use futures_util::FutureExt;
  let outcome = std::panic::AssertUnwindSafe(async {
    use myoxus_api::git_sync_engine::executor::{BlobPromotionRequest, promote_blob_durable};
    use myoxus_domain::git_sync::{ConflictType, GitSyncFileBaseline, GitSyncFileBinding};
    use myoxus_infrastructure::git_sync::{GitSyncStoreError, ResolvedFileConflictCommit};
    use sha2::{Digest, Sha256};

    let store = SqlxGitSyncStore::new(pool.clone());
    let storage = FileConflictBlobStorage::default();
    let run_id = seed_run(&pool, profile_id).await;

    let repo_path = "assets/stalled-conflict.png";
    let old_binding_id = Uuid::new_v4();
    let old_blob_key = blob_key_for_repo_path(profile_id, repo_path);
    sqlx::query(
      "INSERT INTO git_sync_file_bindings
         (id, profile_id, workspace_id, blob_key, repo_path, content_hash, mime_type, file_size, tombstoned)
       VALUES ($1, $2, $3, $4, $5, 'sha256:old-myoxus', 'image/png', 16, false)",
    )
    .bind(old_binding_id)
    .bind(profile_id)
    .bind(ws_id)
    .bind(&old_blob_key)
    .bind(repo_path)
    .execute(&pool)
    .await
    .expect("seed file binding");

    let conflict = GitSyncFileConflict {
      id: Uuid::new_v4(),
      profile_id,
      run_id,
      binding_id: Some(old_binding_id),
      blob_key: Some(old_blob_key.clone()),
      repo_path: repo_path.to_string(),
      conflict_type: ConflictType::BothModified,
      resolution: ConflictResolution::Open,
      git_hash: Some("sha256:git-side".to_string()),
      myoxus_hash: Some("sha256:old-myoxus".to_string()),
      baseline_hash: Some("sha256:base".to_string()),
      created_at: chrono::Utc::now(),
      resolved_at: None,
      resolved_by: None,
    };
    store
      .create_file_conflict(&conflict)
      .await
      .expect("create open file conflict");

    let resolved_bytes = b"\x89PNG\r\n\x1a\nstalled-conflict-git-wins-payload".to_vec();
    let resolved_hash = hex::encode(Sha256::digest(&resolved_bytes));
    let promoted = promote_blob_durable(BlobPromotionRequest {
      blob_storage: &storage,
      workspace_id: ws_id,
      profile_id,
      repo_path,
      content_hash: &resolved_hash,
      bytes: &resolved_bytes,
      mime_type: "image/png",
      blob_key_override: None,
      promotion_context: Some((&store, None)),
    })
    .await
    .expect("promote conflict blob");
    let promo_id = promoted.promotion_id.expect("promotion_id");

    // Atomic reclamation removes both physical final object and ledger row in one tx.
    let reclaimed = store
      .reclaim_uncommitted_blob_promotion(&storage, promo_id, &promoted.storage_key)
      .await
      .expect("reclaim uncommitted promotion");
    assert_eq!(
      reclaimed,
      myoxus_infrastructure::git_sync::ReclaimBlobPromotionOutcome::Reclaimed,
      "first atomic reclamation must return Reclaimed"
    );
    assert!(
      storage.get(&promoted.storage_key).is_none(),
      "reclaim_uncommitted_blob_promotion must delete unreferenced final_key"
    );
    let ledger_exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM git_sync_blob_promotions WHERE id = $1)")
      .bind(promo_id)
      .fetch_one(&pool)
      .await
      .expect("check ledger deleted");
    assert!(
      !ledger_exists,
      "reclaim_uncommitted_blob_promotion must delete ledger row atomically with object deletion"
    );
    let reclaimed_again = store
      .reclaim_uncommitted_blob_promotion(&storage, promo_id, &promoted.storage_key)
      .await
      .expect("idempotent second reclaim");
    assert_eq!(
      reclaimed_again,
      myoxus_infrastructure::git_sync::ReclaimBlobPromotionOutcome::Missing,
      "second reclaim of absent row must return Missing"
    );

    // A stalled `commit_resolved_file_conflict` referencing the reclaimed `promo_id`
    // must fail closed (`GitSyncStoreError::Validation`) instead of committing dangling
    // `blobs` / `git_sync_file_bindings` metadata.
    let now = chrono::Utc::now();
    let stalled_err = store
      .commit_resolved_file_conflict(ResolvedFileConflictCommit {
        workspace_id: ws_id,
        profile_id,
        conflict_id: conflict.id,
        resolution: ConflictResolution::GitWins,
        resolved_by: admin_id,
        binding: Some(GitSyncFileBinding {
          id: old_binding_id,
          profile_id,
          workspace_id: ws_id,
          blob_key: promoted.blob_key.clone(),
          repo_path: repo_path.to_string(),
          content_hash: resolved_hash.clone(),
          mime_type: "image/png".to_string(),
          file_size: resolved_bytes.len() as i64,
          tombstoned: false,
          created_at: now,
          updated_at: now,
        }),
        baseline: Some(GitSyncFileBaseline {
          id: Uuid::new_v4(),
          profile_id,
          blob_key: promoted.blob_key.clone(),
          repo_path: repo_path.to_string(),
          content_hash: resolved_hash.clone(),
          commit_oid: Some("1234567890abcdef1234567890abcdef12345678".to_string()),
          synced_at: now,
        }),
        delete_baseline_repo_path: None,
        register_blob_metadata: true,
        promotion_ids: vec![promo_id],
      })
      .await
      .expect_err("stalled commit referencing reclaimed promotion_id must fail closed");
    assert!(
      matches!(&stalled_err, GitSyncStoreError::Validation(msg) if msg.contains("prepared conflict blob promotion")),
      "expected Validation error for missing reclaimed promotion row, got {stalled_err:?}"
    );

    // Confirm atomic rollback: no dangling `blobs` row, binding unchanged, conflict still Open.
    let dangling_blob_exists: bool =
      sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM blobs WHERE workspace_id = $1 AND key = $2)")
        .bind(ws_id)
        .bind(&promoted.blob_key)
        .fetch_one(&pool)
        .await
        .expect("check no dangling blobs row");
    assert!(!dangling_blob_exists, "failed commit must not leave dangling blobs row");
    let surviving_binding = store
      .get_file_binding(old_binding_id)
      .await
      .expect("reload original binding");
    assert_eq!(
      surviving_binding.blob_key, old_blob_key,
      "failed commit must not mutate file binding to deleted blob_key"
    );
    assert!(
      store.conflict_is_open(conflict.id, true).await.expect("check open"),
      "failed commit must leave file conflict Open"
    );

    // Also verify `reclaim_uncommitted_blob_promotion` returns Ok(false) without
    // touching storage or deleting the row once `db_committed = true`.
    let committed_bytes = b"\x89PNG\r\n\x1a\nalready-committed-conflict-payload".to_vec();
    let committed_hash = hex::encode(Sha256::digest(&committed_bytes));
    let committed = promote_blob_durable(BlobPromotionRequest {
      blob_storage: &storage,
      workspace_id: ws_id,
      profile_id,
      repo_path: "assets/committed-guard.png",
      content_hash: &committed_hash,
      bytes: &committed_bytes,
      mime_type: "image/png",
      blob_key_override: None,
      promotion_context: Some((&store, None)),
    })
    .await
    .expect("promote committed guard blob");
    let committed_id = committed.promotion_id.expect("committed promotion_id");
    sqlx::query("UPDATE git_sync_blob_promotions SET db_committed = true WHERE id = $1")
      .bind(committed_id)
      .execute(&pool)
      .await
      .expect("mark committed");
    let skipped = store
      .reclaim_uncommitted_blob_promotion(&storage, committed_id, &committed.storage_key)
      .await
      .expect("reclaim skips committed row");
    assert_eq!(
      skipped,
      myoxus_infrastructure::git_sync::ReclaimBlobPromotionOutcome::AlreadyCommitted,
      "reclaim must return AlreadyCommitted for db_committed = true"
    );
    assert_eq!(
      storage.get(&committed.storage_key).as_deref(),
      Some(committed_bytes.as_slice()),
      "reclaim must preserve committed physical blob"
    );
    let committed_row_still_exists: bool =
      sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM git_sync_blob_promotions WHERE id = $1)")
        .bind(committed_id)
        .fetch_one(&pool)
        .await
        .expect("check committed ledger row preserved");
    assert!(
      committed_row_still_exists,
      "reclaim must leave committed row for committed stage cleanup"
    );

    // Also verify missing-ledger fallback (e.g., concurrent profile cascade):
    // when a newly_promoted file's ledger row was already deleted, `cleanup_file_promotions(..., false)`
    // falls back to `cleanup_unreferenced_blob_object` so the unreferenced bytes do not leak.
    let cascaded_bytes = b"\x89PNG\r\n\x1a\ncascaded-ledger-fallback-payload".to_vec();
    let cascaded_hash = hex::encode(Sha256::digest(&cascaded_bytes));
    let cascaded = promote_blob_durable(BlobPromotionRequest {
      blob_storage: &storage,
      workspace_id: ws_id,
      profile_id,
      repo_path: "assets/cascaded-fallback.png",
      content_hash: &cascaded_hash,
      bytes: &cascaded_bytes,
      mime_type: "image/png",
      blob_key_override: None,
      promotion_context: Some((&store, None)),
    })
    .await
    .expect("promote cascaded fallback blob");
    let cascaded_id = cascaded.promotion_id.expect("cascaded promotion_id");
    assert!(cascaded.newly_promoted);
    sqlx::query("DELETE FROM git_sync_blob_promotions WHERE id = $1")
      .bind(cascaded_id)
      .execute(&pool)
      .await
      .expect("simulate profile cascade removing ledger row");
    myoxus_api::git_sync_engine::executor::cleanup_file_promotions(
      &store,
      &storage,
      std::slice::from_ref(&cascaded),
      false,
    )
    .await
    .expect("cleanup_file_promotions handles missing ledger fallback");
    assert!(
      storage.get(&cascaded.storage_key).is_none(),
      "missing ledger fallback must delete unreferenced newly_promoted blob"
    );
  })
  .catch_unwind()
  .await;

  cleanup(&pool, ws_id, admin_id).await;
  helpers::cleanup_users(&pool, &[admin_id]).await;
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}
