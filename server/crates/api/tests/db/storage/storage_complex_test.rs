//! Integration tests for complex blob storage scenarios (multipart, range requests, redirects).
use crate::helpers;

use axum::{body::Body, http::Request};
use bytes::Bytes;
use http_body_util::BodyExt;
use myoxus_api::{build_router_for_integration_tests as build_router, config::AppConfig, state::ApiState};
use myoxus_application::admin::AdminService;
use myoxus_application::auth::AuthService;
use myoxus_application::doc::DocService;
use myoxus_application::ports::blob::BlobStatus;
use myoxus_application::ports::blob_service::BlobService;
use myoxus_application::workspace::WorkspaceService;
use myoxus_infrastructure::admin::SqlxAdminStore;
use myoxus_infrastructure::auth::SqlxAuthStore;
use myoxus_infrastructure::blob::SqlxBlobStore;
use myoxus_infrastructure::doc::SqlxDocStore;
use myoxus_infrastructure::storage::StorageAdapter;
use myoxus_infrastructure::workspace::SqlxWorkspaceStore;
use sqlx::PgPool;
use std::sync::Arc;
use tower::ServiceExt;

async fn setup_app() -> (axum::Router, Arc<ApiState>, PgPool) {
  let pool = helpers::setup_pool().await;

  let config = AppConfig::load().expect("AppConfig::load failed");
  let auth_store = Arc::new(SqlxAuthStore::from_pool(pool.clone()));
  let workspace_store = Arc::new(SqlxWorkspaceStore::new(
    pool.clone(),
    crate::helpers::database_starter_catalog(),
  ));
  let admin_store = Arc::new(SqlxAdminStore::new(pool.clone()));
  let doc_store = Arc::new(SqlxDocStore::new(pool.clone()));
  let blob_store = Arc::new(SqlxBlobStore::new(pool.clone()));

  let storage = Arc::new(StorageAdapter::new_fs("./test-storage").expect("StorageAdapter::new_fs failed"));

  let auth_service = AuthService::new(
    auth_store,
    Arc::new(myoxus_infrastructure::mail::LogMailAdapter),
    storage.clone(),
    3600,
    3600,
  );
  let workspace_service = WorkspaceService::new(workspace_store);
  let admin_service = AdminService::new(admin_store);
  let doc_service = DocService::new(doc_store);
  let blob_service = Arc::new(BlobService::new(
    blob_store,
    storage.clone(),
    "test-sign-key".to_string(),
  ));

  let state = Arc::new(ApiState::with_services(
    config,
    auth_service,
    workspace_service,
    admin_service,
    doc_service,
    blob_service,
    storage,
  ));
  (build_router((*state).clone()), state, pool)
}

#[tokio::test]
// INV: blob upload creates a metadata row; download returns the correct bytes; HMAC presign URL resolves
async fn inv_blob_lifecycle_hmac_and_status_correct() {
  let (_app, state, pool) = setup_app().await;

  // 1. Setup User and Workspace
  let admin = state
    .auth()
    .store
    .fulfill_user("storage_admin@example.com", Some("Storage Admin"), None)
    .await
    .expect("test setup");
  let ws = state
    .workspace()
    .create_workspace(admin.id, None, None)
    .await
    .expect("create_workspace failed");
  let ws_id = ws.id;

  let blob_key = "test-file.txt";
  let content = Bytes::from("Hello Hardened Storage");
  let mime = "text/plain";

  // 2. Initialize Metadata
  let meta = state
    .blob()
    .initialize_upload(ws_id, blob_key, content.len() as u64, mime)
    .await
    .expect("test setup");
  assert_eq!(meta.status, BlobStatus::Pending);
  assert_eq!(meta.workspace_id, ws_id);
  assert_eq!(meta.key, blob_key);
  assert!(meta.blob_id != uuid::Uuid::nil());
  assert_eq!(meta.checksum, None);

  // 2. Generate and Verify HMAC Token (Parity with Legacy)
  let exp = chrono::Utc::now().timestamp() + 3600;
  let token = state
    .blob()
    .sign_upload("/upload", &[&ws_id.to_string(), blob_key], exp);

  assert!(
    state
      .blob()
      .verify_token("/upload", &[&ws_id.to_string(), blob_key], &token)
  );
  assert!(
    !state
      .blob()
      .verify_token("/upload", &[&ws_id.to_string(), "wrong-key"], &token)
  );

  // 3. Write Blob (Simulating Proxy Controller success)
  state
    .storage()
    .write_blob(myoxus_application::ports::BlobWriteRequest {
      key: format!("{}/{}", ws_id, blob_key),
      body: content.clone(),
      content_type: Some(mime.to_string()),
    })
    .await
    .expect("test setup");

  // 4. Complete Upload
  state
    .blob()
    .complete_upload(ws_id, blob_key)
    .await
    .expect("complete_upload failed");

  // 5. Verify and Read
  let read_res = state.blob().get_blob(ws_id, blob_key).await.expect("get_blob failed");
  assert_eq!(read_res.data, content);

  helpers::cleanup_users(&pool, &[admin.id]).await;
}

#[tokio::test]
// INV: blob download endpoint respects range headers and returns correct Content-Type
async fn inv_blob_download_range_and_headers_correct() {
  let (app, state, pool) = setup_app().await;

  let owner = state
    .auth()
    .store
    .fulfill_user("download_owner@example.com", Some("Download Owner"), None)
    .await
    .expect("test setup");
  let session = state
    .auth()
    .store
    .create_session(myoxus_application::auth::NewSession {
      id: uuid::Uuid::new_v4(),
      user_id: owner.id,
      csrf_token: "csrf-download".to_string(),
      user_agent: None,
      ip_address: None,
      expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
      refresh_after: chrono::Utc::now() + chrono::Duration::minutes(30),
      created_at: chrono::Utc::now(),
    })
    .await
    .expect("test setup");

  let workspace = state
    .workspace()
    .create_workspace(owner.id, None, None)
    .await
    .expect("create_workspace failed");
  let key = "folder/download.txt";
  let payload = Bytes::from_static(b"Hello Download Endpoint");

  state
    .blob()
    .initialize_upload(workspace.id, key, payload.len() as u64, "text/plain")
    .await
    .expect("test setup");
  state
    .storage()
    .write_blob(myoxus_application::ports::BlobWriteRequest {
      key: format!("{}/{}", workspace.id, key),
      content_type: Some("text/plain".to_string()),
      body: payload.clone(),
    })
    .await
    .expect("test setup");
  state
    .blob()
    .complete_upload(workspace.id, key)
    .await
    .expect("complete_upload failed");

  let full = app
    .clone()
    .oneshot(
      Request::builder()
        .method("GET")
        .uri(format!("/api/workspaces/{}/blobs/{}", workspace.id, key))
        .header("cookie", format!("affine_session={}", session.id))
        .body(Body::empty())
        .expect("test setup"),
    )
    .await
    .expect("test setup");
  assert_eq!(full.status(), axum::http::StatusCode::OK);
  assert_eq!(
    full
      .headers()
      .get("content-disposition")
      .expect("download response must include content disposition")
      .to_str()
      .expect("content disposition header must be UTF-8"),
    "attachment; filename=\"download.txt\""
  );
  assert_eq!(
    full
      .headers()
      .get("cache-control")
      .expect("download response must include cache-control")
      .to_str()
      .expect("cache-control header must be UTF-8"),
    "private, max-age=3600"
  );
  let full_body = full
    .into_body()
    .collect()
    .await
    .expect("collect body failed")
    .to_bytes();
  assert_eq!(full_body, payload);

  let ranged = app
    .clone()
    .oneshot(
      Request::builder()
        .method("GET")
        .uri(format!("/api/workspaces/{}/blobs/{}", workspace.id, key))
        .header("cookie", format!("affine_session={}", session.id))
        .header("range", "bytes=0-4")
        .body(Body::empty())
        .expect("test setup"),
    )
    .await
    .expect("test setup");
  assert_eq!(ranged.status(), axum::http::StatusCode::PARTIAL_CONTENT);
  assert_eq!(
    ranged
      .headers()
      .get("content-range")
      .expect("ranged response must include content-range")
      .to_str()
      .expect("content-range header must be UTF-8"),
    "bytes 0-4/23"
  );
  let ranged_body = ranged
    .into_body()
    .collect()
    .await
    .expect("collect body failed")
    .to_bytes();
  assert_eq!(ranged_body, Bytes::from_static(b"Hello"));

  helpers::cleanup_users(&pool, &[owner.id]).await;
}

#[tokio::test]
// INV: uploading a comment attachment creates a blob_metadata row bound to the workspace
async fn inv_upload_comment_attachment_binds_blob_record() {
  let (app, state, pool) = setup_app().await;

  let owner = state
    .auth()
    .store
    .fulfill_user("comment_owner@example.com", Some("Comment Owner"), None)
    .await
    .expect("test setup");
  state
    .auth()
    .store
    .set_email_verified(owner.id, chrono::Utc::now())
    .await
    .expect("verify comment attachment owner");
  let session = state
    .auth()
    .store
    .create_session(myoxus_application::auth::NewSession {
      id: uuid::Uuid::new_v4(),
      user_id: owner.id,
      csrf_token: "csrf-comment".to_string(),
      user_agent: None,
      ip_address: None,
      expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
      refresh_after: chrono::Utc::now() + chrono::Duration::minutes(30),
      created_at: chrono::Utc::now(),
    })
    .await
    .expect("test setup");

  let workspace = state
    .workspace()
    .create_workspace(owner.id, None, None)
    .await
    .expect("create_workspace failed");
  let doc = state
    .doc()
    .create_page(workspace.id, owner.id, Some("Attachment Doc".to_string()))
    .await
    .expect("test setup");

  let payload = b"comment attachment payload";
  let boundary = "X-BOUNDARY-COMMENT-ATTACH";
  let operations = serde_json::json!({
        "query": "mutation UploadCommentAttachment($workspaceId: String!, $docId: String!, $attachment: Upload!) { uploadCommentAttachment(workspaceId: $workspaceId, docId: $docId, attachment: $attachment) }",
        "variables": {
            "workspaceId": workspace.id.to_string(),
            "docId": doc.id.to_string(),
            "attachment": null
        }
    })
    .to_string();
  let map = serde_json::json!({ "0": ["variables.attachment"] }).to_string();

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
  body.extend_from_slice(b"Content-Disposition: form-data; name=\"0\"; filename=\"comment.txt\"\r\n");
  body.extend_from_slice(b"Content-Type: text/plain\r\n\r\n");
  body.extend_from_slice(payload);
  body.extend_from_slice(b"\r\n");
  body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());

  let response = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/graphql")
        .header("content-type", format!("multipart/form-data; boundary={boundary}"))
        .header("cookie", format!("affine_session={}", session.id))
        .body(Body::from(body))
        .expect("test setup"),
    )
    .await
    .expect("test setup");

  let json: serde_json::Value = serde_json::from_slice(
    &response
      .into_body()
      .collect()
      .await
      .expect("collect body failed")
      .to_bytes(),
  )
  .expect("JSON parse failed");
  assert!(json.get("errors").is_none(), "unexpected graphql errors: {json}");
  let key = json["data"]["uploadCommentAttachment"]
    .as_str()
    .expect("expected JSON string field")
    .to_string();

  let stored_blob = state
    .blob()
    .get_blob(workspace.id, &key)
    .await
    .expect("get_blob failed");
  assert_eq!(stored_blob.data, Bytes::copy_from_slice(payload));

  let bound_count: i64 = sqlx::query_scalar(
    "SELECT COUNT(*) FROM comment_attachments WHERE workspace_id = $1 AND doc_id = $2 AND storage_key = $3",
  )
  .bind(workspace.id)
  .bind(doc.id)
  .bind(&key)
  .fetch_one(&pool)
  .await
  .expect("test setup");
  assert_eq!(bound_count, 1);

  helpers::cleanup_users(&pool, &[owner.id]).await;
}

