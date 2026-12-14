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

  // Insert a file baseline
  sqlx::query(
    "INSERT INTO git_sync_file_baselines (id, profile_id, blob_key, content_hash, commit_oid)
     VALUES ($1, $2, $3, $4, $5)",
  )
  .bind(baseline_id)
  .bind(profile_id)
  .bind(blob_key)
  .bind("sha256:initial")
  .bind("abc123def")
  .execute(&pool)
  .await
  .expect("insert file baseline");

  // Read back
  let rows: Vec<sqlx::postgres::PgRow> =
    sqlx::query("SELECT id, blob_key, content_hash, commit_oid FROM git_sync_file_baselines WHERE profile_id = $1")
      .bind(profile_id)
      .fetch_all(&pool)
      .await
      .expect("read file baselines");

  assert_eq!(rows.len(), 1, "exactly one file baseline must exist");
  assert_eq!(rows[0].get::<String, _>("content_hash"), "sha256:initial");
  assert_eq!(
    rows[0].get::<Option<String>, _>("commit_oid"),
    Some("abc123def".to_string())
  );

  // Upsert with a new content_hash (ON CONFLICT profile_id, blob_key)
  sqlx::query(
    "INSERT INTO git_sync_file_baselines (id, profile_id, blob_key, content_hash, commit_oid)
     VALUES ($1, $2, $3, $4, $5)
     ON CONFLICT (profile_id, blob_key) DO UPDATE SET
       content_hash = EXCLUDED.content_hash,
       commit_oid = EXCLUDED.commit_oid,
       synced_at = now()",
  )
  .bind(Uuid::new_v4()) // new id (ignored on conflict)
  .bind(profile_id)
  .bind(blob_key)
  .bind("sha256:updated")
  .bind("def456ghi")
  .execute(&pool)
  .await
  .expect("upsert file baseline");

  // Verify the hash is updated
  let updated_hash: String =
    sqlx::query_scalar("SELECT content_hash FROM git_sync_file_baselines WHERE profile_id = $1 AND blob_key = $2")
      .bind(profile_id)
      .bind(blob_key)
      .fetch_one(&pool)
      .await
      .expect("read updated baseline");
  assert_eq!(
    updated_hash, "sha256:updated",
    "content_hash must be updated after upsert"
  );

  // Delete it
  let deleted = sqlx::query("DELETE FROM git_sync_file_baselines WHERE profile_id = $1 AND blob_key = $2")
    .bind(profile_id)
    .bind(blob_key)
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
  let baseline_hash: String =
    sqlx::query_scalar("SELECT content_hash FROM git_sync_file_baselines WHERE profile_id = $1 AND blob_key = $2")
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
       (id, profile_id, blob_key, content_hash, commit_oid, synced_at)
     VALUES ($1, $2, $3, 'sha256:base', '000000', now())",
    )
    .bind(Uuid::new_v4())
    .bind(profile_id)
    .bind(&old_blob_key)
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
    let baseline_hash: String =
      sqlx::query_scalar("SELECT content_hash FROM git_sync_file_baselines WHERE profile_id = $1 AND blob_key = $2")
        .bind(profile_id)
        .bind(&expected_blob_key)
        .fetch_one(&pool)
        .await
        .expect("fetch updated file baseline");
    assert_eq!(baseline_hash, actual_hash);
    let old_baseline: Option<String> =
      sqlx::query_scalar("SELECT content_hash FROM git_sync_file_baselines WHERE profile_id = $1 AND blob_key = $2")
        .bind(profile_id)
        .bind(&old_blob_key)
        .fetch_optional(&pool)
        .await
        .expect("check obsolete baseline deletion");
    assert!(
      old_baseline.is_none(),
      "obsolete baseline row for replaced blob_key must be deleted"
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
    ConflictResolutionError, resolve_document_conflict, resolve_file_conflict,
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

    // Pass the bare `file://` URL on the resolution profile so `resolve_file_conflict`
    // and `resolve_document_conflict` dial the real bare Git remote directly through
    // production `prepare_git_repo_for_resolution` -> `Git2Adapter::with_config(...)`.
    let mut resolution_profile = profile.clone();
    resolution_profile.repo_url = bare_url.clone();
    let ctx = ConflictResolutionContext {
      store: &store,
      profile: &resolution_profile,
      resolved_by: admin_id,
      blob_storage: Some(blob_storage.as_ref()),
      config: Some(&resolution_config),
      policy: Some(&policy),
      locks: Some(&locks),
      lock_redis: Some(&recording_redis),
    };

    // Concurrent distributed lock on lock_redis -> BOTH resolvers fail with ConflictResolutionError::Busy.
    let foreign_locks = locking::new_locks();
    let held_guard = locking::acquire(&foreign_locks, profile.id, &recording_redis, 60)
      .await
      .expect("acquire concurrent distributed lock");
    let busy_file = resolve_file_conflict(&ctx, &file_conflict, ConflictResolution::GitWins).await;
    assert!(
      matches!(busy_file, Err(ConflictResolutionError::Busy(_))),
      "concurrent lock must reject file resolution with Busy, got {busy_file:?}"
    );
    let busy_doc = resolve_document_conflict(&ctx, &doc_conflict, ConflictResolution::GitWins, None).await;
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

    // Resolve file conflict (GitWins) through real Git2Adapter on cold mirror.
    resolve_file_conflict(&ctx, &file_conflict, ConflictResolution::GitWins)
      .await
      .expect("resolve file conflict via real Git2Adapter");
    wait_for_lock_release(&recording_redis, &lock_key).await;

    assert!(
      acquired_keys.lock().expect("acquired").iter().any(|k| k == &lock_key),
      "resolve_file_conflict must acquire distributed lock on lock_redis"
    );
    assert!(
      mirror_path.join(".git").exists(),
      "resolve_file_conflict must materialize cold mirror via staging"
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

    let old_baseline_present: Option<String> =
      sqlx::query_scalar("SELECT content_hash FROM git_sync_file_baselines WHERE profile_id = $1 AND blob_key = $2")
        .bind(profile.id)
        .bind(&old_file_blob_key)
        .fetch_optional(&pool)
        .await
        .expect("check obsolete baseline cleanup");
    assert!(
      old_baseline_present.is_none(),
      "obsolete git_sync_file_baselines row must be removed when blob_key changes"
    );
    let new_baseline_hash: String =
      sqlx::query_scalar("SELECT content_hash FROM git_sync_file_baselines WHERE profile_id = $1 AND blob_key = $2")
        .bind(profile.id)
        .bind(&expected_png_blob_key)
        .fetch_one(&pool)
        .await
        .expect("new file baseline");
    assert_eq!(new_baseline_hash, png_v2_hash);

    // Delete mirror again to prove resolve_document_conflict also materializes cold mirrors.
    std::fs::remove_dir_all(&mirror_path).expect("remove mirror before doc resolution");
    acquired_keys.lock().expect("clear acquired").clear();

    resolve_document_conflict(&ctx, &doc_conflict, ConflictResolution::GitWins, None)
      .await
      .expect("resolve BinaryDocument conflict via real Git2Adapter");
    wait_for_lock_release(&recording_redis, &lock_key).await;

    assert!(
      acquired_keys.lock().expect("acquired").iter().any(|k| k == &lock_key),
      "resolve_document_conflict must acquire distributed lock on lock_redis"
    );
    assert!(
      mirror_path.join(".git").exists(),
      "resolve_document_conflict must materialize cold mirror via staging"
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