#[tokio::test]
// INV: blob soft-delete sets deleted_at; retention GC is idempotent and does not fail on second run
async fn inv_blob_soft_delete_and_retention_gc_are_idempotent() {
  let (_app, state, pool) = setup_app().await;

  let owner = state
    .auth()
    .store
    .fulfill_user("gc_owner@example.com", Some("GC Owner"), None)
    .await
    .expect("test setup");
  let workspace = state
    .workspace()
    .create_workspace(owner.id, None, None)
    .await
    .expect("create_workspace failed");
  let key = "retention/old.bin";
  let payload = Bytes::from_static(b"retention-gc-payload");

  state
    .blob()
    .initialize_upload(workspace.id, key, payload.len() as u64, "application/octet-stream")
    .await
    .expect("test setup");
  state
    .storage()
    .write_blob(myoxus_application::ports::BlobWriteRequest {
      key: format!("{}/{}", workspace.id, key),
      content_type: Some("application/octet-stream".to_string()),
      body: payload,
    })
    .await
    .expect("test setup");
  state
    .blob()
    .complete_upload(workspace.id, key)
    .await
    .expect("complete_upload failed");

  // The retention query is intentionally global. Keep this invariant test on
  // an isolated historical cutoff so unrelated soft-delete fixtures cannot
  // alter its candidate count when the integration binary runs in parallel.
  let retention_cutoff = chrono::Utc::now() - chrono::Duration::days(36_500);
  let delete_at = retention_cutoff - chrono::Duration::hours(1);
  let first_soft_delete = state
    .blob()
    .soft_delete_blob(workspace.id, key, delete_at)
    .await
    .expect("test setup");
  let second_soft_delete = state
    .blob()
    .soft_delete_blob(workspace.id, key, delete_at)
    .await
    .expect("test setup");
  assert!(first_soft_delete);
  assert!(second_soft_delete);

  let metadata_after_delete = state
    .blob()
    .get_blob_metadata(workspace.id, key)
    .await
    .expect("get_blob_metadata failed");
  assert!(
    metadata_after_delete.is_none(),
    "soft-deleted blobs must be hidden from active metadata reads"
  );

  let candidates = state
    .blob()
    .list_blob_gc_candidates(retention_cutoff, 10)
    .await
    .expect("test setup");
  assert_eq!(candidates.len(), 1);
  assert_eq!(candidates[0].workspace_id, workspace.id);
  assert_eq!(candidates[0].key, key);

  let purged = state
    .blob()
    .purge_retained_deleted_blobs(retention_cutoff, 10)
    .await
    .expect("test setup");
  assert_eq!(purged, 1);

  let purged_again = state
    .blob()
    .purge_retained_deleted_blobs(retention_cutoff, 10)
    .await
    .expect("test setup");
  assert_eq!(purged_again, 0, "second purge pass must be idempotent");

  let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM blobs WHERE workspace_id = $1 AND key = $2")
    .bind(workspace.id)
    .bind(key)
    .fetch_one(&pool)
    .await
    .expect("test setup");
  assert_eq!(remaining, 0);

  helpers::cleanup_users(&pool, &[owner.id]).await;
}

#[tokio::test]
// INV: createComment can link pre-uploaded attachment keys to a comment row in DB
async fn inv_create_comment_can_link_uploaded_attachment_keys() {
  let (app, state, pool) = setup_app().await;

  let owner = state
    .auth()
    .store
    .fulfill_user("comment_link_owner@example.com", Some("Comment Link Owner"), None)
    .await
    .expect("test setup");
  state
    .auth()
    .store
    .set_email_verified(owner.id, chrono::Utc::now())
    .await
    .expect("verify comment link owner");
  let session = state
    .auth()
    .store
    .create_session(myoxus_application::auth::NewSession {
      id: uuid::Uuid::new_v4(),
      user_id: owner.id,
      csrf_token: "csrf-comment-link".to_string(),
      user_agent: None,
      ip_address: None,
      expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
      refresh_after: chrono::Utc::now() + chrono::Duration::minutes(30),
      created_at: chrono::Utc::now(),
    })
    .await
    .expect("test setup");

  let workspace = state
    .workspace()
    .create_workspace(owner.id, None, None)
    .await
    .expect("create_workspace failed");
  let doc = state
    .doc()
    .create_page(workspace.id, owner.id, Some("Attachment Link Doc".to_string()))
    .await
    .expect("test setup");

  let payload = b"attachment-for-comment-link";
  let boundary = "X-BOUNDARY-COMMENT-LINK-ATTACH";
  let operations = serde_json::json!({
        "query": "mutation UploadCommentAttachment($workspaceId: String!, $docId: String!, $attachment: Upload!) { uploadCommentAttachment(workspaceId: $workspaceId, docId: $docId, attachment: $attachment) }",
        "variables": {
            "workspaceId": workspace.id.to_string(),
            "docId": doc.id.to_string(),
            "attachment": null
        }
    })
    .to_string();
  let map = serde_json::json!({ "0": ["variables.attachment"] }).to_string();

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
  body.extend_from_slice(b"Content-Disposition: form-data; name=\"0\"; filename=\"comment-link.txt\"\r\n");
  body.extend_from_slice(b"Content-Type: text/plain\r\n\r\n");
  body.extend_from_slice(payload);
  body.extend_from_slice(b"\r\n");
  body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());

  let upload_response = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/graphql")
        .header("content-type", format!("multipart/form-data; boundary={boundary}"))
        .header("cookie", format!("affine_session={}", session.id))
        .body(Body::from(body))
        .expect("test setup"),
    )
    .await
    .expect("test setup");
  let upload_json: serde_json::Value = serde_json::from_slice(
    &upload_response
      .into_body()
      .collect()
      .await
      .expect("collect body failed")
      .to_bytes(),
  )
  .expect("JSON parse failed");
  assert!(
    upload_json.get("errors").is_none(),
    "unexpected graphql errors: {upload_json}"
  );
  let attachment_key = upload_json["data"]["uploadCommentAttachment"]
    .as_str()
    .expect("test setup")
    .to_string();

  let create_comment_payload = serde_json::json!({
      "query": "mutation CreateComment($workspaceId: String!, $docId: String!, $body: JSON!, $attachmentKeys: [String!]) { createComment(workspaceId: $workspaceId, docId: $docId, body: $body, attachmentKeys: $attachmentKeys) { id } }",
      "variables": {
          "workspaceId": workspace.id.to_string(),
          "docId": doc.id.to_string(),
          "body": { "text": "comment with attachment" },
          "attachmentKeys": [attachment_key]
      }
  });

  let create_comment_response = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/graphql")
        .header("content-type", "application/json")
        .header("cookie", format!("affine_session={}", session.id))
        .body(Body::from(create_comment_payload.to_string()))
        .expect("test setup"),
    )
    .await
    .expect("test setup");
  let create_comment_json: serde_json::Value = serde_json::from_slice(
    &create_comment_response
      .into_body()
      .collect()
      .await
      .expect("collect body failed")
      .to_bytes(),
  )
  .expect("JSON parse failed");
  assert!(
    create_comment_json.get("errors").is_none(),
    "unexpected graphql errors: {create_comment_json}"
  );
  let comment_id = uuid::Uuid::parse_str(
    create_comment_json["data"]["createComment"]["id"]
      .as_str()
      .expect("expected JSON string field"),
  )
  .expect("UUID parse failed");

  let linked_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM comment_attachments WHERE workspace_id = $1 AND doc_id = $2 AND storage_key = $3 AND comment_id = $4"
    )
    .bind(workspace.id)
    .bind(doc.id)
    .bind(
        create_comment_payload["variables"]["attachmentKeys"][0]
            .as_str()
            .expect("test setup"),
    )
    .bind(comment_id)
    .fetch_one(&pool)
    .await
    .expect("test setup");
  assert_eq!(linked_count, 1);

  helpers::cleanup_users(&pool, &[owner.id]).await;
}

/// V1P2-02: Verify that the authoritative global blob reference inventory and
/// `unused.sql` protect every real object-storage prefix/table, fail closed on
/// any dirty `document_blob_usage` row, and exclude non-object-storage owners.
#[tokio::test]
async fn authoritative_global_blob_reference_inventory_protects_all_namespaces_and_fences_dirty_usage() {
  use myoxus_application::ports::blob::{
    BlobReferenceInventoryPort, BlobStore, StorageKeyReferenceStatus, StorageObjectNamespace,
  };
  use myoxus_infrastructure::blob::SqlxBlobReferenceInventory;
  use uuid::Uuid;

  let pool = helpers::setup_pool().await;
  let inventory = SqlxBlobReferenceInventory::new(pool.clone());
  let blob_store = SqlxBlobStore::new(pool.clone());

  // Clear any pre-existing dirty usage markers left by earlier serial tests so
  // we observe a deterministic clean baseline before testing our dirty fence.
  sqlx::query("UPDATE document_blob_usage SET dirty = false WHERE dirty = true")
    .execute(&pool)
    .await
    .expect("clear stale dirty flags in isolated test db");

  let user_id = helpers::create_user(&pool, "blob-inv-owner", false).await;
  let ws_id = helpers::create_workspace(&pool, user_id).await;
  let doc_id = helpers::create_doc(&pool, ws_id, user_id).await;
  sqlx::query(
    "INSERT INTO document_blob_usage (workspace_id, doc_id, keys, dirty)
     VALUES ($1, $2, ARRAY[]::text[], false)
     ON CONFLICT (workspace_id, doc_id) DO UPDATE SET dirty = false",
  )
  .bind(ws_id)
  .bind(doc_id)
  .execute(&pool)
  .await
  .expect("mark test doc usage clean");

  let tag = Uuid::new_v4().simple().to_string();

  // 1. Seed workspace blobs protected by each of the 4 newly added `unused.sql`
  //    sources (`git_sync_blob_promotions`, `git_sync_file_baselines`,
  //    `git_sync_file_conflicts`, `pdf_export_jobs`) plus an unreferenced blob.
  let promo_stage_key = format!("git-sync-staging/{ws_id}/{tag}");
  let promo_final_rel = format!("git-sync/promo-{tag}.png");
  let promo_final_full = format!("{ws_id}/{promo_final_rel}");
  let baseline_rel = format!("git-sync/baseline-{tag}.png");
  let baseline_full = format!("{ws_id}/{baseline_rel}");
  let conflict_rel = format!("git-sync/conflict-{tag}.png");
  let conflict_full = format!("{ws_id}/{conflict_rel}");
  let pdf_blob_id = Uuid::new_v4();
  let pdf_rel = format!("pdf-export/{pdf_blob_id}");
  let pdf_full = format!("{ws_id}/{pdf_rel}");
  let pdf_root_full = format!("pdf-export/{pdf_blob_id}");
  let unref_rel = format!("unreferenced-{tag}.bin");
  let unref_full = format!("{ws_id}/{unref_rel}");

  for rel in [&promo_final_rel, &baseline_rel, &conflict_rel, &pdf_rel, &unref_rel] {
    sqlx::query(
      "INSERT INTO blobs (workspace_id, key, size, mime, status)
       VALUES ($1, $2, 128, 'application/octet-stream', 'completed')",
    )
    .bind(ws_id)
    .bind(rel)
    .execute(&pool)
    .await
    .expect("seed blob row");
  }

  let profile_id = Uuid::new_v4();
  let run_id = Uuid::new_v4();
  let promo_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO git_sync_profiles (id, workspace_id, owner_id, repo_url)
     VALUES ($1, $2, $3, 'https://example.invalid/repo.git')",
  )
  .bind(profile_id)
  .bind(ws_id)
  .bind(user_id)
  .execute(&pool)
  .await
  .expect("seed git_sync_profiles");
  sqlx::query(
    "INSERT INTO git_sync_runs (id, profile_id, direction, status, job_id)
     VALUES ($1, $2, 'Bidirectional', 'Running', 'v1p2-02-test-job')",
  )
  .bind(run_id)
  .bind(profile_id)
  .execute(&pool)
  .await
  .expect("seed git_sync_runs");
  sqlx::query(
    "INSERT INTO git_sync_blob_promotions (id, run_id, profile_id, workspace_id, stage_key, final_key, db_committed)
     VALUES ($1, $2, $3, $4, $5, $6, false)",
  )
  .bind(promo_id)
  .bind(run_id)
  .bind(profile_id)
  .bind(ws_id)
  .bind(&promo_stage_key)
  .bind(&promo_final_full)
  .execute(&pool)
  .await
  .expect("seed git_sync_blob_promotions");
  sqlx::query(
    "INSERT INTO git_sync_file_baselines (profile_id, blob_key, repo_path, content_hash)
     VALUES ($1, $2, $3, $4)",
  )
  .bind(profile_id)
  .bind(&baseline_rel)
  .bind(format!("assets/{tag}.png"))
  .bind("a".repeat(64))
  .execute(&pool)
  .await
  .expect("seed git_sync_file_baselines");
  sqlx::query(
    "INSERT INTO git_sync_file_conflicts (profile_id, run_id, repo_path, blob_key)
     VALUES ($1, $2, $3, $4)",
  )
  .bind(profile_id)
  .bind(run_id)
  .bind(format!("assets/conflict-{tag}.png"))
  .bind(&conflict_rel)
  .execute(&pool)
  .await
  .expect("seed git_sync_file_conflicts");

  let pdf_job_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO pdf_export_jobs (id, workspace_id, doc_id, requested_by, options_hash, status, output_blob_id)
     VALUES ($1, $2, $3, $4, $5, 'done', $6)",
  )
  .bind(pdf_job_id)
  .bind(ws_id)
  .bind(doc_id)
  .bind(user_id)
  .bind(format!("hash-{tag}"))
  .bind(pdf_blob_id)
  .execute(&pool)
  .await
  .expect("seed pdf_export_jobs");

  // 2. Seed staging & multipart references.
  let upload_id = Uuid::new_v4().to_string();
  let mp_blob_rel = format!("mp-{tag}.bin");
  let ws_multipart_key = format!("{ws_id}/multipart/{upload_id}/00001");
  let global_multipart_key = format!("__multipart/{upload_id}/00001");
  sqlx::query(
    "INSERT INTO blobs (workspace_id, key, size, mime, status, upload_id)
     VALUES ($1, $2, 1024, 'application/octet-stream', 'uploading', $3)",
  )
  .bind(ws_id)
  .bind(&mp_blob_rel)
  .bind(&upload_id)
  .execute(&pool)
  .await
  .expect("seed active uploading multipart blob");
  sqlx::query(
    "INSERT INTO multipart_blob_parts (workspace_id, key, upload_id, part_number, etag)
     VALUES ($1, $2, $3, 1, '\"etag-1\"')",
  )
  .bind(ws_id)
  .bind(&mp_blob_rel)
  .bind(&upload_id)
  .execute(&pool)
  .await
  .expect("seed multipart_blob_parts");

  let xws_op_id = Uuid::new_v4();
  let xws_stage_key = format!("workspace-content/{xws_op_id}/objects/{}", "b".repeat(64));
  sqlx::query(
    "INSERT INTO workspace_content_operations (id, idempotency_id, actor_id, kind, source_workspace_id, status, manifest_hash)
     VALUES ($1, $2, $3, 'copy', $4, 'running', $5)",
  )
  .bind(xws_op_id)
  .bind(Uuid::new_v4())
  .bind(user_id)
  .bind(ws_id)
  .bind("c".repeat(64))
  .execute(&pool)
  .await
  .expect("seed workspace_content_operations");
  sqlx::query(
    "INSERT INTO workspace_content_operation_staging (operation_id, sequence, resource_workspace_id, resource_kind, resource_id, object_key, content_hash, size_bytes, publication_status)
     VALUES ($1, 1, $2, 'document', $3, $4, $5, 64, 'staged')",
  )
  .bind(xws_op_id)
  .bind(ws_id)
  .bind(doc_id.to_string())
  .bind(&xws_stage_key)
  .bind("b".repeat(64))
  .execute(&pool)
  .await
  .expect("seed workspace_content_operation_staging");

  let ws_import_id = Uuid::new_v4();
  let ws_import_key = format!("workspace-import/{user_id}/{ws_import_id}");
  sqlx::query(
    "INSERT INTO workspace_imports (id, actor_id, status, staging_object_key, config_fingerprint, expires_at)
     VALUES ($1, $2, 'staged', $3, $4, NOW() + INTERVAL '1 day')",
  )
  .bind(ws_import_id)
  .bind(user_id)
  .bind(&ws_import_key)
  .bind(format!("fp-{tag}"))
  .execute(&pool)
  .await
  .expect("seed workspace_imports");

  // 3. Seed global & asset namespaces.
  let avatar_rel = format!("u-{tag}.png");
  let avatar_full = format!("avatars/{avatar_rel}");
  sqlx::query("UPDATE users SET avatar_key = $2 WHERE id = $1")
    .bind(user_id)
    .bind(&avatar_rel)
    .execute(&pool)
    .await
    .expect("seed user avatar_key");

  let copilot_session_id = Uuid::new_v4();
  let copilot_output_key = format!("copilot-output/{ws_id}/{user_id}/{}", Uuid::new_v4());
  let copilot_legacy_key = format!("copilot/legacy-{tag}.pdf");
  sqlx::query("INSERT INTO copilot_sessions (id, user_id, workspace_id, title) VALUES ($1, $2, $3, 'inv-test')")
    .bind(copilot_session_id)
    .bind(user_id)
    .bind(ws_id)
    .execute(&pool)
    .await
    .expect("seed copilot_sessions");
  sqlx::query(
    "INSERT INTO copilot_messages (session_id, role, content)
     VALUES ($1, 'assistant', jsonb_build_object('__attachmentRefs', jsonb_build_array(
       jsonb_build_object('blobKey', $2::text),
       jsonb_build_object('blobKey', $3::text)
     )))",
  )
  .bind(copilot_session_id)
  .bind(&copilot_output_key)
  .bind(&copilot_legacy_key)
  .execute(&pool)
  .await
  .expect("seed copilot_messages");

  let pdf_brand_id = Uuid::new_v4();
  let pdf_brand_key = format!("pdf-brand/{ws_id}/{tag}/logo");
  let style_static_id = Uuid::new_v4();
  let style_static_key = format!("style-static-{tag}.svg");
  sqlx::query(
    "INSERT INTO brand_assets (id, scope, workspace_id, slot, variant, quality_class, storage_kind, storage_key, public_path, mime, sha256)
     VALUES ($1, 'workspace', $2, 'logo', 'large', 'print', 'pdf_blob', $3, NULL, 'image/png', $4),
            ($5, 'workspace', $2, 'product_mark', 'mark', 'web', 'style_static', $6, '/style/test.svg', 'image/svg+xml', $4)",
  )
  .bind(pdf_brand_id)
  .bind(ws_id)
  .bind(&pdf_brand_key)
  .bind("d".repeat(64))
  .bind(style_static_id)
  .bind(&style_static_key)
  .execute(&pool)
  .await
  .expect("seed brand_assets");

  let pdf_font_id = Uuid::new_v4();
  let pdf_font_key = format!("pdf-fonts/{tag}/test.ttf");
  sqlx::query(
    "INSERT INTO pdf_fonts (id, family_name, style, weight, blob_key, sha256, license, license_status, uploaded_by)
     VALUES ($1, $2, 'normal', 400, $3, $4, 'OFL-1.1', 'approved', $5)",
  )
  .bind(pdf_font_id)
  .bind(format!("InvFont-{tag}"))
  .bind(&pdf_font_key)
  .bind(format!("f{tag:0<63}"))
  .bind(user_id)
  .execute(&pool)
  .await
  .expect("seed pdf_fonts");

  let font_family_id = Uuid::new_v4();
  let uploaded_font_asset_key = format!("pdf-fonts/uploaded-{tag}.ttf");
  sqlx::query(
    "INSERT INTO font_families (id, slug, display_name, css_family, generic_class, source, license_spdx, license_status)
     VALUES ($1, $2, $2, $2, 'sans', 'uploaded', 'OFL-1.1', 'approved')",
  )
  .bind(font_family_id)
  .bind(format!("uploaded-font-{tag}"))
  .execute(&pool)
  .await
  .expect("seed uploaded font_families");
  sqlx::query(
    "INSERT INTO font_assets (family_id, usage, format, style, weight_min, weight_max, weight_default, asset_key, sha256, mime)
     VALUES ($1, 'pdf', 'ttf', 'normal', 400, 400, 400, $2, $3, 'font/ttf')",
  )
  .bind(font_family_id)
  .bind(&uploaded_font_asset_key)
  .bind("e".repeat(64))
  .execute(&pool)
  .await
  .expect("seed uploaded font_assets");

  let pdf_icc_id = Uuid::new_v4();
  let pdf_icc_key = format!("pdf-icc/{tag}/profile.icc");
  sqlx::query(
    "INSERT INTO pdf_icc_profiles (id, name, profile_type, blob_key, sha256, uploaded_by)
     VALUES ($1, $2, 'sRGB', $3, $4, $5)",
  )
  .bind(pdf_icc_id)
  .bind(format!("icc-{tag}"))
  .bind(&pdf_icc_key)
  .bind(format!("1{tag:0<63}"))
  .bind(user_id)
  .execute(&pool)
  .await
  .expect("seed pdf_icc_profiles");

  let pdf_tpl_id = Uuid::new_v4();
  let pdf_tpl_key = format!("pdf-templates/{pdf_tpl_id}/main.typ");
  sqlx::query(
    "INSERT INTO pdf_templates (id, slug, name, version, schema_version, created_by)
     VALUES ($1, $2, $2, '1.0.0', '1', $3)",
  )
  .bind(pdf_tpl_id)
  .bind(format!("tpl-{tag}"))
  .bind(user_id)
  .execute(&pool)
  .await
  .expect("seed pdf_templates");
  sqlx::query(
    "INSERT INTO pdf_template_files (template_id, file_path, blob_key, content_hash)
     VALUES ($1, 'main.typ', $2, $3)",
  )
  .bind(pdf_tpl_id)
  .bind(&pdf_tpl_key)
  .bind("2".repeat(64))
  .execute(&pool)
  .await
  .expect("seed pdf_template_files");

  let tpl_entry_id = Uuid::new_v4();
  let tpl_rev_id = Uuid::new_v4();
  let tpl_import_job_id = Uuid::new_v4();
  let tpl_bundle_key = format!("template-registry/bundles/deck-{tag}/1.0.0/{}.zip", "3".repeat(64));
  let tpl_cover_key = format!(
    "template-registry/previews/deck-{tag}/1.0.0/{}/cover.webp",
    "3".repeat(64)
  );
  let tpl_layout_key = format!(
    "template-registry/previews/deck-{tag}/1.0.0/{}/layouts/two-column.webp",
    "3".repeat(64)
  );
  let tpl_import_blob_key = format!("template-registry/imports/{tpl_import_job_id}.zip");
  sqlx::query("INSERT INTO template_catalog_entries (id, slug, title) VALUES ($1, $2, 'Inv Deck')")
    .bind(tpl_entry_id)
    .bind(format!("deck-{tag}"))
    .execute(&pool)
    .await
    .expect("seed template_catalog_entries");
  sqlx::query(
    "INSERT INTO template_revisions (id, template_id, version, state, bundle_blob_id, preview_blob_id)
     VALUES ($1, $2, '1.0.0', 'published', $3, $4)",
  )
  .bind(tpl_rev_id)
  .bind(tpl_entry_id)
  .bind(&tpl_bundle_key)
  .bind(&tpl_cover_key)
  .execute(&pool)
  .await
  .expect("seed template_revisions");
  sqlx::query(
    "INSERT INTO template_import_jobs (id, uploaded_blob_id, state)
     VALUES ($1, $2, 'pending')",
  )
  .bind(tpl_import_job_id)
  .bind(&tpl_import_blob_key)
  .execute(&pool)
  .await
  .expect("seed template_import_jobs");

  // --- Assertions on `unused.sql` ---
  let filter_keys = vec![
    promo_final_rel.clone(),
    baseline_rel.clone(),
    conflict_rel.clone(),
    pdf_rel.clone(),
    unref_rel.clone(),
  ];
  let (unused_total, unused_rows) = blob_store
    .unused_blob_page(ws_id, 0, 20, Some(&filter_keys))
    .await
    .expect("unused_blob_page query")
    .expect("unused_blob_page must be ready when dirty=false");
  assert_eq!(
    unused_total, 1,
    "only the genuinely unreferenced blob may appear in unused.sql"
  );
  assert_eq!(unused_rows[0].key, unref_rel);

  // --- Assertions on `collect_global_references` AND live `check_storage_key_status` ---
  let snapshot = inventory
    .collect_global_references("copilot/")
    .await
    .expect("collect global references");
  assert!(snapshot.workspace_usage_fence_ready);

  let expected_protected = [
    (&promo_final_full, StorageObjectNamespace::WorkspaceBlob),
    (&baseline_full, StorageObjectNamespace::WorkspaceBlob),
    (&conflict_full, StorageObjectNamespace::WorkspaceBlob),
    (&pdf_full, StorageObjectNamespace::WorkspaceBlob),
    (&pdf_root_full, StorageObjectNamespace::PdfExport),
    (&promo_stage_key, StorageObjectNamespace::GitSyncStaging),
    (&ws_multipart_key, StorageObjectNamespace::MultipartStaging),
    (&global_multipart_key, StorageObjectNamespace::MultipartStaging),
    (&xws_stage_key, StorageObjectNamespace::WorkspaceContentStaging),
    (&ws_import_key, StorageObjectNamespace::WorkspaceImportStaging),
    (&avatar_full, StorageObjectNamespace::Avatars),
    (&copilot_output_key, StorageObjectNamespace::Copilot),
    (&copilot_legacy_key, StorageObjectNamespace::Copilot),
    (&pdf_brand_key, StorageObjectNamespace::PdfBrand),
    (&pdf_font_key, StorageObjectNamespace::PdfFonts),
    (&uploaded_font_asset_key, StorageObjectNamespace::PdfFonts),
    (&pdf_icc_key, StorageObjectNamespace::PdfIcc),
    (&pdf_tpl_key, StorageObjectNamespace::PdfTemplates),
    (&tpl_bundle_key, StorageObjectNamespace::TemplateRegistry),
    (&tpl_cover_key, StorageObjectNamespace::TemplateRegistry),
    (&tpl_layout_key, StorageObjectNamespace::TemplateRegistry),
    (&tpl_import_blob_key, StorageObjectNamespace::TemplateRegistry),
  ];

  for (key, expected_ns) in expected_protected {
    assert_eq!(
      snapshot.classify_key(key, "copilot/"),
      (expected_ns, StorageKeyReferenceStatus::Referenced),
      "snapshot must protect live key {key}"
    );
    let live = inventory
      .check_storage_key_status(key, "copilot/")
      .await
      .expect("live status check");
    assert_eq!(
      live,
      StorageKeyReferenceStatus::Referenced,
      "live check must protect key {key}"
    );
  }

  // Non-object-storage `style_static` must NOT be inserted into `live_storage_keys`.
  assert!(
    !snapshot.live_storage_keys.contains(&style_static_key),
    "style_static brand asset must stay excluded from object-storage inventory"
  );

  // Genuine unreferenced objects across namespaces are classified Unreferenced.
  for unref_key in [
    unref_full.as_str(),
    "startup-probe/probe-1.txt",
    "copilot-output/00000000-0000-0000-0000-000000000000/00000000-0000-0000-0000-000000000000/orphan",
    "template-registry/previews/missing/1.0.0/dead/layouts/missing.webp",
  ] {
    assert_eq!(
      snapshot.classify_key(unref_key, "copilot/").1,
      StorageKeyReferenceStatus::Unreferenced,
      "unreferenced key {unref_key} must be classified Unreferenced"
    );
    assert_eq!(
      inventory
        .check_storage_key_status(unref_key, "copilot/")
        .await
        .expect("live check for unreferenced"),
      StorageKeyReferenceStatus::Unreferenced
    );
  }

  // --- Global dirty `document_blob_usage` fence ---
  sqlx::query("UPDATE document_blob_usage SET dirty = true WHERE workspace_id = $1 AND doc_id = $2")
    .bind(ws_id)
    .bind(doc_id)
    .execute(&pool)
    .await
    .expect("set dirty fence");

  let fenced_snapshot = inventory
    .collect_global_references("copilot/")
    .await
    .expect("collect fenced snapshot");
  assert!(!fenced_snapshot.workspace_usage_fence_ready);
  assert_eq!(
    fenced_snapshot.classify_key(&unref_full, "copilot/"),
    (StorageObjectNamespace::WorkspaceBlob, StorageKeyReferenceStatus::Fenced),
    "dirty document_blob_usage must fence workspace blob classification fail-closed"
  );
  assert_eq!(
    inventory
      .check_storage_key_status(&unref_full, "copilot/")
      .await
      .expect("live fenced check"),
    StorageKeyReferenceStatus::Fenced
  );
  assert!(
    blob_store
      .unused_blob_page(ws_id, 0, 20, Some(&filter_keys))
      .await
      .expect("unused_blob_page while dirty")
      .is_none(),
    "unused.sql must fail closed when any document_blob_usage row is dirty"
  );

  // Clean up all seeded records explicitly, asserting every delete succeeds.
  sqlx::query("DELETE FROM template_import_jobs WHERE id = $1")
    .bind(tpl_import_job_id)
    .execute(&pool)
    .await
    .expect("cleanup template_import_jobs");
  sqlx::query("DELETE FROM template_revisions WHERE id = $1")
    .bind(tpl_rev_id)
    .execute(&pool)
    .await
    .expect("cleanup template_revisions");
  sqlx::query("DELETE FROM template_catalog_entries WHERE id = $1")
    .bind(tpl_entry_id)
    .execute(&pool)
    .await
    .expect("cleanup template_catalog_entries");
  sqlx::query("DELETE FROM pdf_template_files WHERE template_id = $1")
    .bind(pdf_tpl_id)
    .execute(&pool)
    .await
    .expect("cleanup pdf_template_files");
  sqlx::query("DELETE FROM pdf_templates WHERE id = $1")
    .bind(pdf_tpl_id)
    .execute(&pool)
    .await
    .expect("cleanup pdf_templates");
  sqlx::query("DELETE FROM pdf_icc_profiles WHERE id = $1")
    .bind(pdf_icc_id)
    .execute(&pool)
    .await
    .expect("cleanup pdf_icc_profiles");
  sqlx::query("DELETE FROM font_assets WHERE family_id = $1")
    .bind(font_family_id)
    .execute(&pool)
    .await
    .expect("cleanup font_assets");
  sqlx::query("DELETE FROM font_families WHERE id = $1")
    .bind(font_family_id)
    .execute(&pool)
    .await
    .expect("cleanup font_families");
  sqlx::query("DELETE FROM pdf_fonts WHERE id = $1")
    .bind(pdf_font_id)
    .execute(&pool)
    .await
    .expect("cleanup pdf_fonts");
  sqlx::query("DELETE FROM brand_assets WHERE id = ANY($1)")
    .bind([pdf_brand_id, style_static_id].as_slice())
    .execute(&pool)
    .await
    .expect("cleanup brand_assets");
  sqlx::query("DELETE FROM copilot_sessions WHERE id = $1")
    .bind(copilot_session_id)
    .execute(&pool)
    .await
    .expect("cleanup copilot_sessions");
  sqlx::query("DELETE FROM workspace_imports WHERE id = $1")
    .bind(ws_import_id)
    .execute(&pool)
    .await
    .expect("cleanup workspace_imports");
  sqlx::query("DELETE FROM workspace_content_operation_staging WHERE operation_id = $1")
    .bind(xws_op_id)
    .execute(&pool)
    .await
    .expect("cleanup workspace_content_operation_staging");
  sqlx::query("DELETE FROM workspace_content_operations WHERE id = $1")
    .bind(xws_op_id)
    .execute(&pool)
    .await
    .expect("cleanup workspace_content_operations");
  sqlx::query("DELETE FROM multipart_blob_parts WHERE workspace_id = $1")
    .bind(ws_id)
    .execute(&pool)
    .await
    .expect("cleanup multipart_blob_parts");
  sqlx::query("DELETE FROM pdf_export_jobs WHERE id = $1")
    .bind(pdf_job_id)
    .execute(&pool)
    .await
    .expect("cleanup pdf_export_jobs");
  sqlx::query("DELETE FROM git_sync_blob_promotions WHERE id = $1")
    .bind(promo_id)
    .execute(&pool)
    .await
    .expect("cleanup git_sync_blob_promotions");
  sqlx::query("DELETE FROM git_sync_file_conflicts WHERE profile_id = $1")
    .bind(profile_id)
    .execute(&pool)
    .await
    .expect("cleanup git_sync_file_conflicts");
  sqlx::query("DELETE FROM git_sync_file_baselines WHERE profile_id = $1")
    .bind(profile_id)
    .execute(&pool)
    .await
    .expect("cleanup git_sync_file_baselines");
  sqlx::query("DELETE FROM git_sync_runs WHERE id = $1")
    .bind(run_id)
    .execute(&pool)
    .await
    .expect("cleanup git_sync_runs");
  sqlx::query("DELETE FROM git_sync_profiles WHERE id = $1")
    .bind(profile_id)
    .execute(&pool)
    .await
    .expect("cleanup git_sync_profiles");
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(ws_id)
    .execute(&pool)
    .await
    .expect("cleanup workspace");
  helpers::cleanup_users(&pool, &[user_id]).await;
}

/// V1P2-03: End-to-end verification of fail-closed Mark-and-Sweep Blob GC:
/// - Active, in-flight (`pending`/`uploading`), grace-period, and unknown-prefix objects survive.
/// - Storage I/O delete failures preserve DB metadata untouched and succeed cleanly on retry.
/// - Genuine past-grace orphans across workspace blobs, deleted attachments, both multipart
///   prefixes (`{ws}/multipart/` and `__multipart/`), `copilot-output/`, and expired PDF exports
///   are reclaimed bytes-before-metadata with workspace audit logging.
/// - `RetentionRepository::clean_pending_blobs` touches ONLY `status = 'pending'` rows.
/// - Legacy `scheduling_schedules` rows transition cleanly to `lifecycle = 'ended'` on startup.
#[tokio::test]
async fn mark_and_sweep_blob_gc_reclaims_orphans_respects_grace_preserves_metadata_on_io_failure_and_migrates_legacy_schedules()
 {
  use async_trait::async_trait;
  use myoxus_application::audit::{AuditActor, AuditRecorder};
  use myoxus_application::blob_gc::{BlobGcMode, BlobGcPolicy, BlobGcService};
  use myoxus_application::maintenance::RetentionRepository;
  use myoxus_application::ports::{
    BlobListPage, BlobListRequest, BlobObjectMetadata, BlobPathWriteRequest, BlobReadResponse, BlobStoragePort,
    BlobWriteRequest, MultipartCompleteRequest, MultipartCreateRequest, MultipartCreateResponse,
    MultipartPartUrlRequest, MultipartPartUrlResponse, PortError, PortResult,
  };
  use myoxus_domain::scheduling::registered::RegisteredJob;
  use myoxus_infrastructure::audit::PgAuditLogStore;
  use myoxus_infrastructure::blob::{SqlxBlobGcRepository, SqlxBlobReferenceInventory};
  use myoxus_infrastructure::maintenance::SqlxRetentionRepository;
  use std::collections::HashSet;
  use std::path::Path;
  use std::sync::Mutex;
  use std::time::{Duration as StdDuration, SystemTime};
  use uuid::Uuid;

  struct FailDeleteProxy {
    inner: Arc<StorageAdapter>,
    fail_keys: Mutex<HashSet<String>>,
  }

  impl FailDeleteProxy {
    fn new(inner: Arc<StorageAdapter>) -> Self {
      Self {
        inner,
        fail_keys: Mutex::new(HashSet::new()),
      }
    }
    fn set_fail(&self, key: &str, fail: bool) {
      let mut guard = self.fail_keys.lock().expect("fail_keys lock");
      if fail {
        guard.insert(key.to_string());
      } else {
        guard.remove(key);
      }
    }
  }

  #[async_trait]
  impl BlobStoragePort for FailDeleteProxy {
    async fn write_blob(&self, req: BlobWriteRequest) -> PortResult<()> {
      self.inner.write_blob(req).await
    }
    async fn write_blob_from_path(&self, req: BlobPathWriteRequest) -> PortResult<()> {
      self.inner.write_blob_from_path(req).await
    }
    async fn read_blob(&self, key: &str) -> PortResult<BlobReadResponse> {
      self.inner.read_blob(key).await
    }
    async fn read_blob_to_path(&self, key: &str, dest: &Path) -> PortResult<BlobObjectMetadata> {
      self.inner.read_blob_to_path(key, dest).await
    }
    async fn stat_object(&self, key: &str) -> PortResult<BlobObjectMetadata> {
      self.inner.stat_object(key).await
    }
    async fn list_prefix(&self, req: BlobListRequest) -> PortResult<BlobListPage> {
      self.inner.list_prefix(req).await
    }
    async fn delete_blob(&self, key: &str) -> PortResult<()> {
      if self.fail_keys.lock().expect("fail_keys lock").contains(key) {
        return Err(PortError::Transport("injected storage delete failure".to_string()));
      }
      self.inner.delete_blob(key).await
    }
    async fn put_avatar(&self, key: &str, data: Bytes, content_type: &str) -> PortResult<String> {
      self.inner.put_avatar(key, data, content_type).await
    }
    async fn get_avatar(&self, key: &str) -> PortResult<BlobReadResponse> {
      self.inner.get_avatar(key).await
    }
    async fn delete_avatar(&self, key: &str) -> PortResult<()> {
      self.inner.delete_avatar(key).await
    }
    async fn create_multipart_upload(&self, req: MultipartCreateRequest) -> PortResult<MultipartCreateResponse> {
      self.inner.create_multipart_upload(req).await
    }
    async fn create_multipart_part_url(&self, req: MultipartPartUrlRequest) -> PortResult<MultipartPartUrlResponse> {
      self.inner.create_multipart_part_url(req).await
    }
    async fn complete_multipart_upload(&self, req: MultipartCompleteRequest) -> PortResult<()> {
      self.inner.complete_multipart_upload(req).await
    }
    async fn abort_multipart_upload(&self, upload_id: Uuid) -> PortResult<()> {
      self.inner.abort_multipart_upload(upload_id).await
    }
  }

  let write_with_age = |root: &Path, key: &str, payload: &[u8], age_hours: u64| {
    let full = root.join(key);
    let parent = full.parent().expect("object parent dir");
    std::fs::create_dir_all(parent).expect("create parent dirs");
    std::fs::write(&full, payload).expect("write test object");
    let ts = SystemTime::now() - StdDuration::from_secs(age_hours * 3600);
    let f = std::fs::OpenOptions::new()
      .write(true)
      .open(&full)
      .expect("open object for mtime");
    f.set_times(std::fs::FileTimes::new().set_modified(ts))
      .expect("set object mtime");
  };

  let pool = helpers::setup_pool().await;
  let auth_store = Arc::new(SqlxAuthStore::from_pool(pool.clone()));
  let (user_id, _session_id) = helpers::seed_user(&pool, &auth_store, "blob-gc-e2e").await;
  let ws_id = helpers::create_workspace(&pool, user_id).await;
  let doc_id = Uuid::new_v4();
  let tag = Uuid::new_v4().simple().to_string();

  let temp_root = tempfile::tempdir().expect("isolated GC storage root");
  let fs_adapter =
    Arc::new(StorageAdapter::new_fs(temp_root.path().to_str().expect("utf8 tempdir")).expect("fs storage adapter"));
  let proxy = Arc::new(FailDeleteProxy::new(fs_adapter.clone()));

  // Ensure workspace_storage_stats row exists and clean dirty rows if any unrelated test left them.
  sqlx::query("UPDATE document_blob_usage SET dirty = false WHERE dirty = true")
    .execute(&pool)
    .await
    .expect("clear dirty flag before GC test");

  sqlx::query("INSERT INTO docs (id, workspace_id, title) VALUES ($1, $2, 'Blob GC Doc')")
    .bind(doc_id)
    .bind(ws_id)
    .execute(&pool)
    .await
    .expect("seed doc");

  let old_ts = chrono::Utc::now() - chrono::Duration::hours(48);
  let fresh_ts = chrono::Utc::now() - chrono::Duration::hours(1);

  // 1. Protected objects (must NEVER be deleted)
  let active_rel = format!("active-{tag}.bin");
  let active_key = format!("{ws_id}/{active_rel}");
  let fresh_orphan_key = format!("{ws_id}/fresh-orphan-{tag}.bin");
  let unknown_prefix_key = format!("custom-operator-{tag}/preserve.txt");
  let fresh_upload_id = Uuid::new_v4().to_string();
  let fresh_mp_rel = format!("fresh-mp-{tag}.bin");
  let fresh_mp_chunk = format!("{ws_id}/multipart/{fresh_upload_id}/00001");
  let pending_rel = format!("pending-{tag}.bin");

  write_with_age(temp_root.path(), &active_key, b"active-bytes", 48);
  write_with_age(temp_root.path(), &fresh_orphan_key, b"fresh-orphan", 1);
  write_with_age(temp_root.path(), &unknown_prefix_key, b"keep-unknown", 48);
  write_with_age(temp_root.path(), &fresh_mp_chunk, b"fresh-chunk", 1);

  sqlx::query(
    "INSERT INTO blobs (workspace_id, key, size, mime, status, created_at, updated_at)
     VALUES ($1, $2, 12, 'application/octet-stream', 'completed', $5, $5),
            ($1, $3, 0, 'application/octet-stream', 'pending', $5, $5),
            ($1, $4, 11, 'application/octet-stream', 'uploading', $6, $6)",
  )
  .bind(ws_id)
  .bind(&active_rel)
  .bind(&pending_rel)
  .bind(&fresh_mp_rel)
  .bind(old_ts)
  .bind(fresh_ts)
  .execute(&pool)
  .await
  .expect("seed protected blobs");
  sqlx::query("UPDATE blobs SET upload_id = $3 WHERE workspace_id = $1 AND key = $2")
    .bind(ws_id)
    .bind(&fresh_mp_rel)
    .bind(&fresh_upload_id)
    .execute(&pool)
    .await
    .expect("set fresh upload_id");
  sqlx::query(
    "INSERT INTO document_blob_usage (workspace_id, doc_id, keys, dirty)
     VALUES ($1, $2, ARRAY[$3::text], false)",
  )
  .bind(ws_id)
  .bind(doc_id)
  .bind(&active_key)
  .execute(&pool)
  .await
  .expect("seed active document_blob_usage");

  // 2. Genuine past-grace orphans (MUST be reclaimed bytes-before-metadata)
  let orphan_ws_rel = format!("orphan-ws-{tag}.bin");
  let orphan_ws_key = format!("{ws_id}/{orphan_ws_rel}");
  let deleted_attach_rel = format!("deleted-attach-{tag}.bin");
  let deleted_attach_key = format!("{ws_id}/{deleted_attach_rel}");
  let io_fail_rel = format!("io-fail-{tag}.bin");
  let io_fail_key = format!("{ws_id}/{io_fail_rel}");
  let stale_upload_id = Uuid::new_v4().to_string();
  let stale_mp_rel = format!("stale-mp-{tag}.bin");
  let stale_mp_ws_chunk = format!("{ws_id}/multipart/{stale_upload_id}/00001");
  let stale_mp_global_chunk = format!("__multipart/{stale_upload_id}/00002");
  let copilot_orphan_key = format!("copilot-output/{ws_id}/{user_id}/orphan-{tag}.png");
  let expired_pdf_job_id = Uuid::new_v4();
  let expired_pdf_blob_id = Uuid::new_v4();
  let expired_pdf_rel = format!("pdf-export/{expired_pdf_blob_id}");
  let expired_pdf_key = format!("{ws_id}/{expired_pdf_rel}");

  write_with_age(temp_root.path(), &orphan_ws_key, b"orphan-ws-data", 48);
  write_with_age(temp_root.path(), &deleted_attach_key, b"deleted-attach", 48);
  write_with_age(temp_root.path(), &io_fail_key, b"io-fail-payload", 48);
  write_with_age(temp_root.path(), &stale_mp_ws_chunk, b"mp-part-1", 48);
  write_with_age(temp_root.path(), &stale_mp_global_chunk, b"mp-part-2", 48);
  write_with_age(temp_root.path(), &copilot_orphan_key, b"copilot-png", 48);
  write_with_age(temp_root.path(), &expired_pdf_key, b"%PDF-expired", 48);

  sqlx::query(
    "INSERT INTO blobs (workspace_id, key, size, mime, status, upload_id, created_at, updated_at, deleted_at)
     VALUES ($1, $2, 14, 'application/octet-stream', 'completed', NULL, $8, $8, NULL),
            ($1, $3, 14, 'application/octet-stream', 'completed', NULL, $8, $8, $8),
            ($1, $4, 15, 'application/octet-stream', 'completed', NULL, $8, $8, $8),
            ($1, $5, 18, 'application/octet-stream', 'uploading', $6, $8, $8, NULL),
            ($1, $7, 12, 'application/pdf', 'completed', NULL, $8, $8, NULL)",
  )
  .bind(ws_id)
  .bind(&orphan_ws_rel)
  .bind(&deleted_attach_rel)
  .bind(&io_fail_rel)
  .bind(&stale_mp_rel)
  .bind(&stale_upload_id)
  .bind(&expired_pdf_rel)
  .bind(old_ts)
  .execute(&pool)
  .await
  .expect("seed orphan blobs");

  sqlx::query(
    "INSERT INTO multipart_blob_parts (workspace_id, key, upload_id, part_number, etag, created_at, updated_at)
     VALUES ($1, $2, $3, 1, 'etag-1', $4, $4)",
  )
  .bind(ws_id)
  .bind(&stale_mp_rel)
  .bind(&stale_upload_id)
  .bind(old_ts)
  .execute(&pool)
  .await
  .expect("seed stale multipart_blob_parts");

  sqlx::query(
    "INSERT INTO pdf_export_jobs (id, workspace_id, doc_id, requested_by, options_hash, status, output_blob_id, expires_at)
     VALUES ($1, $2, $3, $4, $5, 'done', $6, $7)",
  )
  .bind(expired_pdf_job_id)
  .bind(ws_id)
  .bind(doc_id)
  .bind(user_id)
  .bind(format!("hash-{tag}"))
  .bind(expired_pdf_blob_id)
  .bind(old_ts)
  .execute(&pool)
  .await
  .expect("seed expired pdf_export_jobs");

  // Inject I/O delete failure on `io_fail_key` for pass 1.
  proxy.set_fail(&io_fail_key, true);

  let audit_recorder = AuditRecorder::new(Arc::new(PgAuditLogStore::new(pool.clone())));
  let service = BlobGcService::new(
    Arc::new(SqlxBlobReferenceInventory::new(pool.clone())),
    Arc::new(SqlxBlobGcRepository::new(pool.clone())),
    proxy.clone(),
    audit_recorder,
  );
  let policy = BlobGcPolicy {
    enabled: true,
    grace_period_hours: 24,
    batch_size: 500,
    copilot_storage_prefix: "copilot/".to_string(),
  };

  // Dry-run reports all 7 orphan objects without deleting any files or rows.
  let dry = service.scan_orphans(&policy).await.expect("dry-run orphan scan");
  assert!(dry.workspace_usage_fence_ready);
  assert_eq!(dry.orphan_objects, 7, "all 7 past-grace orphan objects detected");
  assert_eq!(dry.reclaimed_objects, 0);
  assert_eq!(dry.skipped_grace_period, 1, "fresh orphan skipped by grace period");
  assert_eq!(dry.skipped_fenced, 1, "unknown prefix fenced fail-closed");

  // Pass 1 Execute: 6 reclaimed, 1 storage I/O error preserving DB metadata for retry.
  let pass1 = service
    .run(BlobGcMode::Execute, &policy, AuditActor::system())
    .await
    .expect("pass 1 execute");
  assert_eq!(pass1.reclaimed_objects, 6);
  assert_eq!(pass1.delete_errors, 1);
  assert!(pass1.stale_multipart_uploads_reclaimed >= 1);
  assert!(pass1.expired_pdf_jobs_reclaimed >= 1);

  // Verify protected objects survived intact.
  for must_exist in [&active_key, &fresh_orphan_key, &unknown_prefix_key, &fresh_mp_chunk] {
    assert!(
      temp_root.path().join(must_exist).exists(),
      "protected object must survive GC: {must_exist}"
    );
  }
  // Verify genuine orphans were deleted across all 5 classes.
  for must_be_gone in [
    &orphan_ws_key,
    &deleted_attach_key,
    &stale_mp_ws_chunk,
    &stale_mp_global_chunk,
    &copilot_orphan_key,
    &expired_pdf_key,
  ] {
    assert!(
      !temp_root.path().join(must_be_gone).exists(),
      "orphan object must be reclaimed: {must_be_gone}"
    );
  }
  // Verify DB rows for reclaimed records are gone.
  let stale_mp_parts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM multipart_blob_parts WHERE upload_id = $1")
    .bind(&stale_upload_id)
    .fetch_one(&pool)
    .await
    .expect("count stale multipart parts");
  assert_eq!(stale_mp_parts, 0);
  let expired_pdf_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pdf_export_jobs WHERE id = $1")
    .bind(expired_pdf_job_id)
    .fetch_one(&pool)
    .await
    .expect("count expired pdf jobs");
  assert_eq!(expired_pdf_rows, 0);

  // CRITICAL: Verify I/O delete failure preserved BOTH bytes AND DB metadata for retry!
  assert!(temp_root.path().join(&io_fail_key).exists());
  let io_fail_db_exists: bool =
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM blobs WHERE workspace_id = $1 AND key = $2)")
      .bind(ws_id)
      .bind(&io_fail_rel)
      .fetch_one(&pool)
      .await
      .expect("check io_fail DB row");
  assert!(
    io_fail_db_exists,
    "storage I/O delete failure must preserve DB metadata for retry"
  );

  // Pass 2 Retry: Clear injected I/O failure and confirm retry reclaims bytes + DB row.
  proxy.set_fail(&io_fail_key, false);
  let pass2 = service
    .run(BlobGcMode::Execute, &policy, AuditActor::system())
    .await
    .expect("pass 2 retry");
  assert_eq!(pass2.reclaimed_objects, 1);
  assert_eq!(pass2.delete_errors, 0);
  assert!(!temp_root.path().join(&io_fail_key).exists());
  let io_fail_db_after: bool =
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM blobs WHERE workspace_id = $1 AND key = $2)")
      .bind(ws_id)
      .bind(&io_fail_rel)
      .fetch_one(&pool)
      .await
      .expect("check io_fail DB row after retry");
  assert!(!io_fail_db_after);

  // Verify `admin_audit_log` recorded `category = 'workspace'` for GC runs.
  let audit_count: i64 = sqlx::query_scalar(
    "SELECT COUNT(*) FROM admin_audit_log WHERE category = 'workspace' AND event_key = 'storage.blob_gc.run'",
  )
  .fetch_one(&pool)
  .await
  .expect("count blob GC audit entries");
  assert!(audit_count >= 2, "expected workspace audit entries for both GC runs");

  // Verify `RetentionRepository::clean_pending_blobs` touches ONLY `status = 'pending'` rows,
  // leaving `status = 'uploading'` rows untouched.
  let retention = SqlxRetentionRepository::new(pool.clone());
  let cleaned_pending = retention.clean_pending_blobs(24).await.expect("clean_pending_blobs");
  assert!(cleaned_pending >= 1);
  let pending_after: bool =
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM blobs WHERE workspace_id = $1 AND key = $2)")
      .bind(ws_id)
      .bind(&pending_rel)
      .fetch_one(&pool)
      .await
      .expect("check pending row deleted");
  assert!(!pending_after, "old status='pending' row should be cleaned");
  let uploading_after: bool =
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM blobs WHERE workspace_id = $1 AND key = $2)")
      .bind(ws_id)
      .bind(&fresh_mp_rel)
      .fetch_one(&pool)
      .await
      .expect("check uploading row preserved");
  assert!(
    uploading_after,
    "clean_pending_blobs must never touch status='uploading' rows"
  );

  // Verify legacy `scheduling_schedules` rows transition cleanly to `lifecycle = 'ended'`
  // while `RegisteredJob::BlobGc` becomes `active`.
  let redis_url = std::env::var("TEST_REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6380".to_string());
  let redis_client = myoxus_infrastructure::tls::redis::client(&redis_url, None).expect("build test redis client");
  let redis_connector = std::sync::Arc::new(myoxus_infrastructure::tls::redis::RedisConnector::from_client(
    redis_client,
  ));
  let mut startup = myoxus_infrastructure::scheduling::registered_import::RegisteredStartup::acquire(
    &pool,
    redis_connector,
    format!("bull:gc-migration-test-{tag}"),
  )
  .await
  .expect("acquire RegisteredStartup");
  let now = chrono::Utc::now();
  startup.import_pending(now).await.expect("import_pending");
  let cfg = AppConfig::load().expect("baseline config");
  let post_upgrade_workers = myoxus_api::registered_workers::build_registered_workers(
    &cfg,
    myoxus_api::registered_workers::RegisteredWorkerAvailability {
      database: false,
      google_calendar_sync: false,
      google_channel_renewal: false,
    },
  );
  // First simulate a pre-upgrade deployment where the three legacy blob cleanup
  // schedules were registered active, then apply the post-upgrade worker inventory.
  let pre_upgrade_workers: Vec<_> = post_upgrade_workers
    .iter()
    .cloned()
    .map(|worker| match worker.job {
      RegisteredJob::CleanOrphanedBlobs | RegisteredJob::CleanMultipartUploads | RegisteredJob::CleanCopilotBlobs => {
        worker.with_enabled(true)
      }
      _ => worker,
    })
    .collect();
  startup
    .register(pre_upgrade_workers, now)
    .await
    .expect("register pre-upgrade workers");
  for legacy in [
    RegisteredJob::CleanOrphanedBlobs,
    RegisteredJob::CleanMultipartUploads,
    RegisteredJob::CleanCopilotBlobs,
  ] {
    let pre_lifecycle: String = sqlx::query_scalar("SELECT lifecycle FROM scheduling_schedules WHERE id = $1")
      .bind(legacy.schedule_id())
      .fetch_one(&pool)
      .await
      .expect("read pre-upgrade legacy schedule lifecycle");
    assert_eq!(pre_lifecycle, "active");
  }
  startup
    .register(post_upgrade_workers, now)
    .await
    .expect("register post-upgrade workers");
  startup.finish().await.expect("finish RegisteredStartup");

  for legacy in [
    RegisteredJob::CleanOrphanedBlobs,
    RegisteredJob::CleanMultipartUploads,
    RegisteredJob::CleanCopilotBlobs,
  ] {
    let lifecycle: String = sqlx::query_scalar("SELECT lifecycle FROM scheduling_schedules WHERE id = $1")
      .bind(legacy.schedule_id())
      .fetch_one(&pool)
      .await
      .expect("read legacy schedule lifecycle");
    assert_eq!(
      lifecycle, "ended",
      "retired legacy schedule {:?} must transition cleanly to ended",
      legacy
    );
  }
  let gc_lifecycle: String = sqlx::query_scalar("SELECT lifecycle FROM scheduling_schedules WHERE id = $1")
    .bind(RegisteredJob::BlobGc.schedule_id())
    .fetch_one(&pool)
    .await
    .expect("read BlobGc schedule lifecycle");
  assert_eq!(gc_lifecycle, "active");

  // Cleanup test fixtures cleanly.
  sqlx::query("DELETE FROM document_blob_usage WHERE workspace_id = $1")
    .bind(ws_id)
    .execute(&pool)
    .await
    .expect("cleanup document_blob_usage");
  sqlx::query("DELETE FROM docs WHERE id = $1")
    .bind(doc_id)
    .execute(&pool)
    .await
    .expect("cleanup doc");
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(ws_id)
    .execute(&pool)
    .await
    .expect("cleanup workspace");
  helpers::cleanup_users(&pool, &[user_id]).await;
}

#[tokio::test]
async fn text_doc_packages_and_history_blob_pins_gc_protection_and_release() {
  use async_trait::async_trait;
  use myoxus_application::{
    blob_gc::BlobGcRepository,
    doc::{PermanentDeleteMode, PermanentDeleteRequest},
    ports::blob::{BlobKey, BlobReferenceInventoryPort, BlobStore, StorageKeyReferenceStatus, StorageObjectNamespace},
    ports::{
      BlobListPage, BlobListRequest, BlobObjectMetadata, BlobPathWriteRequest, BlobReadResponse, BlobStoragePort,
      BlobWriteRequest, MultipartCompleteRequest, MultipartCreateRequest, MultipartCreateResponse,
      MultipartPartUrlRequest, MultipartPartUrlResponse, PortResult,
    },
    text_doc::{TextDocSeed, TextDocYjsSeedOptions, seed_text_doc_yjs_with_options},
    workspace::WorkspaceService,
  };
  use myoxus_domain::text_doc::{TextDocPackageFlavor, TextDocProtectedFlags};
  use myoxus_infrastructure::blob::{SqlxBlobGcRepository, SqlxBlobReferenceInventory};
  use sha2::{Digest, Sha256};
  use std::collections::BTreeMap;
  use std::path::Path;
  use std::sync::Mutex;

  struct SpyDeleteStorage {
    inner: Arc<StorageAdapter>,
    deleted_keys: Mutex<Vec<String>>,
  }

  #[async_trait]
  impl BlobStoragePort for SpyDeleteStorage {
    async fn write_blob(&self, req: BlobWriteRequest) -> PortResult<()> {
      self.inner.write_blob(req).await
    }
    async fn write_blob_from_path(&self, req: BlobPathWriteRequest) -> PortResult<()> {
      self.inner.write_blob_from_path(req).await
    }
    async fn read_blob(&self, key: &str) -> PortResult<BlobReadResponse> {
      self.inner.read_blob(key).await
    }
    async fn read_blob_to_path(&self, key: &str, dest: &Path) -> PortResult<BlobObjectMetadata> {
      self.inner.read_blob_to_path(key, dest).await
    }
    async fn stat_object(&self, key: &str) -> PortResult<BlobObjectMetadata> {
      self.inner.stat_object(key).await
    }
    async fn list_prefix(&self, req: BlobListRequest) -> PortResult<BlobListPage> {
      self.inner.list_prefix(req).await
    }
    async fn delete_blob(&self, key: &str) -> PortResult<()> {
      self
        .deleted_keys
        .lock()
        .expect("deleted_keys lock")
        .push(key.to_string());
      self.inner.delete_blob(key).await
    }
    async fn put_avatar(&self, key: &str, data: Bytes, content_type: &str) -> PortResult<String> {
      self.inner.put_avatar(key, data, content_type).await
    }
    async fn get_avatar(&self, key: &str) -> PortResult<BlobReadResponse> {
      self.inner.get_avatar(key).await
    }
    async fn delete_avatar(&self, key: &str) -> PortResult<()> {
      self.inner.delete_avatar(key).await
    }
    async fn create_multipart_upload(&self, req: MultipartCreateRequest) -> PortResult<MultipartCreateResponse> {
      self.inner.create_multipart_upload(req).await
    }
    async fn create_multipart_part_url(&self, req: MultipartPartUrlRequest) -> PortResult<MultipartPartUrlResponse> {
      self.inner.create_multipart_part_url(req).await
    }
    async fn complete_multipart_upload(&self, req: MultipartCompleteRequest) -> PortResult<()> {
      self.inner.complete_multipart_upload(req).await
    }
    async fn abort_multipart_upload(&self, upload_id: uuid::Uuid) -> PortResult<()> {
      self.inner.abort_multipart_upload(upload_id).await
    }
  }

  let pool = helpers::setup_pool().await;
  sqlx::query("UPDATE document_blob_usage SET dirty = false WHERE dirty = true")
    .execute(&pool)
    .await
    .expect("clear stale dirty flags");

  let temp_root = tempfile::tempdir().expect("tempdir for storage");
  let adapter = Arc::new(StorageAdapter::new_fs(temp_root.path().to_str().unwrap()).expect("fs storage"));
  let spy = Arc::new(SpyDeleteStorage {
    inner: adapter.clone(),
    deleted_keys: Mutex::new(Vec::new()),
  });

  let auth_store = Arc::new(SqlxAuthStore::from_pool(pool.clone()));
  let (user_id, _) = helpers::seed_user(&pool, &auth_store, "word-blob-gc").await;
  let ws_id = helpers::create_workspace(&pool, user_id).await;
  WorkspaceService::new(Arc::new(SqlxWorkspaceStore::new(
    pool.clone(),
    helpers::database_starter_catalog(),
  )))
  .seed_root_doc(ws_id, user_id, yjs::create_initial_workspace_doc("Word GC WS"))
  .await
  .expect("seed workspace root");

  let doc_service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
  let blob_store = Arc::new(SqlxBlobStore::new(pool.clone()));
  let blob_service = BlobService::new(blob_store.clone(), spy.clone(), "test-sign-key".to_string());
  let inventory = SqlxBlobReferenceInventory::new(pool.clone());
  let gc_repo = SqlxBlobGcRepository::new(pool.clone());

  let tag = uuid::Uuid::new_v4().simple().to_string();
  let img_rel = format!("word-pin-img-{tag}.png");
  let svg_rel = format!("word-pin-svg-{tag}.svg");
  let img_full = format!("{ws_id}/{img_rel}");
  let svg_full = format!("{ws_id}/{svg_rel}");
  let pkg_key = format!("text-doc-packages/{}", uuid::Uuid::new_v4());
  let orphan_pkg_key = format!("text-doc-packages/{}", uuid::Uuid::new_v4());

  // Build TextDocument Yjs referencing both an image blobKey and an svgImages blobKey.
  let mut text_doc = craft_wordmodel::Document::new();
  text_doc
    .svg_images
    .insert("word/media/img1.png".into(), "word/media/svg1.svg".into());
  text_doc.body = vec![craft_wordmodel::para_block(craft_wordmodel::Paragraph {
    text: craft_wordmodel::para::OBJ.to_string(),
    runs: vec![craft_wordmodel::para::Run {
      len: craft_wordmodel::para::OBJ.len_utf8(),
      props: Default::default(),
    }],
    objects: vec![craft_wordmodel::para::InlineObject::Image {
      media: "word/media/img1.png".into(),
      w: 100.0,
      h: 80.0,
      alt: "Pinned image".into(),
      float: Default::default(),
      crop: [0.0; 4],
      fx: Default::default(),
      ole: None,
    }],
    ..craft_wordmodel::Paragraph::new()
  })];
  let seed_opts = TextDocYjsSeedOptions {
    media_blob_keys: BTreeMap::from([("word/media/img1.png".to_string(), img_rel.clone())]),
    svg_blob_keys: BTreeMap::from([("word/media/svg1.svg".to_string(), svg_rel.clone())]),
  };
  let seeded_yjs = seed_text_doc_yjs_with_options(&text_doc, &seed_opts).expect("seed word doc yjs");
  let doc_id = uuid::Uuid::new_v4();
  let pkg_bytes = b"PK\x03\x04word-gc-pkg";
  let created = doc_service
    .page_lifecycle
    .create_text_doc(
      ws_id,
      doc_id,
      user_id,
      "GC Word Doc",
      None,
      TextDocSeed {
        package_id: uuid::Uuid::new_v4(),
        object_key: pkg_key.clone(),
        package_sha256: Sha256::digest(pkg_bytes).into(),
        package_bytes: pkg_bytes.len() as u64,
        source_format: "docx".into(),
        package_flavor: TextDocPackageFlavor::Docx,
        protected_flags: TextDocProtectedFlags::default(),
        seeded_yjs,
        folder_id: None,
      },
    )
    .await
    .expect("create word doc");

  for (rel, full, mime, body) in [
    (&img_rel, &img_full, "image/png", b"png-bytes".as_slice()),
    (&svg_rel, &svg_full, "image/svg+xml", b"<svg/>".as_slice()),
  ] {
    sqlx::query(
      "INSERT INTO blobs (workspace_id, key, size, mime, status)
       VALUES ($1, $2, $3, $4, 'completed')",
    )
    .bind(ws_id)
    .bind(rel)
    .bind(body.len() as i64)
    .bind(mime)
    .execute(&pool)
    .await
    .expect("insert blob row");
    spy
      .write_blob(BlobWriteRequest {
        key: full.clone(),
        content_type: Some(mime.to_string()),
        body: Bytes::from_static(body),
      })
      .await
      .expect("write blob bytes");
  }

  let history_id = doc_service
    .capture_history_snapshot(doc_id)
    .await
    .expect("capture history snapshot");

  // Clear live document_blob_usage so ONLY doc_history_blob_pins + document_text_doc_packages protect assets.
  sqlx::query(
    "INSERT INTO document_blob_usage (workspace_id, doc_id, keys, dirty)
     VALUES ($1, $2, ARRAY[]::text[], false)
     ON CONFLICT (workspace_id, doc_id) DO UPDATE SET keys = ARRAY[]::text[], dirty = false",
  )
  .bind(ws_id)
  .bind(doc_id)
  .execute(&pool)
  .await
  .expect("clear live document_blob_usage");

  // 1. collect_global_references + check_storage_key_status protect TextDocPackages & doc_history_blob_pins.
  let snapshot = inventory
    .collect_global_references("copilot/")
    .await
    .expect("collect_global_references");
  assert_eq!(
    snapshot.classify_key(&pkg_key, "copilot/"),
    (
      StorageObjectNamespace::TextDocPackages,
      StorageKeyReferenceStatus::Referenced
    )
  );
  assert_eq!(
    snapshot.classify_key(&orphan_pkg_key, "copilot/"),
    (
      StorageObjectNamespace::TextDocPackages,
      StorageKeyReferenceStatus::Unreferenced
    )
  );
  assert_eq!(
    snapshot.classify_key(&img_full, "copilot/"),
    (
      StorageObjectNamespace::WorkspaceBlob,
      StorageKeyReferenceStatus::Referenced
    )
  );
  assert_eq!(
    snapshot.classify_key(&svg_full, "copilot/"),
    (
      StorageObjectNamespace::WorkspaceBlob,
      StorageKeyReferenceStatus::Referenced
    )
  );

  for (key, expected) in [
    (pkg_key.as_str(), StorageKeyReferenceStatus::Referenced),
    (orphan_pkg_key.as_str(), StorageKeyReferenceStatus::Unreferenced),
    (img_full.as_str(), StorageKeyReferenceStatus::Referenced),
    (svg_full.as_str(), StorageKeyReferenceStatus::Referenced),
  ] {
    assert_eq!(
      inventory
        .check_storage_key_status(key, "copilot/")
        .await
        .expect("check_storage_key_status"),
      expected,
      "unexpected check_storage_key_status for {key}"
    );
  }

  // 2. unused_blob_page excludes pinned blobs.
  let filter_keys = vec![img_rel.clone(), svg_rel.clone()];
  let (unused_total, unused_items) = blob_store
    .unused_blob_page(ws_id, 0, 10, Some(&filter_keys))
    .await
    .expect("unused_blob_page")
    .expect("unused_blob_page ready");
  assert_eq!(unused_total, 0);
  assert!(unused_items.is_empty());

  // 3. soft_delete_blob rejects pinned blob.
  let svg_blob_key = BlobKey::parse(&svg_rel).expect("parse svg BlobKey");
  assert!(
    blob_service
      .soft_delete_blob(ws_id, &img_rel, chrono::Utc::now())
      .await
      .is_err(),
    "soft_delete_blob must reject history-pinned blob"
  );

  // 4. hard_delete_blob rejects pinned blob BEFORE calling storage.delete_blob.
  assert!(
    blob_service.hard_delete_blob(ws_id, &img_rel).await.is_err(),
    "hard_delete_blob must reject history-pinned blob"
  );
  assert!(
    spy.deleted_keys.lock().expect("lock").is_empty(),
    "hard_delete_blob must fail BEFORE storage.delete_blob"
  );
  spy.stat_object(&img_full).await.expect("img object still exists");

  // 5. Even if deleted_at is aged in DB, list_stale_orphan_blob_rows & purge_deleted_blob_atomically protect pinned svg_rel.
  let old_ts = chrono::Utc::now() - chrono::Duration::hours(48);
  let cutoff = chrono::Utc::now() - chrono::Duration::hours(24);
  sqlx::query("UPDATE blobs SET deleted_at = $3, updated_at = $3 WHERE workspace_id = $1 AND key = $2")
    .bind(ws_id)
    .bind(&svg_rel)
    .bind(old_ts)
    .execute(&pool)
    .await
    .expect("age svg blob deleted_at");
  let stale_while_pinned = gc_repo
    .list_stale_orphan_blob_rows(cutoff, 200)
    .await
    .expect("list_stale_orphan_blob_rows while pinned");
  assert!(
    !stale_while_pinned.contains(&(ws_id, svg_rel.clone())),
    "list_stale_orphan_blob_rows must exclude pinned blobs"
  );
  assert!(
    !blob_store
      .purge_deleted_blob_atomically(&*spy, ws_id, &svg_blob_key)
      .await
      .expect("purge_deleted_blob_atomically while pinned"),
    "purge_deleted_blob_atomically must refuse history-pinned blob"
  );
  assert!(spy.deleted_keys.lock().expect("lock").is_empty());
  spy.stat_object(&svg_full).await.expect("svg object still exists");

  // 6. delete_history_entry releases doc_history_blob_pins so GC, unused, and delete succeed.
  assert!(
    doc_service
      .delete_history_entry(history_id)
      .await
      .expect("delete_history_entry")
  );

  let released_snapshot = inventory
    .collect_global_references("copilot/")
    .await
    .expect("collect_global_references after history delete");
  assert_eq!(
    released_snapshot.classify_key(&img_full, "copilot/"),
    (
      StorageObjectNamespace::WorkspaceBlob,
      StorageKeyReferenceStatus::Unreferenced
    )
  );
  assert_eq!(
    released_snapshot.classify_key(&svg_full, "copilot/"),
    (
      StorageObjectNamespace::WorkspaceBlob,
      StorageKeyReferenceStatus::Unreferenced
    )
  );
  assert_eq!(
    inventory
      .check_storage_key_status(&img_full, "copilot/")
      .await
      .expect("check img after release"),
    StorageKeyReferenceStatus::Unreferenced
  );

  let (unused_after, unused_items_after) = blob_store
    .unused_blob_page(ws_id, 0, 10, Some(&filter_keys))
    .await
    .expect("unused_blob_page after release")
    .expect("unused_blob_page ready after release");
  assert_eq!(
    unused_after, 1,
    "only non-deleted img_rel should be in unused_blob_page"
  );
  assert_eq!(unused_items_after[0].key.as_str(), img_rel);

  let stale_after_release = gc_repo
    .list_stale_orphan_blob_rows(cutoff, 200)
    .await
    .expect("list_stale_orphan_blob_rows after release");
  assert!(stale_after_release.contains(&(ws_id, svg_rel.clone())));

  assert!(
    blob_store
      .purge_deleted_blob_atomically(&*spy, ws_id, &svg_blob_key)
      .await
      .expect("purge_deleted_blob_atomically after release")
  );
  assert!(
    blob_service
      .hard_delete_blob(ws_id, &img_rel)
      .await
      .expect("hard_delete_blob after release")
  );
  let deleted_keys = spy.deleted_keys.lock().expect("lock").clone();
  assert!(deleted_keys.contains(&svg_full));
  assert!(deleted_keys.contains(&img_full));

  // 7. Permanently deleting the TextDocument releases its TextDocPackages key.
  doc_service
    .permanently_delete_documents(PermanentDeleteRequest {
      workspace_id: ws_id,
      actor_user_id: Some(user_id),
      mode: PermanentDeleteMode::SelectedDocs,
      doc_ids: vec![created.document.external_id],
    })
    .await
    .expect("permanently delete word doc");
  assert_eq!(
    inventory
      .check_storage_key_status(&pkg_key, "copilot/")
      .await
      .expect("check pkg_key after permanent delete"),
    StorageKeyReferenceStatus::Unreferenced
  );

  sqlx::query("DELETE FROM document_blob_usage WHERE workspace_id = $1")
    .bind(ws_id)
    .execute(&pool)
    .await
    .expect("cleanup document_blob_usage");
  sqlx::query("DELETE FROM outbox_events WHERE aggregate_id = $1")
    .bind(doc_id.to_string())
    .execute(&pool)
    .await
    .expect("cleanup outbox_events");
  sqlx::query("DELETE FROM admin_audit_log WHERE target_id = $1")
    .bind(doc_id.to_string())
    .execute(&pool)
    .await
    .expect("cleanup admin_audit_log");
  helpers::cleanup_users(&pool, &[user_id]).await;
}

#[tokio::test]
async fn text_doc_service_lifecycle_isolation_duplicate_edit_copy_dotx_and_unlock() {
  use myoxus_application::{
    audit::AuditRecorder,
    mime_policy::{MimePolicyConfig, MimeValidationMode},
    permission::{DocResource, PermissionService},
    ports::{BlobStoragePort, BlobWriteRequest},
    text_doc::{
      BlankTextDocOptions, TextDocImportError, TextDocPackageSelection, TextDocService, TextDocServiceError,
      UploadTextDocRequest, build_blank_text_document, craft_docx,
    },
    workspace::WorkspaceService,
  };
  use myoxus_domain::text_doc::{TextDocEditProtection, TextDocPackageFlavor};
  use myoxus_infrastructure::{audit::PgAuditLogStore, storage::TextDocPackageStore};
  use std::io::Write;
  use zeroize::Zeroizing;

  let pool = helpers::setup_pool().await;
  let temp_root = tempfile::tempdir().expect("tempdir for word doc service test");
  let adapter = Arc::new(StorageAdapter::new_fs(temp_root.path().to_str().unwrap()).expect("fs storage"));
  let pkg_store = Arc::new(TextDocPackageStore::new(adapter.operator()));

  let auth_store = Arc::new(SqlxAuthStore::from_pool(pool.clone()));
  let (user_id, _) = helpers::seed_user(&pool, &auth_store, "text-doc-svc").await;
  let ws_id = helpers::create_workspace(&pool, user_id).await;
  WorkspaceService::new(Arc::new(SqlxWorkspaceStore::new(
    pool.clone(),
    helpers::database_starter_catalog(),
  )))
  .seed_root_doc(ws_id, user_id, yjs::create_initial_workspace_doc("Word Svc WS"))
  .await
  .expect("seed workspace root");

  let doc_service = Arc::new(DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))));
  let permission = Arc::new(PermissionService::new(auth_store.clone()));
  let blob_store = Arc::new(SqlxBlobStore::new(pool.clone()));
  let blob_service = Arc::new(BlobService::new(
    blob_store.clone(),
    adapter.clone(),
    "test-sign-key".to_string(),
  ));
  let audit = AuditRecorder::new(Arc::new(PgAuditLogStore::new(pool.clone())));
  let service = TextDocService::new(doc_service.clone(), permission, blob_service.clone(), pkg_store, audit);

  let warn_policy = MimePolicyConfig {
    allowlist: vec![
      "application/vnd.openxmlformats-officedocument.wordprocessingml.document".into(),
      "application/vnd.openxmlformats-officedocument.wordprocessingml.template".into(),
      "application/rtf".into(),
      "text/rtf".into(),
    ],
    blocklist: vec![],
    mode: MimeValidationMode::Warn,
  };

  let mut created_doc_ids = Vec::new();

  // 1. Blank creation (locale A4 + branding font + TextDocPackages storage).
  let blank = service
    .create_blank(
      ws_id,
      user_id,
      BlankTextDocOptions {
        title: "Quartalsbericht".into(),
        folder_id: None,
        locale: Some("de-DE".into()),
        body_font: Some("Source Serif 4".into()),
        heading_font: Some("Inter".into()),
        doc_kind: None,
      },
    )
    .await
    .expect("create blank word doc");
  created_doc_ids.push(blank.commit.document.id);
  assert!(blank.object_key.starts_with("text-doc-packages/"));
  assert_eq!(blank.package_flavor, TextDocPackageFlavor::Docx);

  let snap_after_blank: i64 =
    sqlx::query_scalar("SELECT snapshot_size FROM workspace_storage_stats WHERE workspace_id = $1")
      .bind(ws_id)
      .fetch_one(&pool)
      .await
      .expect("snapshot_size after blank");
  assert!(snap_after_blank > 0);

  // 2. Duplicate: safe zero-copy when same title + unedited + clean .docx (0 extra snapshot_size).
  let blank_src = DocResource {
    user_id,
    workspace_id: ws_id,
    doc_id: blank.commit.document.id,
  };
  let dup_zc = service
    .duplicate(&blank_src, "Quartalsbericht", None, false)
    .await
    .expect("zero-copy duplicate");
  created_doc_ids.push(dup_zc.commit.document.id);
  assert_eq!(dup_zc.object_key, blank.object_key);
  let snap_after_zc: i64 =
    sqlx::query_scalar("SELECT snapshot_size FROM workspace_storage_stats WHERE workspace_id = $1")
      .bind(ws_id)
      .fetch_one(&pool)
      .await
      .expect("snapshot_size after zero-copy duplicate");
  assert_eq!(snap_after_zc, snap_after_blank);

  // Duplicate with new title materializes a fresh object_key with updated CoreProps.title.
  let dup_renamed = service
    .duplicate(&blank_src, "Quartalsbericht Kopie", None, false)
    .await
    .expect("materialized duplicate");
  created_doc_ids.push(dup_renamed.commit.document.id);
  assert_ne!(dup_renamed.object_key, blank.object_key);

  // 3. Attachment promotion: copies from `blobs` into fresh `text-doc-packages/{id}`;
  //    deleting the source blob leaves the promoted TextDocument intact & readable.
  let (_, blank_pkg_bytes) = service
    .export_package_bytes(&blank_src, TextDocPackageSelection::Original, false, None)
    .await
    .expect("read blank package bytes");
  let src_blob_key = format!("promote-src-{}.docx", uuid::Uuid::new_v4().simple());
  sqlx::query(
    "INSERT INTO blobs (workspace_id, key, size, mime, status)
     VALUES ($1, $2, $3, $4, 'completed')",
  )
  .bind(ws_id)
  .bind(&src_blob_key)
  .bind(blank_pkg_bytes.len() as i64)
  .bind("application/vnd.openxmlformats-officedocument.wordprocessingml.document")
  .execute(&pool)
  .await
  .expect("insert source attachment blob");
  adapter
    .write_blob(BlobWriteRequest {
      key: format!("{ws_id}/{src_blob_key}"),
      content_type: Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document".into()),
      body: Bytes::from(blank_pkg_bytes.clone()),
    })
    .await
    .expect("write source attachment blob bytes");

  let promoted = service
    .promote_blob(
      ws_id,
      user_id,
      &src_blob_key,
      "promoted.docx",
      "",
      Some("Promoted Doc".into()),
      None,
      None,
      None,
      &warn_policy,
    )
    .await
    .expect("promote blob to native TextDocument");
  created_doc_ids.push(promoted.commit.document.id);
  assert!(promoted.object_key.starts_with("text-doc-packages/"));
  assert_ne!(promoted.object_key, blank.object_key);

  // Delete source attachment blob and confirm promoted TextDocument remains readable.
  assert!(
    blob_service
      .hard_delete_blob(ws_id, &src_blob_key)
      .await
      .expect("delete src blob")
  );
  let promoted_src = DocResource {
    user_id,
    workspace_id: ws_id,
    doc_id: promoted.commit.document.id,
  };
  let (_, promoted_bytes) = service
    .export_package_bytes(&promoted_src, TextDocPackageSelection::Current, false, None)
    .await
    .expect("promoted doc stays readable after source blob deletion");
  assert_eq!(promoted_bytes, blank_pkg_bytes);

  // 4. Upload protected document (readOnly + password hash) -> wrong password fails,
  //    Edit Copy strips protection & comments, in-place password unlock succeeds & audits.
  let mut prot_doc = build_blank_text_document("Protected Spec", Some("en-US"), None, None);
  prot_doc.settings.protection = Some("readOnly".into());
  prot_doc.settings.protect_formatting = true;
  prot_doc.settings.protect_hash = craft_docx::protection_hash("open-sesame", 100).expect("hash");
  let prot_bytes = craft_docx::write_as_with_options(
    &prot_doc,
    craft_docx::Flavor::Document,
    craft_docx::WriteOptions::default(),
  )
  .expect("write protected docx");

  // Inject XML digital signature + w:writeProtection for Edit Copy test.
  let signed_bytes = {
    let mut src = zip::ZipArchive::new(std::io::Cursor::new(&prot_bytes)).unwrap();
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default();
    for i in 0..src.len() {
      let mut entry = src.by_index(i).unwrap();
      let name = entry.name().unwrap().into_owned();
      if name == "_rels/.rels" {
        continue;
      }
      let mut buf = Vec::new();
      std::io::Read::read_to_end(&mut entry, &mut buf).unwrap();
      if name == "word/settings.xml" {
        let xml = String::from_utf8(buf).expect("settings utf8");
        let injected = xml.replace("</w:settings>", "<w:writeProtection w:recommended=\"1\"/></w:settings>");
        buf = injected.into_bytes();
      }
      out.start_file(&name, opts).unwrap();
      out.write_all(&buf).unwrap();
    }
    out.start_file("_rels/.rels", opts).unwrap();
    out.write_all(
      br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/digital-signature/origin" Target="_xmlsignatures/origin.sigs"/>
</Relationships>"#,
    ).unwrap();
    out.start_file("_xmlsignatures/origin.sigs", opts).unwrap();
    out.write_all(b"").unwrap();
    out.finish().unwrap().into_inner()
  };

  let signed = service
    .upload(
      ws_id,
      user_id,
      UploadTextDocRequest {
        filename: "signed.docx".into(),
        declared_mime: String::new(),
        bytes: signed_bytes,
        title: None,
        folder_id: None,
        password: None,
        doc_kind: None,
      },
      &warn_policy,
    )
    .await
    .expect("upload signed doc");
  created_doc_ids.push(signed.commit.document.id);
  assert!(signed.protected_flags.signed);
  assert!(signed.protected_flags.write_protected);
  assert_eq!(
    signed.protected_flags.edit_restriction,
    Some(TextDocEditProtection::ReadOnly)
  );

  let signed_src = DocResource {
    user_id,
    workspace_id: ws_id,
    doc_id: signed.commit.document.id,
  };
  let edited_copy = service
    .edit_copy(&signed_src, "Editable Copy", None, true)
    .await
    .expect("edit copy strips signature & protection");
  created_doc_ids.push(edited_copy.commit.document.id);
  assert!(edited_copy.protected_flags.is_empty());
  let edited_copy_src = DocResource {
    user_id,
    workspace_id: ws_id,
    doc_id: edited_copy.commit.document.id,
  };
  let (_, edited_copy_bytes) = service
    .export_package_bytes(&edited_copy_src, TextDocPackageSelection::Original, false, None)
    .await
    .expect("export edit copy bytes");
  let reimported_copy = myoxus_application::text_doc::prepare_text_doc_import(
    &edited_copy_bytes,
    "copy.docx",
    "",
    None,
    None,
    &warn_policy,
  )
  .expect("reimport edit copy");
  assert!(reimported_copy.protected_flags.is_empty());

  // Upload unsigned password-protected doc for in-place unlock + audit check.
  let prot_uploaded = service
    .upload(
      ws_id,
      user_id,
      UploadTextDocRequest {
        filename: "protected.docx".into(),
        declared_mime: String::new(),
        bytes: prot_bytes,
        title: None,
        folder_id: None,
        password: None,
        doc_kind: None,
      },
      &warn_policy,
    )
    .await
    .expect("upload password-protected doc");
  created_doc_ids.push(prot_uploaded.commit.document.id);
  let prot_src = DocResource {
    user_id,
    workspace_id: ws_id,
    doc_id: prot_uploaded.commit.document.id,
  };

  let wrong_err = service
    .unlock_protection(&prot_src, Zeroizing::new("wrong-pass".into()))
    .await
    .expect_err("wrong protection password must fail");
  assert!(matches!(
    wrong_err,
    TextDocServiceError::Import(TextDocImportError::InvalidPassword)
  ));

  let unlock_commit = service
    .unlock_protection(&prot_src, Zeroizing::new("open-sesame".into()))
    .await
    .expect("correct protection password unlocks in place");
  assert_eq!(unlock_commit.doc_id, prot_uploaded.commit.document.id);
  let unlocked_rec = service
    .read_record(&prot_src, TextDocPackageSelection::Current)
    .await
    .expect("read unlocked record");
  assert!(unlocked_rec.protected_flags.is_empty());
  assert!(unlocked_rec.edited);
  assert_eq!(unlocked_rec.head_package_id, unlock_commit.head_package_id);

  let audit_count: i64 = sqlx::query_scalar(
    "SELECT COUNT(*) FROM admin_audit_log WHERE event_key = 'text_doc.protection_unlocked' AND target_id = $1",
  )
  .bind(prot_uploaded.commit.document.id.to_string())
  .fetch_one(&pool)
  .await
  .expect("check audit log for unlock");
  assert_eq!(audit_count, 1);

  // 5. `.dotx` instantiation produces clean `Docx` with reset CoreProps.
  let mut tmpl_doc = build_blank_text_document("Template Title", Some("de-DE"), None, None);
  tmpl_doc.core.creator = "Template Author".into();
  let dotx_bytes = craft_docx::write_as_with_options(
    &tmpl_doc,
    craft_docx::Flavor::Template,
    craft_docx::WriteOptions::default(),
  )
  .expect("write dotx");
  let instantiated = service
    .instantiate_dotx_bytes(
      ws_id,
      user_id,
      UploadTextDocRequest {
        filename: "letter.dotx".into(),
        declared_mime: String::new(),
        bytes: dotx_bytes,
        title: Some("New Letter".into()),
        folder_id: None,
        password: None,
        doc_kind: None,
      },
      &warn_policy,
    )
    .await
    .expect("instantiate dotx bytes");
  created_doc_ids.push(instantiated.commit.document.id);
  assert_eq!(instantiated.package_flavor, TextDocPackageFlavor::Docx);
  let inst_src = DocResource {
    user_id,
    workspace_id: ws_id,
    doc_id: instantiated.commit.document.id,
  };
  let (_, inst_model) = service
    .load_word_model(&inst_src, TextDocPackageSelection::Current, None)
    .await
    .expect("load instantiated model");
  assert_eq!(inst_model.core.title, "New Letter");
  assert!(inst_model.core.creator.is_empty());

  for id in &created_doc_ids {
    sqlx::query("DELETE FROM outbox_events WHERE aggregate_id = $1")
      .bind(id.to_string())
      .execute(&pool)
      .await
      .expect("cleanup outbox");
    sqlx::query("DELETE FROM admin_audit_log WHERE target_id = $1")
      .bind(id.to_string())
      .execute(&pool)
      .await
      .expect("cleanup audit");
  }
  helpers::cleanup_users(&pool, &[user_id]).await;
}
